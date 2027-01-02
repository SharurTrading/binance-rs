// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Keeps what Binance sent during a probe, as it was sent and in the order it arrived, and
//! writes it as a fixture with stand-ins for the account data.
//!
//! `scripts/ci/check_recordings.py` does the scrubbing, so the recorder and the check cannot
//! disagree. Unscrubbed text stays in memory: it is never written, logged or quoted in an error.

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_websockets::{
    ClientBuilder, Connector, Limits, MaybeTlsStream, Message, ServerBuilder, WebSocketStream,
};

/// Says in every account recording what was replaced.
pub const SCRUB_NOTE: &str =
    "Account identifiers and amounts are stand-ins. Everything else is as Binance sent it.";

/// Says so in the recording of a run that did not end as it should.
pub const INCOMPLETE_NOTE: &str = "This run failed, so replies or events may be missing.";

/// How long a user stream must stay silent before its recording counts as complete.
pub const QUIET: Duration = Duration::from_secs(5);

/// The fixture that one run will write.
pub struct Target {
    path: PathBuf,
}

impl Target {
    /// `tests/fixtures/<run>-<today>.json`. Call this before the probe sends anything: it
    /// fails if the scrubber cannot run or if an earlier run of today is there already.
    pub fn today(run: &str) -> Result<Self, String> {
        let now = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::UTC);
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        Self::new(fixtures.join(format!("{run}-{}.json", now.date())))
    }

    pub fn new(path: PathBuf) -> Result<Self, String> {
        if path.exists() {
            return Err(format!(
                "{} exists already; move it away to run this probe again today",
                path.display()
            ));
        }
        let target = Self { path };
        let empty = |credentialed: bool| json!({"credentialed": credentialed, "scrub": SCRUB_NOTE, "endpoint": "https://demo-fapi.binance.com"});
        target
            .scrubbed(&empty(true))
            .or_else(|_| target.scrubbed(&empty(false)))?;
        Ok(target)
    }

    /// The text that may be committed. The error names places in the recording, never values.
    pub fn scrubbed(&self, recording: &Value) -> Result<String, String> {
        let text = format!("{recording:#}\n");
        let name = self.path.file_name().ok_or("a fixture needs a name")?;
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/ci/check_recordings.py");
        let mut scrubber = Command::new("python3")
            .arg(script)
            .arg("--scrub")
            .arg(name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("python3: {error}"))?;
        let mut input = scrubber.stdin.take().ok_or("no input to the scrubber")?;
        // A scrubber that stops early says why on its error output, which is read below.
        let sent = input.write_all(text.as_bytes());
        drop(input);
        let output = scrubber
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        sent.map_err(|error| error.to_string())?;
        String::from_utf8(output.stdout).map_err(|error| error.utf8_error().to_string())
    }

    /// Ends a run on one Demo market whose orders are already cleaned up, and only then says
    /// how it went.
    ///
    /// The recording is written whatever the outcome: a reply that the client could not read
    /// is the kind of change that recordings are meant to show.
    pub async fn end_run<T>(
        self,
        recorder: &Recorder,
        relays: impl IntoIterator<Item = Relay>,
        market: &str,
        endpoint: &str,
        outcome: Result<T, String>,
    ) -> Result<T, String> {
        for relay in relays {
            relay.finish().await;
        }
        let name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let recording = json!({
            "run": name,
            "observedAtUnixSeconds": jiff::Timestamp::now().as_second(),
            "credentialed": true,
            "scrub": SCRUB_NOTE,
            "market": market,
            "endpoint": endpoint,
            "events": recorder.events()
        });
        self.save_with(recording, outcome)
    }

    /// Writes the recording of a run, marked if the run failed, and passes its outcome on.
    /// There is no other way to write one, so every probe has to say how its run went.
    pub fn save_with<T>(
        self,
        mut recording: Value,
        outcome: Result<T, String>,
    ) -> Result<T, String> {
        if outcome.is_err() {
            recording["note"] = INCOMPLETE_NOTE.into();
        }
        match (outcome, self.save(&recording)) {
            (outcome, Ok(())) => outcome,
            (Ok(_), Err(unwritten)) => Err(unwritten),
            (Err(failure), Err(unwritten)) => {
                Err(format!("{failure}; nothing was written: {unwritten}"))
            }
        }
    }

    /// Scrubs the recording and writes it, never over an earlier one.
    fn save(self, recording: &Value) -> Result<(), String> {
        if recording["events"].as_array().is_some_and(Vec::is_empty) {
            return Err("nothing was recorded".to_owned());
        }
        let text = self.scrubbed(recording)?;
        std::fs::File::create_new(&self.path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|error| error.to_string())?;
        println!("recorded {}", self.path.display());
        Ok(())
    }
}

/// The replies and user events of one run, in the order they arrived.
#[derive(Clone, Default)]
pub struct Recorder(Arc<Mutex<Vec<Value>>>);

