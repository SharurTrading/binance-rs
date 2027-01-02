// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A Margin v2 listen key never reaches diagnostics, errors or dependency logs.
//! One test owns this binary because both log collectors are process-wide.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{Credentials, WeightPools, margin};
use futures_util::{SinkExt, StreamExt};
use margin::UserDataEvent;
use margin::rest_requests::StartUserDataStreamV2;
use serde_json::json;
use std::fmt::Write as _;
use std::sync::Mutex;
use support::{HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

const KEY: &str = "synthetic-secret-listen-key";
static LINES: Mutex<String> = Mutex::new(String::new());

struct Logs;
impl log::Log for Logs {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        writeln!(LINES.lock().unwrap(), "log {}", record.args()).unwrap();
    }
    fn flush(&self) {}
}

struct Spans;
struct Fields<'a>(&'a mut String);
impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        write!(self.0, " {field}={value:?}").unwrap();
    }
}
impl tracing::Subscriber for Spans {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let mut lines = LINES.lock().unwrap();
        lines.push_str("span");
        attributes.record(&mut Fields(&mut lines));
        lines.push('\n');
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut Fields(&mut LINES.lock().unwrap()));
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut lines = LINES.lock().unwrap();
        lines.push_str("event");
        event.record(&mut Fields(&mut lines));
        lines.push('\n');
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Send the key as an unreadable identity and inside a malformed, an unknown and an expiry
/// event.
async fn venue_that_echoes_the_key() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (request, mut ws) = ServerBuilder::new()
            .accept(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        assert!(request.uri().path().ends_with(KEY));
        for event in [
            json!({"e":"balanceUpdate","E":1,"a":[KEY],"d":"1","T":1}),
            json!({"e":"balanceUpdate","E":1,"a":"BTC","d":[KEY],"T":1}),
            json!({"e":"futureKind","listenKey":KEY}),
            json!({"e":"listenKeyExpired","E":1,"listenKey":KEY}),
        ] {
            ws.send(Message::text(event.to_string())).await.unwrap();
        }
        while let Some(Ok(message)) = ws.next().await {
            if message.is_close() {
                break;
            }
        }
    });
    (url, server)
}

#[tokio::test]
async fn the_key_is_absent_from_debug_errors_and_dependency_logs() {
    log::set_logger(&Logs).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    tracing::subscriber::set_global_default(Spans).unwrap();
    let mut shown = String::new();

    let client = |url: &str| {
        margin::RestClient::new(
            margin::Config::with_pools(&WeightPools::new())
                .unwrap()
                .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
                .rest_url(url)
                .unwrap(),
        )
        .unwrap()
    };
    let start = StartUserDataStreamV2::new();
    let issue = HttpFixture::new(
        200,
        "",
        &json!({"listenKey":KEY,"future":KEY}).to_string(),
        None,
        false,
    )
    .await;
    let response = client(&issue.url)
        .start_user_data_stream_v2(&start, deadline())
        .await
        .unwrap();
    writeln!(shown, "{response:?}").unwrap();
    let key = response.data;
    issue.finish().await;

    // A refusal that echoes the key, and a malformed reply that contains it.
    for (status, body) in [
        (400, json!({"code":-1125,"msg":KEY}).to_string()),
        (200, json!({"listenKey":[KEY]}).to_string()),
    ] {
        let fixture = HttpFixture::new(status, "", &body, None, false).await;
        let error = client(&fixture.url)
            .start_user_data_stream_v2(&start, deadline())
            .await
            .unwrap_err();
        writeln!(shown, "{error:?} {error}").unwrap();
        fixture.finish().await;
    }

    let config = margin::WsConfig::with_pools(&WeightPools::new()).unwrap();
    let refused = HttpFixture::new(410, "", KEY, None, false).await;
    let error = margin::UserDataStream::connect(
        config
            .clone()
            .user_data_url(&refused.url.replace("http", "ws"))
            .unwrap(),
        &key,
    )
    .await
    .err()
    .unwrap();
    writeln!(shown, "{error:?} {error}").unwrap();
    refused.finish().await;

    let (url, server) = venue_that_echoes_the_key().await;
    let (_stream, mut events, driver) =
        margin::UserDataStream::connect(config.user_data_url(&url).unwrap(), &key)
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    let mut kinds = Vec::new();
    let owed = std::time::Duration::from_secs(20);
    while let Some(event) = tokio::time::timeout(owed, events.recv()).await.unwrap() {
        writeln!(shown, "{event:?}").unwrap();
        kinds.push(match event {
            UserDataEvent::Established(_) => "established",
            UserDataEvent::RecordLoss { .. } => "loss",
            UserDataEvent::Data { .. } => "data",
            UserDataEvent::KeyEnded { .. } => "ended",
            UserDataEvent::Retired(_) => "retired",
            other => panic!("{other:?}"),
        });
    }
    assert_eq!(
        kinds,
        ["established", "data", "loss", "data", "ended", "retired"]
    );
    driver.await.unwrap().unwrap();
    server.await.unwrap();

    assert!(!shown.contains(KEY), "{shown}");
    let logs = LINES.lock().unwrap();
    // Both collectors saw dependency output, so an absent key means something.
    assert!(logs.contains("log "), "{logs}");
    assert!(logs.contains("event"), "{logs}");
    assert!(!logs.contains(KEY), "{logs}");
}
