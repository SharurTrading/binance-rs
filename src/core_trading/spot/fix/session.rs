// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{
    CompId, Config, Encoding, Fields, Header, Message, Request, Role, Timestamp, Value,
    budgets::{Lease, MessageBudget},
    codec::{Stated, decode_verified, frame_length, sbe_frame_length, verify_frame, wire_value},
    request,
};
use crate::{
    Error, Outcome, RequestId, SensitiveString,
    core::{
        Cost,
        rate::Refusal,
        socket::{QueueStats, tls_config},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

static GENERATION: AtomicU64 = AtomicU64::new(1);
trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}
type Stream = Box<dyn Transport>;

/// One caller-owned attempt. A completed socket write proves no venue acceptance.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attempt {
    /// Session generation; never reused on a replacement connection.
    pub generation: u64,
    /// Unique caller correlation identity within this generation.
    pub id: RequestId,
    /// Native request kind.
    pub kind: super::RequestKind,
    /// Native outbound sequence, absent for pre-send refusal.
    pub sequence: Option<u32>,
    /// Exact caller IDs, with native field paths for each list/operation leg.
    pub identities: BTreeMap<String, String>,
    /// Written mutations remain unknown until native venue evidence arrives.
    pub outcome: Outcome,
}
/// Safe failure evidence for a queued or uncertain attempt. No raw wire is retained.
#[derive(Debug, thiserror::Error)]
#[error("FIX send failed: {error}")]
#[non_exhaustive]
pub struct SendFailure {
    /// Caller identities and strongest send evidence.
    pub attempt: Attempt,
    /// Typed admission, cancellation or transport cause.
    #[source]
    pub error: Error,
    /// The exact consumed request when this attempt provably never reached a write.
    /// Absent for an uncertain write or interrupted attribution; absence never
    /// authorizes replay. Callers decide whether to submit a returned request again.
    pub request: Option<Request>,
}
/// Native records and explicit boundaries from one FIX session.
#[derive(Debug)]
#[non_exhaustive]
pub enum Event {
    /// Authenticated initial acknowledgment, including the native server UUID.
    Established {
        /// Source generation.
        generation: u64,
        /// Authenticated caller component; binary headers omit component IDs.
        component: CompId,
        /// Native Logon acknowledgment.
        acknowledgment: Message,
    },
    /// Every decoded native message of this session, including control and maintenance News. The
    /// message that ends the session, and the whole ones that the client had already read behind
    /// it, come before any `Gap`. A message that does not decode, or that names another session,
    /// has a `Gap` instead, and the ones read behind it still come. Only behind a frame whose
    /// length, checksum or framing header is wrong is the rest of what was read discarded,
    /// because nothing says where the next message starts. What was discarded and what the
    /// client had not read are lost: after `Retired`, reconcile from the venue, whether or not a
    /// `Gap` came. A `header.sequence` that came before marks a possible repeat. Across sessions,
    /// compare an execution report by `ExecID` together with `Symbol` and `OrderID`, because
    /// Binance does not document how far an `ExecID` is unique. The report of a rejected order
    /// has none.
    Message {
        /// Source generation.
        generation: u64,
        /// Authenticated local component, separate from binary header omissions.
        component: CompId,
        /// Source-ordered native evidence.
        message: Message,
        /// All matching local attempts, including old/reused IDs and late receipts.
        /// An empty set can be another account session's order or unsolicited data.
        candidates: Vec<Attempt>,
    },
    /// Actual sequence, decode, heartbeat-probe or transport failure. Messages behind the one
    /// that ended the session can show more failures, and each has a `Gap` of its own, in the
    /// order found. [`Error::FixSequence`] says which sequence numbers are missing. A message of
    /// this session that does not decode is not one of them: it counts with the number that its
    /// header states, or as the next one if none can be read. No `Gap` says what was read behind
    /// a frame whose length, checksum or framing header is wrong. Whether any message followed
    /// the last one delivered is unknown.
    Gap {
        /// Source generation.
        generation: u64,
        /// Safe typed cause.
        error: Error,
        /// Every written local attempt remains attributable through retirement.
        /// Consumers retain independent receipts; this list does not override them.
        attempts: Vec<Attempt>,
    },
    /// Last event, after the accepted prefix; join the driver's task as owner.
    Retired(u64),
}
#[derive(Default)]
struct Metrics {
    arrivals: VecDeque<Instant>,
    accepted: u64,
    drained: u64,
}
enum Command {
    SetExitReserve {
        messages: usize,
        reply: oneshot::Sender<Result<(), Error>>,
    },
    Send {
        id: RequestId,
        request: Request,
        deadline: Instant,
        reply: oneshot::Sender<Result<Attempt, SendFailure>>,
    },
}
/// Cloneable dispatch handle; caller correlation IDs are never generated or rewritten.
#[derive(Clone)]
pub struct Session {
    tx: mpsc::UnboundedSender<Command>,
    stop: CancellationToken,
    generation: u64,
    timeout: Duration,
}
/// Unbounded ingress owner, independent of dispatch handles. Dropping it cancels the
/// driver; its task must still be joined by the caller.
pub struct Events {
    rx: mpsc::UnboundedReceiver<Event>,
    stats: Arc<Mutex<Metrics>>,
    stop: CancellationToken,
    _commands: mpsc::UnboundedSender<Command>,
}
impl Drop for Events {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
impl Events {
    /// Receive the next accepted record in source order. Queue age is only diagnostic.
    pub async fn recv(&mut self) -> Option<Event> {
        let event = self.rx.recv().await;
        if event.is_some()
            && let Ok(mut stats) = self.stats.lock()
        {
            stats.arrivals.pop_front();
            stats.drained = stats.drained.saturating_add(1);
        }
        event
    }
    /// Observe lag and consumer progress without changing continuity.
    ///
    /// # Errors
    /// Reports diagnostic mutex poisoning, without discarding accepted records.
    pub fn queue_stats(&self) -> Result<QueueStats, Error> {
        let stats = self
            .stats
            .lock()
            .map_err(|_| Error::Configuration("FIX queue diagnostics poisoned"))?;
        Ok(QueueStats {
            depth: stats.arrivals.len(),
            oldest_age: stats
                .arrivals
                .front()
                .map_or(Duration::ZERO, Instant::elapsed),
            accepted: stats.accepted,
            drained: stats.drained,
        })
    }
}
/// Single writer and lifecycle owner. `run` starts no child tasks; spawn it only in
/// the caller's runtime, request shutdown and join that task before releasing it.
pub struct SessionDriver {
    stream: Stream,
    config: Config,
    lease: Lease,
    commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
    stats: Arc<Mutex<Metrics>>,
    stop: CancellationToken,
    generation: u64,
    outgoing: u32,
    incoming: u32,
    attempts: BTreeMap<String, Attempt>,
    used: BTreeSet<String>,
    messages: MessageBudget,
    input: Zeroizing<Vec<u8>>,
    last_sent: Instant,
    last_received: Instant,
    probe: Option<(String, Instant)>,
    authenticated: bool,
    clean: bool,
    /// What went wrong, in the order found. The first one ended the session, unless a Logout or
    /// the caller did. Each becomes a `Gap`.
    failures: Vec<Error>,
    subscriptions: BTreeMap<String, BTreeSet<String>>,
}
impl Session {
    /// Establish TLS/TCP without spawning a task. Run the returned driver to send
    /// Logon and consume `Established` before dispatching application requests.
    /// Connection attempts count against the account owner's windows and the
    /// Spot pool's shared IP window; concurrency and component ownership share
    /// the account owner.
    ///
    /// # Errors
    /// Reports account or shared-IP admission, TCP/TLS or connection timeout
    /// failures safely.
    pub async fn connect(config: Config) -> Result<(Self, Events, SessionDriver), Error> {
        let lease = config
            .budgets
            .connect(config.role, &config.component, config.heartbeat)?;
        let generation = GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| Error::Configuration("FIX generation overflow"))?;
        let stream = tokio::time::timeout(config.timeout, connect_transport(&config))
            .await
            .map_err(|_| Error::Gap("FIX connect timeout"))??;
        Ok(Self::assemble(config, stream, lease, generation))
    }
    fn assemble(
        config: Config,
        stream: Stream,
        lease: Lease,
        generation: u64,
    ) -> (Self, Events, SessionDriver) {
        let (tx, commands) = mpsc::unbounded_channel();
        let (events_tx, rx) = mpsc::unbounded_channel();
        let stats = Arc::new(Mutex::new(Metrics::default()));
        let stop = CancellationToken::new();
        let handle = Self {
            tx: tx.clone(),
            stop: stop.clone(),
            generation,
            timeout: config.timeout,
        };
        let events = Events {
            rx,
            stats: stats.clone(),
            stop: stop.clone(),
            _commands: tx,
        };
        let messages = MessageBudget::new(config.role);
        let now = Instant::now();
        let driver = SessionDriver {
            stream,
            config,
            lease,
            commands,
            events: events_tx,
            stats,
            stop,
            generation,
            outgoing: 1,
            incoming: 1,
            attempts: BTreeMap::new(),
            used: BTreeSet::new(),
            messages,
            input: Zeroizing::new(vec![]),
            last_sent: now,
            last_received: now,
            probe: None,
            authenticated: false,
            clean: false,
            failures: vec![],
            subscriptions: BTreeMap::new(),
        };
        (handle, events, driver)
    }
    /// Dispatch once. Completion means a socket write, never venue acceptance.
    /// A queued cancellation/expiration prevents sending; aborting after a write
    /// cannot cancel a venue order. No failure causes a retry or reconnect.
    /// Reusing a wire client ID is permitted; the separate local ID must be unique.
    ///
    /// For a market-data unsubscribe, a clean write confirms removal by operator
    /// policy: the venue documents no success acknowledgment, only a
    /// `MarketDataRequestReject <Y>` for invalid requests. The subscription slot
    /// is released and its `MDReqID` becomes reusable; consuming clients own the
    /// no-reject inference, and a late `<Y>` for the released identity is still
    /// delivered as ordinary message evidence.
    ///
    /// # Errors
    /// Retains IDs and `NotSent` versus `Unknown`/`ReadFailed` evidence in `SendFailure`.
    // The failure returns the caller's owned request with its full attempt evidence.
    #[allow(clippy::result_large_err)]
    pub async fn send(&self, id: RequestId, request: Request) -> Result<Attempt, SendFailure> {
        let refused = attempt(self.generation, &id, &request, None, Outcome::NotSent);
        let Some(deadline) = Instant::now().checked_add(self.timeout) else {
            return Err(SendFailure {
                attempt: refused,
                error: Error::Validation("FIX deadline range"),
                request: Some(request),
            });
        };
        let (tx, rx) = oneshot::channel();
        if let Err(failure) = self.tx.send(Command::Send {
            id,
            request,
            deadline,
            reply: tx,
        }) {
            return Err(match failure.0 {
                Command::Send { request, .. } => SendFailure {
                    attempt: refused,
                    error: Error::Gap("FIX driver unavailable"),
                    request: Some(request),
                },
                Command::SetExitReserve { .. } => SendFailure {
                    attempt: Attempt {
                        outcome: Outcome::Unknown,
                        ..refused
                    },
                    error: Error::Configuration("FIX failed send command mismatch"),
                    request: None,
                },
            });
        }
        rx.await.map_err(|_| SendFailure {
            attempt: Attempt {
                outcome: Outcome::Unknown,
                ..refused
            },
            error: Error::Gap("FIX driver interrupted send attribution"),
            request: None,
        })?
    }
    /// Replace this session's message reserve without sending a wire message.
    ///
    /// Run the driver before awaiting this method. It applies policy in command
    /// order and acknowledges it before returning success. Zero releases the reserve. Usage, venue limits and account
    /// budgets remain unchanged; raising the reserve cannot recover spent capacity.
    /// One consumer should coordinate this session's policy: replacements are not
    /// additive leases. Dropping this future after enqueue does not retract the update.
    /// Required protocol controls still charge the full shared message limit.
    ///
    /// # Errors
    /// Returns a lifecycle gap if the driver retires before acknowledging the update.
    pub async fn set_exit_reserve(&self, messages: usize) -> Result<(), Error> {
        if self.stop.is_cancelled() {
            return Err(Error::Gap("FIX generation retired before reserve update"));
        }
        let (reply, applied) = oneshot::channel();
        self.tx
            .send(Command::SetExitReserve { messages, reply })
            .map_err(|_| Error::Gap("FIX generation retired before reserve update"))?;
        applied
            .await
            .map_err(|_| Error::Gap("FIX generation retired before reserve update"))?
    }