impl Recorder {
    /// Adds a frame that a probe read from a stream of its own.
    pub fn push(&self, entry: Value) {
        self.0.lock().unwrap().push(entry);
    }

    /// Everything recorded so far, unscrubbed.
    pub fn events(&self) -> Value {
        Value::Array(self.0.lock().unwrap().clone())
    }

    /// A loopback REST endpoint that passes each request on to `upstream` once and records the
    /// replies about orders, funding information and exchange listings, before the client reads
    /// them. Every other call is left out: a listen key is a secret, and the number of position
    /// and open-order reads that a cleanup needs differs from run to run.
    pub async fn rest(&self, upstream: &str) -> Relay {
        self.rest_with(upstream, &[]).await
    }

    /// As [`Self::rest`], and records the replies to these calls too. A probe sends only the
    /// requests of its run through this relay, and the reads of its cleanup through another.
    pub async fn rest_with(&self, upstream: &str, also: &'static [&'static str]) -> Relay {
        let (recorder, upstream) = (self.clone(), upstream.to_owned());
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls_config())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        Relay::start("http", move |mut stream| {
            let (recorder, upstream, client) = (recorder.clone(), upstream.clone(), client.clone());
            async move {
                // A request that was not answered closes the connection, so the caller sees an
                // ambiguous outcome and nothing is sent twice.
                while let Some((head, body)) = read_request(&mut stream).await {
                    let reply = forward(&client, &upstream, &head, body, &recorder, also).await;
                    let Some(reply) = reply else {
                        return;
                    };
                    if stream.write_all(&reply).await.is_err() {
                        return;
                    }
                }
            }
        })
        .await
    }

    /// A loopback WebSocket API endpoint that passes frames between the client and
    /// `upstream`, and records each reply under the method it answers. A frame without an `id`
    /// answers nothing: on Spot it is a user event, and is recorded as one. Once either side is
    /// gone, so is the other, because a client that only waits for events sends nothing that
    /// could tell it.
    pub async fn websocket_api(&self, upstream: &str) -> Relay {
        let (recorder, upstream) = (self.clone(), upstream.to_owned());
        Relay::start("ws", move |stream| {
            let (recorder, upstream) = (recorder.clone(), upstream.clone());
            async move {
                let (_, mut client) = ServerBuilder::new()
                    .limits(Limits::unlimited())
                    .accept(stream)
                    .await
                    .unwrap();
                let mut venue = connect(&upstream).await;
                let mut methods = HashMap::new();
                loop {
                    tokio::select! {
                        message = client.next() => {
                            let Some(Ok(message)) = message else { return };
                            if let Some(request) = message.as_text().and_then(parsed) {
                                methods.insert(request["id"].to_string(), request["method"].clone());
                            }
                            if is_control(&message) { continue; }
                            let closing = message.is_close();
                            if venue.send(message).await.is_err() || closing { return; }
                        }
                        message = venue.next() => {
                            let Some(Ok(message)) = message else { return };
                            if let Some(text) = message.as_text() {
                                let frame = parsed(text).unwrap_or_default();
                                recorder.push(match frame.get("id") {
                                    None if frame.is_object() => json!({"raw": text}),
                                    id => {
                                        let method = id.and_then(|id| methods.get(&id.to_string()));
                                        let method = method.cloned().unwrap_or_else(|| "unasked".into());
                                        json!({"reply": method, "raw": text})
                                    }
                                });
                            }
                            if is_control(&message) { continue; }
                            let closing = message.is_close();
                            if client.send(message).await.is_err() || closing { return; }
                        }
                    }
                }
            }
        })
        .await
    }

    /// Records every frame of a user stream from now on, until the run is over and the stream
    /// has then been silent for `quiet`.
    pub async fn listen(&self, url: &str, quiet: Duration) -> Listener {
        let recorder = self.clone();
        let mut stream = connect(url).await;
        let finish = CancellationToken::new();
        let finishing = finish.clone();
        let task = tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    next = stream.next() => next,
                    () = silence(&finishing, quiet) => break,
                };
                let message = next
                    .and_then(Result::ok)
                    .filter(|message| !message.is_close())
                    .ok_or("the user stream ended before the run did")?;
                if let Some(text) = message.as_text() {
                    recorder.push(json!({"raw": text}));
                }
            }
            let _ = stream.send(Message::close(None, "")).await;
            Ok(())
        });
        Listener { finish, task }
    }
}

/// Waits for the end of the run, and then for a stretch of silence.
async fn silence(finishing: &CancellationToken, quiet: Duration) {
    finishing.cancelled().await;
    tokio::time::sleep(quiet).await;
}

/// The result of one step of a run, with its failure as text.
pub fn told<T>(result: Result<T, impl std::fmt::Debug>) -> Result<T, String> {
    result.map_err(|error| format!("{error:?}"))
}

/// A user stream that is being recorded.
pub struct Listener {
    finish: CancellationToken,
    task: JoinHandle<Result<(), &'static str>>,
}

