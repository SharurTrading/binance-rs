// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue's `listenKeyExpired` event time decodes in the shape this repository
//! pins and in the shape the venue's Demo environments send. The documented shape
//! is the JSON number pinned by `schema/usdm-streams.json` and
//! `schema/coinm-streams.json`, exercised by the corpus cases `stream-0030`,
//! `stream-0059`, `stream-0085` and `stream-0115`; the recorded shape is the JSON
//! string of the Demo frames below. Both decode to the event, and a non-numeric
//! time is a record loss, never an invented instant. The official pages' addresses:
//! <https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams>
//! <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams>

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{
    Credentials, Error, SensitiveString, WeightPools, coinm,
    coinm::event_payloads::UserPayload as CoinmUserPayload,
    coinm::streams::{StreamEvent as CoinmStreamEvent, StreamPayload as CoinmStreamPayload},
    usdm,
    usdm::event_payloads::UserPayload,
    usdm::streams::{StreamEvent, StreamPayload},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::FixedClock;
use tokio::net::TcpListener;
use tokio_websockets::{Limits, Message, ServerBuilder};

/// A frame recorded on Demo on 2026-12-06, after the listen key was deleted. Each market sent
/// its own event time as a JSON string. The listen key is a stand-in.
fn recorded_frame(product: &str) -> Value {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    cases
        .iter()
        .find(|case| {
            case["product"] == product && case["provenance"] == "recorded-demo-websocket-probe"
        })
        .unwrap()["response"]
        .clone()
}

fn demo_usdm_frame() -> Value {
    recorded_frame("usdm")
}

fn demo_coinm_frame() -> Value {
    recorded_frame("coinm")
}

// The documented number shape, from each product page's field example.
fn documented_usdm_frame() -> Value {
    json!({"e":"listenKeyExpired","E":1_736_996_475_556_i64,"listenKey":"synthetic-listen-key"})
}

fn documented_coinm_frame() -> Value {
    json!({"e":"listenKeyExpired","E":1_576_653_824_250_i64,"listenKey":"synthetic-listen-key"})
}

fn usdm_config() -> usdm::Config {
    usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(std::sync::Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn coinm_config() -> coinm::Config {
    coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(std::sync::Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

async fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}

#[test]
fn usdm_demo_string_event_time_decodes_to_listen_key_expired_event() {
    let event =
        serde_json::from_value::<usdm::stream_models::ListenKeyExpiredEvent>(demo_usdm_frame())
            .unwrap();
    assert_eq!(event.e, "listenKeyExpired");
    assert_eq!(event.upper_e, 1_796_528_057_821);
}

#[test]
fn usdm_documented_number_event_time_decodes_to_the_instant_it_states() {
    let event = serde_json::from_value::<usdm::stream_models::ListenKeyExpiredEvent>(
        documented_usdm_frame(),
    )
    .unwrap();
    assert_eq!(event.upper_e, 1_736_996_475_556);
}

#[test]
fn coinm_demo_string_event_time_decodes_to_listen_key_expired_event() {
    let event =
        serde_json::from_value::<coinm::stream_models::ListenKeyExpiredEvent>(demo_coinm_frame())
            .unwrap();
    assert_eq!(event.e, "listenKeyExpired");
    assert_eq!(event.upper_e, 1_796_525_863_186);
}

#[test]
fn coinm_documented_number_event_time_decodes_to_the_instant_it_states() {
    let event = serde_json::from_value::<coinm::stream_models::ListenKeyExpiredEvent>(
        documented_coinm_frame(),
    )
    .unwrap();
    assert_eq!(event.upper_e, 1_576_653_824_250);
}

#[test]
fn usdm_non_numeric_event_time_is_refused_without_an_invented_instant() {
    let mut frame = demo_usdm_frame();
    frame["E"] = json!("not-a-time");
    assert!(serde_json::from_value::<usdm::stream_models::ListenKeyExpiredEvent>(frame).is_err());
}

#[test]
fn coinm_non_numeric_event_time_is_refused_without_an_invented_instant() {
    let mut frame = demo_coinm_frame();
    frame["E"] = json!("not-a-time");
    assert!(serde_json::from_value::<coinm::stream_models::ListenKeyExpiredEvent>(frame).is_err());
}

#[tokio::test]
async fn usdm_demo_frame_arrives_on_the_user_stream_and_non_numeric_time_is_a_record_loss() {
    let (listener, url) = listener().await;
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (request, mut ws) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        assert_eq!(request.uri().path(), "/private/ws/synthetic-listen-key");
        ws.send(Message::text(demo_usdm_frame().to_string()))
            .await
            .unwrap();
        let mut malformed = demo_usdm_frame();
        malformed["E"] = json!("not-a-time");
        ws.send(Message::text(malformed.to_string())).await.unwrap();
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let (mut streams, driver) = usdm::Streams::user_data(
        usdm_config().streams_url(&url).unwrap(),
        &SensitiveString::new("synthetic-listen-key"),
    )
    .await
    .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(StreamEvent::Established(_))
    ));
    let Some(StreamEvent::Data {
        generation,
        payload: StreamPayload::User(UserPayload::ListenKeyExpired(event)),
        ..
    }) = streams.recv().await
    else {
        panic!("decoded listenKeyExpired event required, got a loss or gap instead");
    };
    assert_eq!(event.upper_e, 1_796_528_057_821);
    let Some(StreamEvent::RecordLoss {
        generation: lost_generation,
        stream: None,
        error: Error::MalformedEvent { kind, field, .. },
        ..
    }) = streams.recv().await
    else {
        panic!("record loss required for the non-numeric event time");
    };
    assert_eq!(kind, "listenKeyExpired");
    assert_eq!(field, "E");
    assert_eq!(generation, lost_generation);
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn coinm_demo_frame_arrives_on_the_user_stream_and_non_numeric_time_is_a_record_loss() {
    let (listener, url) = listener().await;
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (request, mut ws) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        assert_eq!(request.uri().path(), "/ws/synthetic-listen-key");
        ws.send(Message::text(demo_coinm_frame().to_string()))
            .await
            .unwrap();
        let mut malformed = demo_coinm_frame();
        malformed["E"] = json!("not-a-time");
        ws.send(Message::text(malformed.to_string())).await.unwrap();
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let (mut streams, driver) = coinm::Streams::user_data(
        coinm_config().streams_url(&url).unwrap(),
        &SensitiveString::new("synthetic-listen-key"),
    )
    .await
    .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(CoinmStreamEvent::Established(_))
    ));
    let Some(CoinmStreamEvent::Data {
        generation,
        payload: CoinmStreamPayload::User(CoinmUserPayload::ListenKeyExpired(event)),
        ..
    }) = streams.recv().await
    else {
        panic!("decoded listenKeyExpired event required, got a loss or gap instead");
    };
    assert_eq!(event.upper_e, 1_796_525_863_186);
    let Some(CoinmStreamEvent::RecordLoss {
        generation: lost_generation,
        stream: None,
        error: Error::MalformedEvent { kind, field, .. },
        ..
    }) = streams.recv().await
    else {
        panic!("record loss required for the non-numeric event time");
    };
    assert_eq!(kind, "listenKeyExpired");
    assert_eq!(field, "E");
    assert_eq!(generation, lost_generation);
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(CoinmStreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}
