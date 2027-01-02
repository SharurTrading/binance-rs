// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A loopback REST venue, on which the offline tests run what a Demo probe does.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// A request as the venue reads it. The client sends the parameters of a `GET` in the query, and
/// those of every other method in the body.
#[derive(Clone, Debug)]
pub struct Request {
    /// The method and the path.
    pub route: String,
    pub parameters: BTreeMap<String, String>,
    /// Whether the reply has to be SBE.
    #[allow(dead_code, reason = "only Spot answers in SBE")]
    pub sbe: bool,
}

/// Status, media type and body.
pub type Reply = (u16, &'static str, Vec<u8>);

/// A successful JSON reply.
pub fn json(body: &str) -> Reply {
    (200, "application/json", body.into())
}

pub struct Loopback {
    pub url: String,
    asked: Arc<Mutex<Vec<Request>>>,
    venue: JoinHandle<()>,
}

impl Loopback {
    pub async fn new(mut answer: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::<Mutex<Vec<Request>>>::default();
        let record = asked.clone();
        let venue = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read(&mut stream).await;
                record.lock().unwrap().push(request.clone());
                let (status, media, body) = answer(&request);
                let head = format!(
                    "HTTP/1.1 {status} fixture\r\nConnection: close\r\nContent-Type: {media}\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                let reply = [head.into_bytes(), body].concat();
                stream.write_all(&reply).await.unwrap();
            }
        });
        Self { url, asked, venue }
    }

    /// The parameters of each request to this route so far, in order.
    pub fn asked(&self, route: &str) -> Vec<BTreeMap<String, String>> {
        let asked = self.asked.lock().unwrap();
        let asked = asked.iter().filter(|request| request.route == route);
        asked.map(|request| request.parameters.clone()).collect()
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.venue.abort();
    }
}

async fn read(stream: &mut TcpStream) -> Request {
    let mut bytes = Vec::new();
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") {
            break end + 4;
        }
        assert!(stream.read_buf(&mut bytes).await.unwrap() > 0);
    };
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let headers = head.to_lowercase();
    let header = |name: &str| headers.lines().find_map(|line| line.strip_prefix(name));
    let length = header("content-length: ").map_or(0, |length| length.parse().unwrap());
    while bytes.len() < end + length {
        assert!(stream.read_buf(&mut bytes).await.unwrap() > 0);
    }
    let first = head.lines().next().unwrap();
    let asked = first.strip_suffix(" HTTP/1.1").unwrap();
    let (route, query) = asked.split_once('?').unwrap_or((asked, ""));
    let body = &bytes[end..];
    let parameters = if body.is_empty() {
        query.as_bytes()
    } else {
        body
    };
    Request {
        route: route.to_owned(),
        parameters: url::form_urlencoded::parse(parameters)
            .into_owned()
            .collect(),
        sbe: header("accept: ") == Some("application/sbe"),
    }
}