impl Listener {
    /// Call when the run is over. Takes the events still on their way, then closes the stream.
    pub async fn finish(self) -> Result<(), String> {
        self.finish.cancel();
        let ended = self.task.await.map_err(|error| error.to_string())?;
        ended.map_err(str::to_owned)
    }
}

/// A loopback endpoint that stands between a client and Binance.
pub struct Relay {
    pub url: String,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl Relay {
    async fn start<F: Future<Output = ()> + Send + 'static>(
        scheme: &str,
        serve: impl Fn(TcpStream) -> F + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("{scheme}://{}", listener.local_addr().unwrap());
        let stop = CancellationToken::new();
        let stopping = stop.clone();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    () = stopping.cancelled() => break,
                    Ok((stream, _)) = listener.accept() => { connections.spawn(serve(stream)); }
                }
            }
            connections.shutdown().await;
        });
        Self { url, stop, task }
    }

    /// Call once the client has every answer it waits for.
    pub async fn finish(self) {
        self.stop.cancel();
        self.task.await.unwrap();
    }
}

fn parsed(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// Each side answers its own pings.
fn is_control(message: &Message) -> bool {
    message.is_ping() || message.is_pong()
}

fn tls_config() -> rustls::ClientConfig {
    let roots = webpki_roots::TLS_SERVER_ROOTS
        .iter()
        .cloned()
        .collect::<rustls::RootCertStore>();
    rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("TLS versions")
    .with_root_certificates(roots)
    .with_no_client_auth()
}

/// A plain WebSocket, without this crate's own decoding. The URL may hold a listen key, so a
/// failure does not quote it.
pub async fn connect(url: &str) -> WebSocketStream<MaybeTlsStream<TcpStream>> {
    let connector = if url.starts_with("wss://") {
        Connector::Rustls(tokio_rustls::TlsConnector::from(Arc::new(tls_config())))
    } else {
        Connector::Plain
    };
    let (stream, _) = ClientBuilder::new()
        .uri(url)
        .expect("a WebSocket URL")
        .connector(&connector)
        .limits(Limits::unlimited())
        .connect()
        .await
        .expect("a WebSocket connection");
    stream
}

/// The head and body of the next request, or `None` once the client has hung up.
async fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut bytes = Vec::new();
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if stream.read_buf(&mut bytes).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(bytes[..end].to_vec()).ok()?;
    let length = headers(&head)
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(Some(0), |(_, value)| value.parse::<usize>().ok())?;
    let mut body = bytes.split_off(end + 4);
    while body.len() < length {
        if stream.read_buf(&mut body).await.ok()? == 0 {
            return None;
        }
    }
    Some((head, body))
}

fn headers(head: &str) -> impl Iterator<Item = (&str, &str)> {
    head.lines()
        .skip(1)
        .filter_map(|line| line.split_once(": "))
}

/// Headers that belong to one connection, not to the message passed on.
fn is_hop(name: &str) -> bool {
    ["host", "connection", "content-length", "transfer-encoding"]
        .iter()
        .any(|hop| name.eq_ignore_ascii_case(hop))
}

/// Sends one request on and returns the reply as the client will read it.
async fn forward(
    client: &reqwest::Client,
    upstream: &str,
    head: &str,
    body: Vec<u8>,
    recorder: &Recorder,
    also: &[&str],
) -> Option<Vec<u8>> {
    let mut line = head.lines().next()?.split(' ');
    let (method, target) = (line.next()?, line.next()?);
    let mut request = client
        .request(method.parse().ok()?, format!("{upstream}{target}"))
        .body(body);
    for (name, value) in headers(head).filter(|(name, _)| !is_hop(name)) {
        request = request.header(name, value);
    }
    let reply = request.send().await.ok()?;
    let status = reply.status();
    let mut answer = format!("HTTP/1.1 {} relayed\r\n", status.as_u16()).into_bytes();
    for (name, value) in reply
        .headers()
        .iter()
        .filter(|(name, _)| !is_hop(name.as_str()))
    {
        answer.extend_from_slice(name.as_str().as_bytes());
        answer.extend_from_slice(b": ");
        answer.extend_from_slice(value.as_bytes());
        answer.extend_from_slice(b"\r\n");
    }
    let body = reply.bytes().await.ok()?;
    // The path without its query, which carries the signature: `/fapi/v1/algoOrder` is `algoOrder`.
    let call = target.split('?').next()?.splitn(4, '/').nth(3)?;
    let always = [
        "order",
        "order/test",
        "algoOrder",
        "fundingInfo",
        "exchangeInfo",
    ];
    if always.contains(&call) || also.contains(&call) {
        recorder.push(json!({
            "reply": format!("{method} {call}"),
            "httpStatus": status.as_u16(),
            "raw": String::from_utf8_lossy(&body)
        }));
    }
    answer.extend_from_slice(format!("content-length: {}\r\n\r\n", body.len()).as_bytes());
    answer.extend_from_slice(&body);
    Some(answer)
}