    /// Source generation for this immutable session handle.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Request clean Logout and joined teardown. This does not cancel venue orders;
    /// callers must also join the task running `SessionDriver::run`.
    pub fn shutdown(&self) {
        self.stop.cancel();
    }
}
async fn connect_transport(config: &Config) -> Result<Stream, Error> {
    let host = config
        .endpoint
        .host_str()
        .ok_or(Error::Configuration("FIX host"))?
        .trim_matches(['[', ']']);
    let port = config
        .endpoint
        .port()
        .ok_or(Error::Configuration("FIX port"))?;
    let stream = TcpStream::connect((host, port))
        .await
        .map_err(|_| Error::Gap("FIX TCP connection failed"))?;
    stream
        .set_nodelay(true)
        .map_err(|_| Error::Gap("FIX TCP configuration failed"))?;
    if config.endpoint.scheme() == "tcp" {
        return Ok(Box::new(stream));
    }
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| Error::Configuration("FIX TLS server name"))?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config()?));
    connector
        .connect(name, stream)
        .await
        .map(|s| Box::new(s) as Stream)
        .map_err(|_| Error::Gap("FIX TLS handshake failed"))
}
fn expiry(at: Instant, duration: Duration) -> Result<Instant, Error> {
    at.checked_add(duration)
        .ok_or(Error::Configuration("FIX timer range"))
}
fn attempt(
    generation: u64,
    id: &RequestId,
    request: &Request,
    sequence: Option<u32>,
    outcome: Outcome,
) -> Attempt {
    Attempt {
        generation,
        id: id.clone(),
        kind: request.kind,
        sequence,
        identities: request.identities(),
        outcome,
    }
}
impl SessionDriver {
    fn emit(&self, event: Event) -> Result<(), Error> {
        // Hold only the diagnostic lock during the synchronous unbounded send.
        let mut metrics = self
            .stats
            .lock()
            .map_err(|_| Error::Configuration("FIX queue diagnostics poisoned"))?;
        metrics.arrivals.push_back(Instant::now());
        metrics.accepted = metrics.accepted.saturating_add(1);
        self.events
            .send(event)
            .map_err(|_| Error::Gap("FIX event owner dropped"))
    }
    fn header(&self) -> Result<Header, Error> {
        Header::request(
            self.config.component.clone(),
            self.outgoing,
            Timestamp::from_micros(
                i64::try_from(self.config.clock.now_micros()?)
                    .map_err(|_| Error::Configuration("FIX clock range"))?,
            )?,
        )
    }
    fn encode(
        &self,
        kind: &str,
        fields: &Fields,
        header: &Header,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        match self.config.encoding {
            Encoding::Ascii | Encoding::AsciiSbe => {
                request::encode(self.config.role, kind, fields, header, self.config.window)
            }
            Encoding::Sbe => super::binary::encode(
                kind,
                fields,
                header,
                &self.config.precision,
                self.config.window,
            ),
        }
    }
    async fn write(&mut self, bytes: &[u8], cancel: bool) -> Result<(), Error> {
        let limit = self.config.timeout.min(self.config.heartbeat);
        tokio::select! {biased;
            ()=self.stop.cancelled(),if cancel=>Err(Error::Gap("FIX write canceled; outcome uncertain")),
            result=tokio::time::timeout(limit,self.stream.write_all(bytes))=>{result.map_err(|_|Error::Gap("FIX write timeout; outcome uncertain"))?.map_err(|_|Error::Gap("FIX write failed; outcome uncertain"))?;self.last_sent=Instant::now();self.outgoing=self.outgoing.wrapping_add(1);Ok(())}
        }
    }
    async fn control(&mut self, kind: &str, fields: Fields) -> Result<(), Error> {
        let header = self.header()?;
        let bytes = self.encode(kind, &fields, &header)?;
        self.messages.admit()?;
        self.write(&bytes, false).await
    }
    async fn logon(&mut self) -> Result<(), Error> {
        let header = self.header()?;
        let payload = Zeroizing::new(format!(
            "A\x01{}\x01SPOT\x011\x01{}",
            self.config.component.as_str(),
            header.sending_time.wire()?
        ));
        let signature = self.config.credentials.sign(payload.as_bytes())?;
        let mut fields = Fields::new(self.config.role)
            .with("EncryptMethod", Value::Code("0".into()))?
            .with(
                "HeartBtInt",
                Value::Integer(
                    i64::try_from(self.config.heartbeat.as_secs())
                        .map_err(|_| Error::Configuration("FIX heartbeat range"))?,
                ),
            )?
            .with(
                "RawData",
                Value::Text(SensitiveString::new(signature.as_str())),
            )?
            .with("ResetSeqNumFlag", Value::Boolean(true))?
            .with(
                "Username",
                Value::Text(SensitiveString::new(self.config.credentials.api_key()?)),
            )?
            .with("MessageHandling", Value::Code("2".into()))?;
        // Binary data carries its own length prefix; only text states it as a field.
        if self.config.encoding != Encoding::Sbe {
            fields = fields.with(
                "RawDataLength",
                Value::Unsigned(u64::try_from(signature.len()).map_err(|_| Error::Signing)?),
            )?;
        }
        if self.config.role == Role::DropCopy {
            fields = fields.with("DropCopyFlag", Value::Boolean(true))?;
        }
        if self.config.encoding == Encoding::AsciiSbe {
            let schema = crate::core_trading::spot::sbe::schema::fix_schema()?;
            fields = fields
                .with("SBESchemaID", Value::Integer(schema.id.into()))?
                .with("SBESchemaVersion", Value::Integer(schema.version.into()))?;
        }
        let bytes = self.encode("A", &fields, &header)?;
        self.messages.admit()?;
        self.write(&bytes, true).await
    }
    /// The length of the message at the start of the input, once all of it has arrived. An error
    /// if its frame is not sound.
    fn whole_frame(&self) -> Result<Option<usize>, Error> {
        let text = self.config.encoding == Encoding::Ascii;
        let length = if text {
            frame_length(&self.input)?
        } else {
            sbe_frame_length(&self.input)?
        };
        let Some(frame) = length.and_then(|length| self.input.get(..length)) else {
            return Ok(None);
        };
        if text {
            verify_frame(frame)?;
        }
        Ok(Some(frame.len()))
    }
    /// Take the next whole message from the input.
    ///
    /// A refused one leaves the input too. If its frame is sound, the next message starts right
    /// behind it, so the rest of the input stays. Otherwise nothing says where the next one
    /// starts, so the whole input is discarded.
    ///
    /// A refused message of this session still takes its place in the sequence, and a gap that
    /// its number shows is added to the failures. One without a readable number counts as the
    /// next one.
    fn next_message(&mut self) -> Result<Option<Message>, Error> {
        let length = match self.whole_frame() {
            Ok(Some(length)) => length,
            Ok(None) => return Ok(None),
            Err(error) => {
                self.input.clear();
                return Err(error);
            }
        };
        let (role, frame) = (self.config.role, &self.input[..length]);
        let text = self.config.encoding == Encoding::Ascii;
        let decoded = if text {
            decode_verified(role, frame)
        } else {
            super::decode_sbe(role, frame)
        };
        let stated = match &decoded {
            Ok(message) => Stated::from(&message.header),
            Err(_) if text => Stated::read(frame),
            Err(_) => Stated::read_sbe(frame),
        };
        let own = self.config.component.as_str().as_bytes();
        let foreign = stated.sender.is_some_and(|sender| sender != b"SPOT")
            || stated.target.is_some_and(|target| target != own);
        let sequence = stated.sequence;
        self.input.drain(..length);
        // Another session's message is not delivered: this one cannot vouch for its account.
        // Its number belongs to the sequence of that session.
        if foreign {
            return Err(Error::Gap("FIX session component mismatch"));
        }
        if decoded.is_err() {
            let gap = self.sequence_gap(sequence.unwrap_or(self.incoming));
            self.failures.extend(gap);
        }
        decoded.map(Some)
    }
    fn candidates(&self, message: &Message) -> Vec<Attempt> {
        let mut returned = BTreeSet::new();
        for field in message.body.fields() {
            if field.name.as_deref().is_some_and(|n| {
                matches!(
                    n,
                    "ClOrdID"
                        | "OrigClOrdID"
                        | "ClListID"
                        | "OrigClListID"
                        | "CancelClOrdID"
                        | "MDReqID"
                        | "ReqID"
                        | "InstrumentReqID"
                )
            }) && let Ok(value) = wire_value(&field.value)
            {
                returned.insert(value);
            }
        }
        // A receipt without a client ID is still attributable by the venue's
        // reference to the attempt's sequence number. Both the ASCII and binary
        // encodings decode tag 45 as an integer, so both arms are matched.
        let seq = match message.field("RefSeqNum") {
            Some(Value::Integer(v)) => u32::try_from(*v).ok(),
            Some(Value::Unsigned(v)) => u32::try_from(*v).ok(),
            _ => None,
        };
        self.attempts
            .values()
            .filter(|a| {
                seq.is_some_and(|s| a.sequence == Some(s))
                    || a.identities.values().any(|id| returned.contains(id))
            })
            .cloned()
            .collect()
    }
    fn deliver(&self, message: Message) -> Result<(), Error> {
        self.emit(Event::Message {
            generation: self.generation,
            component: self.config.component.clone(),
            candidates: self.candidates(&message),
            message,
        })
    }
    /// Compare a received sequence number with the expected one, and then expect its successor.
    /// A number up to half the range below the expected one is a possible repeat, and leaves
    /// the expected one as it is.
    fn sequence_gap(&mut self, received: u32) -> Option<Error> {
        let expected = self.incoming;
        if received.wrapping_sub(expected) <= u32::MAX / 2 {
            self.incoming = received.wrapping_add(1);
        }
        (received != expected).then_some(Error::FixSequence { expected, received })
    }
    /// Deliver the whole messages that had been read when the generation ended, and add each
    /// failure among them to the others. They are evidence only: none is answered, and none
    /// changes a limit or a subscription.
    fn deliver_rest(&mut self) -> Result<(), Error> {
        loop {
            match self.next_message() {
                Ok(Some(message)) => {
                    let gap = self.sequence_gap(message.header.sequence);
                    self.deliver(message)?;
                    self.failures.extend(gap);
                }
                Ok(None) => return Ok(()),
                Err(error) => self.failures.push(error),
            }
        }
    }
    /// Act on one message. Returns whether it is the venue's Logout, which ends the session.
    async fn incoming(&mut self, message: Message) -> Result<bool, Error> {
        if let Some(gap) = self.sequence_gap(message.header.sequence) {
            self.deliver(message)?;
            return Err(gap);
        }
        self.last_received = Instant::now();
        if !self.authenticated {
            if message.kind.as_str() != "A"
                || message.field("UUID").is_none()
                || message.field("EncryptMethod") != Some(&Value::Code("0".into()))
                || message.field("HeartBtInt")
                    != Some(&Value::Integer(
                        i64::try_from(self.config.heartbeat.as_secs())
                            .map_err(|_| Error::Configuration("FIX heartbeat range"))?,
                    ))
            {
                self.deliver(message)?;
                return Err(Error::Gap("FIX Logon not acknowledged"));
            }
            self.authenticated = true;
            self.emit(Event::Established {
                generation: self.generation,
                component: self.config.component.clone(),
                acknowledgment: message,
            })?;
            return Ok(false);
        }
        let kind = message.kind.as_str().to_owned();
        let test = message.field("TestReqID").cloned();
        let rejected_subscription = if message.kind.as_str() == "Y" {
            message.field("MDReqID").map(wire_value).transpose()?
        } else {
            None
        };
        let limits = message.field("NoLimitIndicators").cloned();
        self.deliver(message)?;
        if let Some(id) = rejected_subscription
            && self
                .attempts
                .values()
                .filter(|a| a.identities.values().any(|v| v == &id))
                .count()
                == 1
        {
            self.subscriptions.remove(&id);
        }
        if kind == "XLR" {
            self.observe_limits(limits.as_ref())?;
        }
        match kind.as_str() {
            "A" => return Err(Error::Gap("FIX duplicate Logon")),
            "1" => {
                // The answer has to mirror the text, and FIX permits no field that would mirror
                // an empty one or one with anything but printable ASCII.
                let Some(test @ Value::Id(_)) = test else {
                    return Err(Error::Gap("FIX TestReqID cannot be echoed"));
                };
                let answer = Fields::new(self.config.role).with("TestReqID", test)?;
                self.control("0", answer).await?;
            }
            "0" if self.probe.as_ref().is_some_and(
                |(id, _)| matches!(&test, Some(Value::Id(test)) if test.as_str() == id),
            ) =>
            {
                self.probe = None;
            }
            "5" => {
                self.control("5", Fields::new(self.config.role)).await?;
                self.clean = true;
                return Ok(true);
            }
            // A recovery request changes the expected inbound sequence, which this
            // session does not implement. The boundary is reported at the request
            // rather than left to surface as a later sequence mismatch.
            "2" => return Err(Error::Gap("FIX ResendRequest is unsupported")),
            "4" => return Err(Error::Gap("FIX SequenceReset-GapFill is unsupported")),
            _ => (),
        }
        Ok(false)
    }
    /// Hold later sends to the order and message limits a `LimitResponse <XLR>` states.
    ///
    /// Limits are kept per interval: an entry replaces the limit in force for its own interval,
    /// and leaves those for other intervals in force beside it.
    ///
    /// The reply has already been delivered, so an entry that sets no budget is not lost.
    /// Three kinds of entry set none, and leave the budgets in force as they are:
    /// - A subscription limit, type 3: `SUBSCRIPTION_LIMIT` in the market data dictionary, and
    ///   `SubscriptionLimit` in the binary schema. By that name it is neither an order nor a
    ///   message limit. Binance does not document what one unit of it is.
    /// - A type that neither lists. What it counts is unknown.
    /// - An order or message limit without a known interval; see [`reset_window`].
    ///
    /// A count or maximum that is missing or negative is malformed in an entry of any type.
    fn observe_limits(&mut self, value: Option<&Value>) -> Result<(), Error> {
        let Some(Value::Group(entries)) = value else {
            return Err(Error::Gap("FIX LimitResponse indicators missing"));
        };
        for entry in entries {
            let (Some(Value::Code(kind)), Some(count), Some(maximum)) = (
                entry.get("LimitType"),
                limit_number(entry, "LimitCount")?,
                limit_number(entry, "LimitMax")?,
            ) else {
                return Err(Error::Gap("FIX required limit evidence missing"));
            };
            match kind.as_str() {
                "1" => {
                    if let Some(window) = reset_window(entry)? {
                        self.config.budgets.spot.observe_order_window(
                            window,
                            count,
                            maximum,
                            self.config.clock.now_millis()?,
                        )?;
                    }
                }
                "2" => {
                    if let Some(window) = reset_window(entry)? {
                        self.messages
                            .observe(Duration::from_millis(window), count, maximum)?;
                    }
                }
                _ => (),
            }
        }
        Ok(())
    }
    async fn command(&mut self, command: Command) -> Result<(), Error> {
        let (id, request, deadline, reply) = match command {
            Command::SetExitReserve { messages, reply } => {
                let result = if self.stop.is_cancelled() {
                    Err(Error::Gap("FIX generation retired before reserve update"))
                } else {
                    self.config.exit_reserve = messages;
                    Ok(())
                };
                let _ = reply.send(result);
                return Ok(());
            }
            Command::Send {
                id,
                request,
                deadline,
                reply,
            } => (id, request, deadline, reply),
        };
        let mut evidence = attempt(self.generation, &id, &request, None, Outcome::NotSent);
        let prepared = self.prepare(&id, &request, deadline, reply.is_closed());
        let (header, bytes) = match prepared {
            Ok(value) => value,
            Err(error) => {
                let _ = reply.send(Err(SendFailure {
                    attempt: evidence,
                    error,
                    request: Some(request),
                }));
                return Ok(());
            }
        };
        if reply.is_closed() || Instant::now() >= deadline || self.stop.is_cancelled() {
            let _ = reply.send(Err(SendFailure {
                attempt: evidence,
                error: Error::Gap("FIX queued request canceled or expired"),
                request: Some(request),
            }));
            return Ok(());
        }
        if let Err(error) = self.reserve_subscription(&request) {
            let _ = reply.send(Err(SendFailure {
                attempt: evidence,
                error,
                request: Some(request),
            }));
            return Ok(());
        }
        evidence.sequence = Some(header.sequence);
        evidence.outcome = if request.kind.mutation() {
            Outcome::Unknown
        } else {
            Outcome::ReadFailed
        };
        self.used.insert(id.as_str().into());
        self.attempts.insert(id.as_str().into(), evidence.clone());
        match self.write(&bytes, true).await {
            Ok(()) => {
                self.release_subscription(&request);
                let _ = reply.send(Ok(evidence));
                Ok(())
            }
            Err(error) => {
                let _ = reply.send(Err(SendFailure {
                    attempt: evidence,
                    error,
                    request: None,
                }));
                Err(Error::Gap("FIX generation lost during a write"))
            }
        }
    }
    fn prepare(
        &mut self,
        id: &RequestId,
        request: &Request,
        deadline: Instant,
        canceled: bool,
    ) -> Result<(Header, Zeroizing<Vec<u8>>), Error> {
        if !self.authenticated {
            return Err(Error::Validation("FIX Logon acknowledgment required"));
        }
        if canceled || self.stop.is_cancelled() || Instant::now() >= deadline {
            return Err(Error::Gap("FIX queued request canceled or expired"));
        }
        if self.used.contains(id.as_str()) {
            return Err(Error::Validation("FIX local request identity reused"));
        }
        if request.fields.role != self.config.role {
            return Err(Error::Validation("FIX request/session role mismatch"));
        }
        self.subscription_admission(request)?;
        let header = self.header()?;
        let bytes = self.encode(request.kind.code(), &request.fields, &header)?;
        let count = request.order_count()?;
        let mut refusal = Refusal::default();
        let message = self.messages.check_reserved(
            self.config.exit_reserve,
            matches!(
                request.kind,
                super::RequestKind::CancelOrder | super::RequestKind::CancelAll
            ),
            &mut refusal,
        );
        let cost = Cost {
            cancels_past_order_limit: request.cancels_past_order_limit(),
            ..Cost::placing(count)
        };
        let budgets = &self.config.budgets.spot;
        budgets.with_receipt_retry(
            self.config.clock.as_ref(),
            self.config.clock.now_millis()?,
            |now| budgets.admit_placements(cost, now, refusal),
        )?;
        message.commit();
        Ok((header, bytes))
    }
    fn subscription_admission(&self, request: &Request) -> Result<(), Error> {
        if request.kind != super::RequestKind::MarketData {
            return Ok(());
        }
        let id = request
            .identities()
            .get("MDReqID")
            .cloned()
            .ok_or(Error::Validation("FIX market identity"))?;
        if request.fields.get("SubscriptionRequestType") == Some(&Value::Code("2".into())) {
            return Ok(());
        }
        if self.subscriptions.contains_key(&id) {
            return Err(Error::Validation("FIX market subscription identity reused"));
        }
        let Some(Value::Group(symbols)) = request.fields.get("NoRelatedSym") else {
            return Err(Error::Validation("FIX subscription symbols"));
        };
        let types = request
            .fields
            .get("NoMDEntryTypes")
            .map(wire_value)
            .transpose()?
            .unwrap_or_default();
        let depth = request
            .fields
            .get("MarketDepth")
            .map(wire_value)
            .transpose()?
            .unwrap_or_default();
        let streams = symbols
            .iter()
            .map(|s| {
                s.get("Symbol")
                    .map(wire_value)
                    .transpose()?
                    .map(|symbol| format!("{symbol}:{types}:{depth}"))
                    .ok_or(Error::Validation("FIX subscription symbol"))
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        if self
            .subscriptions
            .values()
            .map(BTreeSet::len)
            .sum::<usize>()
            .checked_add(streams.len())
            .is_none_or(|n| n > 1000)
        {
            return Err(Error::Validation("FIX documented 1000 stream limit"));
        }
        // Unsubscribe confirmation contract: the venue defines no success
        // acknowledgment for 263=2, only a MarketDataRequestReject <Y> for
        // invalid requests. Operator policy (issue #11) treats a cleanly
        // written unsubscribe as confirmed removal - the inference belongs to
        // consuming clients - so a written unsubscribe releases its slot and
        // a late <Y> for the released identity remains delivered evidence.
        Ok(())
    }
    fn reserve_subscription(&mut self, request: &Request) -> Result<(), Error> {
        if request.kind != super::RequestKind::MarketData
            || request.fields.get("SubscriptionRequestType") != Some(&Value::Code("1".into()))
        {
            return Ok(());
        }
        let id = request
            .identities()
            .get("MDReqID")
            .cloned()
            .ok_or(Error::Validation("FIX market identity"))?;
        let Some(Value::Group(symbols)) = request.fields.get("NoRelatedSym") else {
            return Err(Error::Validation("FIX market symbols"));
        };
        let streams = symbols
            .iter()
            .map(|s| {
                s.get("Symbol")
                    .map(wire_value)
                    .transpose()?
                    .ok_or(Error::Validation("FIX market symbol"))
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        self.subscriptions.insert(id, streams);
        Ok(())
    }
    /// Release a subscription slot after its unsubscribe was written without
    /// error. Removal is confirmed by the absence of a `<Y>` rejection per the
    /// documented operator policy; a late rejection is still delivered as an
    /// event and its identity becomes reusable only through this release.
    fn release_subscription(&mut self, request: &Request) {
        if request.kind != super::RequestKind::MarketData
            || request.fields.get("SubscriptionRequestType") != Some(&Value::Code("2".into()))
        {
            return;
        }
        if let Some(id) = request.identities().get("MDReqID").cloned() {
            self.subscriptions.remove(&id);
        }
    }
    fn timer(&self) -> Result<Instant, Error> {
        if !self.authenticated {
            return expiry(self.last_sent, self.config.timeout);
        }
        let probe = match &self.probe {
            Some((_, deadline)) => *deadline,
            None => expiry(self.last_received, self.config.heartbeat)?,
        };
        Ok(expiry(self.last_sent, self.config.heartbeat)?.min(probe))
    }
    async fn tick(&mut self) -> Result<(), Error> {
        if !self.authenticated {
            return Err(Error::Gap("FIX Logon acknowledgment timeout"));
        }
        let now = Instant::now();
        if self
            .probe
            .as_ref()
            .is_some_and(|(_, deadline)| now >= *deadline)
        {
            return Err(Error::Gap("FIX heartbeat probe not answered"));
        }
        if self.probe.is_none() && now >= expiry(self.last_received, self.config.heartbeat)? {
            let id = format!("probe-{}-{}", self.generation, self.outgoing);
            self.control(
                "1",
                Fields::new(self.config.role)
                    .with("TestReqID", Value::Id(super::WireId::new(id.clone())?))?,
            )
            .await?;
            self.probe = Some((id, expiry(Instant::now(), self.config.heartbeat)?));
        } else if now >= expiry(self.last_sent, self.config.heartbeat)? {
            self.control("0", Fields::new(self.config.role)).await?;
        }
        Ok(())
    }
    /// Serve the session until it ends. Returns whether the venue's Logout ended it, and not
    /// the caller's shutdown.
    async fn drive(&mut self) -> Result<bool, Error> {
        self.logon().await?;
        let mut chunk = Zeroizing::new([0_u8; 8192]);
        loop {
            if let Some(message) = self.next_message()? {
                if self.incoming(message).await? {
                    return Ok(true);
                }
                continue;
            }
            if self.stop.is_cancelled() {
                self.control("5", Fields::new(self.config.role)).await?;
                self.clean = true;
                return Ok(false);
            }
            let timer = self.timer()?;
            tokio::select! {
                ()=self.stop.cancelled()=>{},
                ()=tokio::time::sleep_until(timer)=>self.tick().await?,
                result=self.stream.read(chunk.as_mut_slice())=>{let n=result.map_err(|_|Error::Gap("FIX TCP read failed"))?;if n==0{return Err(Error::Gap(if self.input.is_empty(){"FIX transport closed"}else{"FIX transport closed with partial frame"}));}self.input.extend_from_slice(&chunk[..n]);},
                command=self.commands.recv()=>{if let Some(command)=command{self.command(command).await?;}else{self.stop.cancel();}}
            }
        }
    }
    /// Own this generation until shutdown/transport loss, emitting its accepted prefix
    /// before Gap/Retired, with the whole messages that had been read when it ended, up to the
    /// first frame whose length, checksum or framing header is wrong. Those that do not decode
    /// or that name another session are reported by a Gap instead. Nothing more is read then, so
    /// what the venue had sent beyond them is lost. Every queued request gets a typed refusal on
    /// retirement.
    /// Run in the caller's runtime and join its task; no background reconnection occurs.
    ///
    /// # Errors
    /// Returns lifecycle/diagnostic delivery errors. Venue/transport failures are
    /// delivered through `Event::Gap`, with IDs retained for late-answer reconciliation.
    pub async fn run(mut self) -> Result<(), Error> {
        let logout = match self.drive().await {
            Ok(logout) => logout,
            Err(error) => {
                self.failures.push(error);
                false
            }
        };
        if let Err(error) = self.deliver_rest() {
            self.failures.push(error);
        } else if logout && !self.input.is_empty() {
            self.failures
                .push(Error::Gap("FIX Logout followed by a partial frame"));
        }
        self.commands.close();
        while let Some(command) = self.commands.recv().await {
            match command {
                Command::SetExitReserve { reply, .. } => {
                    let _ = reply.send(Err(Error::Gap(
                        "FIX generation retired before reserve update",
                    )));
                }
                Command::Send {
                    id, request, reply, ..
                } => {
                    let _ = reply.send(Err(SendFailure {
                        attempt: attempt(self.generation, &id, &request, None, Outcome::NotSent),
                        error: Error::Gap("FIX generation retired before send"),
                        request: Some(request),
                    }));
                }
            }
        }
        let shutdown = tokio::time::timeout(self.config.timeout, self.stream.shutdown()).await;
        self.lease
            .retire(self.clean && matches!(shutdown, Ok(Ok(()))))?;
        for error in std::mem::take(&mut self.failures) {
            self.emit(Event::Gap {
                generation: self.generation,
                error,
                attempts: self.attempts.values().cloned().collect(),
            })?;
        }
        self.emit(Event::Retired(self.generation))
    }
}

/// A number of one `LimitResponse <XLR>` entry, or `None` if the entry does not state it.
fn limit_number(entry: &Fields, name: &str) -> Result<Option<u64>, Error> {
    match entry.get(name) {
        None => Ok(None),
        Some(Value::Integer(v)) => u64::try_from(*v)
            .map(Some)
            .map_err(|_| Error::Gap("FIX negative limit evidence")),
        Some(Value::Unsigned(v)) => Ok(Some(*v)),
        Some(_) => Err(Error::Gap("FIX limit evidence is not a number")),
    }
}
/// The milliseconds after which a limit resets, or `None` if the entry does not say.
///
/// [`LimitResponse <XLR>`](https://developers.binance.com/en/docs/products/spot/fix-api#limitresponse)
/// makes the interval and its unit optional, each by itself. Without one of them, or with a
/// unit that is not listed there, the limit has no known window, and none is assumed.
fn reset_window(entry: &Fields) -> Result<Option<u64>, Error> {
    let interval = limit_number(entry, "LimitResetInterval")?;
    let unit = match entry.get("LimitResetIntervalResolution") {
        Some(Value::Code(unit)) => match unit.as_str() {
            "s" => Some(1000),
            "m" => Some(60_000),
            "h" => Some(3_600_000),
            "d" => Some(86_400_000),
            _ => None,
        },
        _ => None,
    };
    let (Some(interval), Some(unit)) = (interval, unit) else {
        return Ok(None);
    };
    interval
        .checked_mul(unit)
        .map(Some)
        .ok_or(Error::Gap("FIX limit interval overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BudgetLimits, Budgets, Credentials, Signer};
    struct Synthetic;
    impl Signer for Synthetic {
        fn sign(&self, _: &[u8]) -> Result<String, Error> {
            Ok("synthetic-signature".into())
        }
    }
    fn setup() -> (Session, Events, SessionDriver, tokio::io::DuplexStream) {
        let config = Config::new(
            Role::OrderEntry,
            CompId::new("CLIENT").unwrap(),
            Credentials::external_ed25519("synthetic", Arc::new(Synthetic)).unwrap(),
            super::super::AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
        )
        .unwrap()
        .heartbeat(5)
        .unwrap();
        let lease = config
            .budgets
            .connect(config.role, &config.component, config.heartbeat)
            .unwrap();
        let (client, peer) = tokio::io::duplex(8192);
        let (session, events, driver) = Session::assemble(config, Box::new(client), lease, 1);
        (session, events, driver, peer)
    }
    /// The units of `LimitResetIntervalResolution (25008)` on the
    /// [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#limitresponse).
    #[test]
    fn a_reset_interval_has_the_length_of_its_documented_unit() {
        for (unit, milliseconds) in [
            ("s", 1000),
            ("m", 60_000),
            ("h", 3_600_000),
            ("d", 86_400_000),
        ] {
            for interval in [1, 3] {
                let entry = Fields::new(Role::OrderEntry)
                    .with(
                        "LimitResetInterval",
                        Value::Integer(i64::try_from(interval).unwrap()),
                    )
                    .unwrap()
                    .with("LimitResetIntervalResolution", Value::Code(unit.into()))
                    .unwrap();
                assert_eq!(
                    reset_window(&entry).unwrap(),
                    Some(interval * milliseconds),
                    "{interval}{unit}"
                );
            }
        }
    }
    fn frame(body: &str) -> Vec<u8> {
        let body = body.replace('|', "\x01");
        let mut bytes = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
        let sum = bytes.iter().fold(0_u8, |a, b| a.wrapping_add(*b));
        bytes.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
        bytes
    }
    async fn read(peer: &mut tokio::io::DuplexStream) -> Message {
        let mut bytes = vec![];
        loop {
            bytes.push(peer.read_u8().await.unwrap());
            if bytes.len() >= 7
                && bytes[bytes.len() - 7..].starts_with(b"10=")
                && bytes.last() == Some(&1)
            {
                break;
            }
        }
        super::super::decode(Role::OrderEntry, &bytes).unwrap()
    }
    async fn acknowledge(peer: &mut tokio::io::DuplexStream) {
        assert_eq!(read(peer).await.kind.as_str(), "A");
        peer.write_all(&frame("35=A|34=1|49=SPOT|56=CLIENT|52=20260927-01:02:03.000001|98=0|108=5|25037=synthetic-server|")).await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn account_refusal_preserves_session_message_capacity_and_controls_use_total_limit() {
        let (_session, _events, mut driver, mut peer) = setup();
        driver.authenticated = true;
        driver.config = driver.config.clone().with_exit_reserve(1);
        driver
            .messages
            .observe(Duration::from_secs(10), 0, 2)
            .unwrap();
        driver
            .config
            .budgets
            .spot
            .observe_order_window(10_000, 1, 1, driver.config.clock.now_millis().unwrap())
            .unwrap();
        let request = order_request("refused");
        assert!(matches!(
            driver.prepare(
                &RequestId::new("refused").unwrap(),
                &request,
                Instant::now() + Duration::from_secs(1),
                false
            ),
            Err(Error::Admission { .. })
        ));
        let limits =
            super::super::Request::builder(Role::OrderEntry, super::super::RequestKind::Limits)
                .field(
                    "ReqID",
                    Value::Id(super::super::WireId::new("limits").unwrap()),
                )
                .unwrap()
                .build()
                .unwrap();
        // Account-refused placement did not consume the one ordinary session slot.
        driver
            .prepare(
                &RequestId::new("limits").unwrap(),
                &limits,
                Instant::now() + Duration::from_secs(1),
                false,
            )
            .unwrap();
        assert!(matches!(
            driver.prepare(
                &RequestId::new("limits-again").unwrap(),
                &limits,
                Instant::now() + Duration::from_secs(1),
                false
            ),
            Err(Error::Admission { .. })
        ));
        driver
            .control("0", Fields::new(Role::OrderEntry))
            .await
            .unwrap();
        assert_eq!(read(&mut peer).await.kind.as_str(), "0");
        assert!(matches!(
            driver.control("0", Fields::new(Role::OrderEntry)).await,
            Err(Error::Admission { .. })
        ));
        driver.stream.shutdown().await.unwrap();
        driver.lease.retire(true).unwrap();
    }

    fn order_request(id: &str) -> Request {
        super::super::Request::builder(Role::OrderEntry, super::super::RequestKind::NewOrderSingle)
            .field(
                "ClOrdID",
                Value::ClientId(super::super::ClientId::new(id).unwrap()),
            )
            .unwrap()
            .field(
                "Symbol",
                Value::Symbol(crate::Symbol::new("BTCUSDT").unwrap()),
            )
            .unwrap()
            .field("Side", Value::Code("1".into()))
            .unwrap()
            .field("OrdType", Value::Code("1".into()))
            .unwrap()
            .field("OrderQty", Value::Quantity(crate::Decimal::ONE))
            .unwrap()
            .build()
            .unwrap()
    }

    /// A wall clock that stands still, so that a wait is exact.
    struct StillClock;
    impl crate::Clock for StillClock {
        fn now_millis(&self) -> Result<u64, Error> {
            Ok(1_700_000_001_000)
        }
    }

    /// An order has to fit the session's messages and the account's orders, so its refusal
    /// gives the longer wait, whichever of the two needs it.
    #[tokio::test(start_paused = true)]
    async fn a_refused_order_waits_for_the_longer_of_its_message_and_order_limits() {
        for (messages, orders) in [(5_000, 20_000), (20_000, 5_000)] {
            let (_session, _events, mut driver, _peer) = setup();
            driver.authenticated = true;
            driver.config.clock = Arc::new(StillClock);
            let now = driver.config.clock.now_millis().unwrap();
            driver
                .messages
                .observe(Duration::from_millis(messages), 1, 1)
                .unwrap();
            driver
                .config
                .budgets
                .spot
                .observe_order_window(orders, 1, 1, now)
                .unwrap();
            let refused = driver.prepare(
                &RequestId::new("order").unwrap(),
                &order_request("order"),
                Instant::now() + Duration::from_secs(1),
                false,
            );
            assert!(
                matches!(refused, Err(Error::Admission { retry_after })
                    if retry_after == Duration::from_secs(20)),
                "{messages} {orders}"
            );
            driver.stream.shutdown().await.unwrap();
            driver.lease.retire(true).unwrap();
        }
    }

    fn limits_request(id: &str) -> Request {
        Request::builder(Role::OrderEntry, super::super::RequestKind::Limits)
            .field("ReqID", Value::Id(super::super::WireId::new(id).unwrap()))
            .unwrap()
            .build()
            .unwrap()
    }

    fn assert_recovered(failure: SendFailure, fields: *const super::super::Field) {
        assert_eq!(failure.attempt.outcome, Outcome::NotSent);
        assert_eq!(failure.attempt.sequence, None);
        let request = failure.request.unwrap();
        assert_eq!(request.fields().fields().as_ptr(), fields);
        assert_eq!(request.identities(), failure.attempt.identities);
    }

    #[tokio::test(start_paused = true)]
    async fn unsent_refusals_return_the_owned_request_without_reconstruction() {
        let (mut session, _events, mut driver, _peer) = setup();
        let request = limits_request("unauthenticated");
        let fields = request.fields().fields().as_ptr();
        let mut send = Box::pin(session.send(RequestId::new("unauthenticated").unwrap(), request));
        assert!(futures_util::poll!(send.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        assert_recovered(send.await.unwrap_err(), fields);

        driver.authenticated = true;
        let request = limits_request("expired");
        let fields = request.fields().fields().as_ptr();
        let mut send = Box::pin(session.send(RequestId::new("expired").unwrap(), request));
        assert!(futures_util::poll!(send.as_mut()).is_pending());
        let mut command = driver.commands.recv().await.unwrap();
        if let Command::Send { deadline, .. } = &mut command {
            *deadline = Instant::now();
        }
        driver.command(command).await.unwrap();
        assert_recovered(send.await.unwrap_err(), fields);

        session.timeout = Duration::MAX;
        let request = limits_request("deadline");
        let fields = request.fields().fields().as_ptr();
        assert_recovered(
            session
                .send(RequestId::new("deadline").unwrap(), request)
                .await
                .unwrap_err(),
            fields,
        );
        session.timeout = Duration::from_secs(1);
        drop(driver);
        let request = limits_request("closed");
        let fields = request.fields().fields().as_ptr();
        assert_recovered(
            session
                .send(RequestId::new("closed").unwrap(), request)
                .await
                .unwrap_err(),
            fields,
        );
    }

    #[tokio::test(start_paused = true)]
    async fn interrupted_attribution_and_failed_writes_never_return_a_retryable_request() {
        let (session, _events, mut driver, peer) = setup();
        let mut send =
            Box::pin(session.send(RequestId::new("lost").unwrap(), limits_request("lost")));
        assert!(futures_util::poll!(send.as_mut()).is_pending());
        drop(driver.commands.recv().await.unwrap());
        let failure = send.await.unwrap_err();
        assert_eq!(failure.attempt.outcome, Outcome::Unknown);
        assert!(failure.request.is_none());

        driver.authenticated = true;
        drop(peer);
        let mut send =
            Box::pin(session.send(RequestId::new("write").unwrap(), limits_request("write")));
        assert!(futures_util::poll!(send.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        assert!(driver.command(command).await.is_err());
        let failure = send.await.unwrap_err();
        assert_eq!(failure.attempt.outcome, Outcome::ReadFailed);
        assert_eq!(failure.attempt.sequence, Some(1));
        assert!(failure.request.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn retirement_returns_each_unwritten_request() {
        let (session, _events, driver, _peer) = setup();
        let request = limits_request("retired");
        let fields = request.fields().fields().as_ptr();
        let mut send = Box::pin(session.send(RequestId::new("retired").unwrap(), request));
        assert!(futures_util::poll!(send.as_mut()).is_pending());
        session.shutdown();
        driver.run().await.unwrap();
        assert_recovered(send.await.unwrap_err(), fields);
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_reserve_acknowledges_fifo_replacement_without_resetting_messages() {
        let (session, _events, mut driver, mut peer) = setup();
        driver.authenticated = true;
        driver
            .messages
            .observe(Duration::from_secs(10), 0, 3)
            .unwrap();
        let mut first =
            Box::pin(session.send(RequestId::new("first").unwrap(), limits_request("first")));
        assert!(futures_util::poll!(first.as_mut()).is_pending());
        let mut update = Box::pin(session.set_exit_reserve(2));
        assert!(futures_util::poll!(update.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        assert_eq!(first.await.unwrap().sequence, Some(1));
        assert_eq!(read(&mut peer).await.kind.as_str(), "XLQ");
        assert!(futures_util::poll!(update.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        update.await.unwrap();
        assert!(matches!(
            driver.prepare(
                &RequestId::new("refused").unwrap(),
                &limits_request("refused"),
                Instant::now() + Duration::from_secs(1),
                false
            ),
            Err(Error::Admission { .. })
        ));
        let mut release = Box::pin(session.set_exit_reserve(0));
        assert!(futures_util::poll!(release.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        release.await.unwrap();
        let mut next =
            Box::pin(session.send(RequestId::new("next").unwrap(), limits_request("next")));
        assert!(futures_util::poll!(next.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        assert_eq!(next.await.unwrap().sequence, Some(2));
        assert_eq!(read(&mut peer).await.kind.as_str(), "XLQ");
        let mut protect = Box::pin(session.set_exit_reserve(3));
        assert!(futures_util::poll!(protect.as_mut()).is_pending());
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        protect.await.unwrap();
        driver
            .control("0", Fields::new(Role::OrderEntry))
            .await
            .unwrap();
        assert_eq!(read(&mut peer).await.kind.as_str(), "0");
        assert!(matches!(
            driver.control("0", Fields::new(Role::OrderEntry)).await,
            Err(Error::Admission { .. })
        ));
        driver.stream.shutdown().await.unwrap();
        driver.lease.retire(true).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_reserve_enqueued_update_survives_caller_cancellation() {
        let (session, _events, mut driver, _peer) = setup();
        driver.authenticated = true;
        driver
            .messages
            .observe(Duration::from_secs(10), 0, 2)
            .unwrap();
        let mut update = Box::pin(session.set_exit_reserve(2));
        assert!(futures_util::poll!(update.as_mut()).is_pending());
        drop(update);
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        assert!(matches!(
            driver.prepare(
                &RequestId::new("refused").unwrap(),
                &limits_request("refused"),
                Instant::now() + Duration::from_secs(1),
                false
            ),
            Err(Error::Admission { .. })
        ));
        driver.stream.shutdown().await.unwrap();
        driver.lease.retire(true).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_reserve_pending_and_later_updates_report_retirement() {
        let (session, mut events, driver, mut peer) = setup();
        let mut update = Box::pin(session.set_exit_reserve(1));
        assert!(futures_util::poll!(update.as_mut()).is_pending());
        session.shutdown();
        driver.run().await.unwrap();
        assert!(matches!(
            update.await,
            Err(Error::Gap("FIX generation retired before reserve update"))
        ));
        assert!(matches!(
            session.set_exit_reserve(0).await,
            Err(Error::Gap("FIX generation retired before reserve update"))
        ));
        assert_eq!(
            peer.read_u8().await.unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
        assert!(matches!(
            events.recv().await,
            Some(Event::Gap {
                error: Error::Gap("FIX write canceled; outcome uncertain"),
                ..
            })
        ));
        assert!(matches!(events.recv().await, Some(Event::Retired(1))));
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_reserve_running_driver_applies_before_acknowledged_application() {
        let (session, mut events, mut driver, mut peer) = setup();
        driver
            .messages
            .observe(Duration::from_secs(10), 0, 3)
            .unwrap();
        let owner = tokio::spawn(driver.run());
        acknowledge(&mut peer).await;
        assert!(matches!(
            events.recv().await,
            Some(Event::Established { .. })
        ));
        session.set_exit_reserve(2).await.unwrap();
        let refused = session
            .send(
                RequestId::new("refused").unwrap(),
                limits_request("refused"),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.attempt.outcome, Outcome::NotSent);
        assert!(matches!(refused.error, Error::Admission { .. }));
        session.set_exit_reserve(0).await.unwrap();
        assert_eq!(
            session
                .send(RequestId::new("sent").unwrap(), limits_request("sent"))
                .await
                .unwrap()
                .sequence,
            Some(2)
        );
        assert_eq!(read(&mut peer).await.kind.as_str(), "XLQ");
        session.shutdown();
        assert_eq!(read(&mut peer).await.kind.as_str(), "5");
        assert!(matches!(events.recv().await, Some(Event::Retired(1))));
        owner.await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn silence_requires_a_probe_and_its_exact_echo_before_failure() {
        let (_session, mut events, driver, mut peer) = setup();
        let owner = tokio::spawn(driver.run());
        acknowledge(&mut peer).await;
        assert!(matches!(
            events.recv().await,
            Some(Event::Established { .. })
        ));
        tokio::time::advance(Duration::from_secs(5)).await;
        let probe = read(&mut peer).await;
        assert_eq!(probe.kind.as_str(), "1");
        let id = probe.field("TestReqID").map(wire_value).unwrap().unwrap();
        peer.write_all(&frame(&format!(
            "35=0|34=2|49=SPOT|56=CLIENT|52=20260927-01:02:03.000002|112={id}|"
        )))
        .await
        .unwrap();
        assert!(
            matches!(events.recv().await,Some(Event::Message{message,..}) if message.kind.as_str()=="0")
        );
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(read(&mut peer).await.kind.as_str(), "1");
        tokio::time::advance(Duration::from_secs(5)).await;
        assert!(matches!(
            events.recv().await,
            Some(Event::Gap {
                error: Error::Gap("FIX heartbeat probe not answered"),
                ..
            })
        ));
        assert!(matches!(events.recv().await, Some(Event::Retired(_))));
        owner.await.unwrap().unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn expired_and_canceled_queued_requests_never_reach_the_wire() {
        let (session, mut events, mut driver, mut peer) = setup();
        let request =
            super::super::Request::builder(Role::OrderEntry, super::super::RequestKind::Limits)
                .field(
                    "ReqID",
                    Value::Id(super::super::WireId::new("expired").unwrap()),
                )
                .unwrap()
                .build()
                .unwrap();
        let command_id = RequestId::new("expired-local").unwrap();
        let copy = session.clone();
        let queued = tokio::spawn(async move { copy.send(command_id, request).await });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(11)).await;
        // Authenticate first so the fixture specifically exercises deadline refusal.
        driver.logon().await.unwrap();
        acknowledge(&mut peer).await;
        let mut chunk = [0_u8; 1024];
        let n = driver.stream.read(&mut chunk).await.unwrap();
        driver.input.extend_from_slice(&chunk[..n]);
        let message = driver.next_message().unwrap().unwrap();
        driver.incoming(message).await.unwrap();
        assert!(matches!(
            events.recv().await,
            Some(Event::Established { .. })
        ));
        let command = driver.commands.recv().await.unwrap();
        driver.command(command).await.unwrap();
        let error = queued.await.unwrap().unwrap_err();
        assert_eq!(error.attempt.outcome, Outcome::NotSent);
        assert!(error.attempt.sequence.is_none());
        let (tx, rx) = oneshot::channel();
        drop(rx);
        let request =
            super::super::Request::builder(Role::OrderEntry, super::super::RequestKind::Limits)
                .field(
                    "ReqID",
                    Value::Id(super::super::WireId::new("canceled").unwrap()),
                )
                .unwrap()
                .build()
                .unwrap();
        driver
            .command(Command::Send {
                id: RequestId::new("canceled-local").unwrap(),
                request,
                deadline: Instant::now() + Duration::from_secs(10),
                reply: tx,
            })
            .await
            .unwrap();
        assert!(driver.attempts.is_empty());
        session.shutdown();
        driver
            .control("5", Fields::new(Role::OrderEntry))
            .await
            .unwrap();
        driver.stream.shutdown().await.unwrap();
        driver.lease.retire(true).unwrap();
        assert_eq!(read(&mut peer).await.kind.as_str(), "5");
    }
}
