// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The COIN-M user stream delivers `ALGO_UPDATE` and
//! `CONDITIONAL_ORDER_TRIGGER_REJECT` as typed payloads, as the official
//! ws-streams schema documents them. The `ALGO_UPDATE` frame is the one recorded
//! on Demo on 2026-12-12. See issue #215:
//! <https://github.com/SharurTrading/binance-rs/issues/215>
//! <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams>

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{
    Decimal, Error, SensitiveString, WeightPools, coinm,
    coinm::enums::{AlgoStatus, AlgoType, OrderSide, OrderType, PositionSide, TimeInForce},
    coinm::event_payloads::UserPayload,
    coinm::streams::StreamPayload,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

fn recorded_algo_update() -> Value {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/demo-gte-gtc-2026-12-12.json")).unwrap();
    fixture["coinm"]["algoUpdate"].clone()
}

// The venue's field examples, with a synthetic reason text.
fn documented_trigger_reject() -> Value {
    json!({
        "e": "CONDITIONAL_ORDER_TRIGGER_REJECT",
        "E": 1_685_517_224_945_i64,
        "T": 1_685_517_224_955_i64,
        "or": {
            "s": "BTCUSD_PERP",
            "i": 155_618_472_834_i64,
            "r": "synthetic reject reason"
        }
    })
}

/// Sends the frames over a loopback user stream and returns one event per frame.
async fn delivered(frames: Vec<Value>) -> Vec<coinm::StreamEvent> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let count = frames.len();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        for frame in frames {
            ws.send(Message::text(frame.to_string())).await.unwrap();
        }
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let config = coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .streams_url(&url)
        .unwrap();
    let (mut streams, driver) =
        coinm::Streams::user_data(config, &SensitiveString::new("synthetic-listen-key"))
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(coinm::StreamEvent::Established(_))
    ));
    let mut events = Vec::new();
    for _ in 0..count {
        events.push(streams.recv().await.unwrap());
    }
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(coinm::StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
    events
}

fn user_payload(event: coinm::StreamEvent) -> UserPayload {
    let coinm::StreamEvent::Data {
        payload: StreamPayload::User(payload),
        ..
    } = event
    else {
        panic!("user payload required, got {event:?}");
    };
    payload
}

#[tokio::test]
async fn recorded_algo_update_arrives_typed_with_every_field_named() {
    let mut events = delivered(vec![recorded_algo_update()]).await;
    let UserPayload::AlgoUpdate(update) = user_payload(events.remove(0)) else {
        panic!("typed algo update required");
    };
    assert_eq!(update.upper_t, 1_797_024_279_633);
    assert_eq!(update.upper_e, 1_797_024_279_633);
    let order = update.o;
    assert_eq!(order.caid, "probe209cmgte1");
    assert_eq!(order.aid, 1_000_000_324_576_928);
    assert_eq!(order.s, "BTCUSD_PERP");
    assert_eq!(order.upper_s, OrderSide::Sell);
    assert_eq!(order.ps, PositionSide::Both);
    assert_eq!(order.at, Some(AlgoType::Conditional));
    assert_eq!(order.o, OrderType::StopMarket);
    assert_eq!(order.upper_x, AlgoStatus::New);
    assert_eq!(order.f, Some(TimeInForce::GteGtc));
    assert_eq!(order.q, Decimal::ZERO);
    assert_eq!(order.tp, Some(Decimal::from(41_973)));
    assert_eq!(order.cp, Some(true));
    // The order has not triggered, so the venue states no fill and none is invented.
    assert_eq!((order.ap, order.aq, order.act), (None, None, None));
    assert_eq!(order.extra.as_value(), &json!({}));
}

#[tokio::test]
async fn documented_trigger_reject_arrives_typed_with_order_and_reason() {
    let mut events = delivered(vec![documented_trigger_reject()]).await;
    let UserPayload::ConditionalOrderTriggerReject(reject) = user_payload(events.remove(0)) else {
        panic!("typed trigger reject required");
    };
    assert_eq!(reject.upper_e, 1_685_517_224_945);
    assert_eq!(reject.upper_t, 1_685_517_224_955);
    assert_eq!(reject.or.s, "BTCUSD_PERP");
    assert_eq!(reject.or.i, 155_618_472_834);
    assert_eq!(reject.or.r, "synthetic reject reason");
}

#[tokio::test]
async fn unreadable_algo_update_is_a_named_record_loss_and_the_stream_continues() {
    let mut unreadable_quantity = recorded_algo_update();
    unreadable_quantity["o"]["q"] = json!("not-a-quantity");
    let mut missing_status = recorded_algo_update();
    missing_status["o"].as_object_mut().unwrap().remove("X");
    let mut missing_order = documented_trigger_reject();
    missing_order["or"].as_object_mut().unwrap().remove("i");
    let mut events = delivered(vec![
        unreadable_quantity,
        missing_status,
        missing_order,
        json!({"e":"futureCoinmEvent","E":2}),
        recorded_algo_update(),
    ])
    .await
    .into_iter();
    for (expected_kind, expected_field) in [
        ("ALGO_UPDATE", "o.q"),
        ("ALGO_UPDATE", "o.X"),
        ("CONDITIONAL_ORDER_TRIGGER_REJECT", "or.i"),
    ] {
        let event = events.next().unwrap();
        let coinm::StreamEvent::RecordLoss {
            error: Error::MalformedEvent { kind, field, .. },
            ..
        } = event
        else {
            panic!("named record loss required, got {event:?}");
        };
        assert_eq!(
            (kind.as_str(), field.as_str()),
            (expected_kind, expected_field)
        );
    }
    assert!(matches!(
        user_payload(events.next().unwrap()),
        UserPayload::Unknown(_)
    ));
    assert!(matches!(
        user_payload(events.next().unwrap()),
        UserPayload::AlgoUpdate(_)
    ));
}
