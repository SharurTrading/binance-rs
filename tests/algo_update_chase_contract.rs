// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The USDⓈ-M and COIN-M `ALGO_UPDATE` CHASE fields (`spt`, `spv`, `splv`)
//! decode to typed fields with the meanings each official ws-streams schema
//! documents, and stay out of unknown fields. The price value and its limit are
//! exact decimals in the terms that `spt` names. The schema's own examples of every
//! USDⓈ-M field also arrive typed over the user stream. See issues #179 and #215:
//! <https://github.com/SharurTrading/binance-rs/issues/179>
//! <https://github.com/SharurTrading/binance-rs/issues/215>

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{Decimal, SensitiveString, WeightPools, coinm, usdm};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

// Every field of the official schema's `algoUpdate`, carrying the schema's own examples.
fn documented_algo_update() -> Value {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| {
            case["product"] == "usdm"
                && case["operation"] == "algoUpdate"
                && case["provenance"] == "current-schema-field-examples"
        })
        .unwrap()["response"]
        .clone()
}

fn algo_update() -> Value {
    json!({
        "e": "ALGO_UPDATE",
        "E": 1_736_996_475_556_i64,
        "T": 1_736_996_475_556_i64,
        "o": {
            "caid": "synthetic-client-algo-id",
            "aid": 42,
            "s": "BTCUSDT",
            "S": "BUY",
            "ps": "BOTH",
            "X": "NEW",
            "q": "0.001",
            "o": "LIMIT"
        }
    })
}

#[test]
fn chase_fields_decode_exactly_and_leave_unknown_fields() {
    let mut value = algo_update();
    value["o"]["spt"] = json!("ChaseRatio");
    value["o"]["spv"] = json!("0.01");
    value["o"]["splv"] = json!("65000.00");
    let decoded: usdm::stream_models::AlgoUpdateEvent = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.o.spt.as_deref(), Some("ChaseRatio"));
    assert_eq!(decoded.o.spv, Some(Decimal::new(1, 2)));
    assert_eq!(decoded.o.splv, Some(Decimal::new(6_500_000, 2)));
    assert!(decoded.o.extra.is_empty(), "{:?}", decoded.o.extra);
}

#[test]
fn coinm_chase_fields_decode_exactly_and_leave_unknown_fields() {
    let mut value = algo_update();
    value["o"]["s"] = json!("BTCUSD_PERP");
    value["o"]["spt"] = json!("ChaseRatio");
    value["o"]["spv"] = json!("0.01");
    value["o"]["splv"] = json!("65000.00");
    let decoded: coinm::stream_models::AlgoUpdateEvent = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.o.spt.as_deref(), Some("ChaseRatio"));
    assert_eq!(decoded.o.spv, Some(Decimal::new(1, 2)));
    assert_eq!(decoded.o.splv, Some(Decimal::new(6_500_000, 2)));
    assert_eq!(decoded.o.extra.as_value(), &json!({}));
}

#[test]
fn a_malformed_chase_price_is_refused() {
    for field in ["spv", "splv"] {
        let mut value = algo_update();
        value["o"][field] = json!("0.01x");
        assert!(
            serde_json::from_value::<usdm::stream_models::AlgoUpdateEvent>(value.clone()).is_err()
        );
        value["o"]["s"] = json!("BTCUSD_PERP");
        assert!(serde_json::from_value::<coinm::stream_models::AlgoUpdateEvent>(value).is_err());
    }
}

#[test]
fn chase_fields_stay_absent_on_conditional_algo_updates() {
    let decoded: usdm::stream_models::AlgoUpdateEvent =
        serde_json::from_value(algo_update()).unwrap();
    assert_eq!(decoded.o.spt, None);
    assert_eq!(decoded.o.spv, None);
    assert_eq!(decoded.o.splv, None);
}

#[tokio::test]
async fn documented_algo_update_arrives_on_the_user_stream_with_no_field_left_unknown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        ws.send(Message::text(documented_algo_update().to_string()))
            .await
            .unwrap();
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let config = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .streams_url(&url)
        .unwrap();
    let (mut streams, driver) =
        usdm::Streams::user_data(config, &SensitiveString::new("synthetic-listen-key"))
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(usdm::StreamEvent::Established(_))
    ));
    let event = streams.recv().await;
    let Some(usdm::StreamEvent::Data {
        payload:
            usdm::streams::StreamPayload::User(usdm::event_payloads::UserPayload::AlgoUpdate(update)),
        ..
    }) = event
    else {
        panic!("typed algo update required, got {event:?}");
    };
    assert_eq!(update.o.spt.as_deref(), Some("ChaseRatio"));
    assert_eq!(update.o.spv, Some(Decimal::new(1, 2)));
    assert_eq!(update.o.splv, Some(Decimal::new(1, 2)));
    assert!(update.o.extra.is_empty(), "{:?}", update.o.extra);
    assert!(update.extra.is_empty(), "{:?}", update.extra);
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(usdm::StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}
