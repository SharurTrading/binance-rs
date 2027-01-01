// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The COIN-M user stream delivers `ALGO_UPDATE` and
//! `CONDITIONAL_ORDER_TRIGGER_REJECT` as typed payloads, as the official
//! ws-streams schema documents them. `ALGO_UPDATE` is read from the placement
//! recorded on Demo on 2026-12-12 and from the schema's examples of every field.
//! See issue #215:
//! <https://github.com/SharurTrading/binance-rs/issues/215>
//! <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams>

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{
    Decimal, Error, SensitiveString, WeightPools, coinm,
    coinm::enums::{
        AlgoStatus, AlgoType, OrderSide, OrderType, PositionSide, PriceMatch,
        SelfTradePreventionMode, TimeInForce, WorkingType,
    },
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

// Every field of the official schema's `algoUpdate`, carrying the schema's own examples.
fn documented_algo_update() -> Value {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["product"] == "coinm" && case["operation"] == "algoUpdate")
        .unwrap()["response"]
        .clone()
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
async fn recorded_algo_update_arrives_typed_with_no_field_left_unknown() {
    let mut events = delivered(vec![recorded_algo_update()]).await;
    let UserPayload::AlgoUpdate(update) = user_payload(events.remove(0)) else {
        panic!("typed algo update required");
    };
    assert_eq!(update.upper_t, 1_797_024_279_633);
    assert_eq!(update.upper_e, 1_797_024_279_633);
    let order = update.o;
    assert_eq!(order.caid.as_str(), "probe209cmgte1");
    assert_eq!(order.aid, 1_000_000_324_576_928);
    assert_eq!(order.s.as_str(), "BTCUSD_PERP");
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
async fn documented_algo_update_arrives_typed_with_fill_and_failure_reason() {
    let mut events = delivered(vec![documented_algo_update()]).await;
    let UserPayload::AlgoUpdate(update) = user_payload(events.remove(0)) else {
        panic!("typed algo update required");
    };
    assert_eq!(update.upper_t, 1_750_515_742_297);
    assert_eq!(update.upper_e, 1_750_515_742_303);
    assert_eq!(update.extra.as_value(), &json!({}));
    let order = update.o;
    assert_eq!(order.caid.as_str(), "Q5xaq5EGKgXXa0fD7fs0Ip");
    assert_eq!(order.aid, 2_148_719);
    assert_eq!(order.at, Some(AlgoType::Conditional));
    assert_eq!(order.o, OrderType::TakeProfit);
    assert_eq!(order.s.as_str(), "BTCUSD_PERP");
    assert_eq!(order.upper_s, OrderSide::Sell);
    assert_eq!(order.ps, PositionSide::Both);
    assert_eq!(order.f, Some(TimeInForce::Gtc));
    assert_eq!(order.q, Decimal::new(1, 2));
    assert_eq!(order.upper_x, AlgoStatus::Canceled);
    assert_eq!(order.ai.as_deref(), Some(""));
    assert_eq!(order.ap, Some(Decimal::ZERO));
    assert_eq!(order.aq, Some(Decimal::ZERO));
    // The schema's example is "0", which is not an order type the venue defines.
    assert_eq!(order.act, Some(OrderType::Unknown("0".into())));
    assert_eq!(order.tp, Some(Decimal::from(750)));
    assert_eq!(order.p, Some(Decimal::from(750)));
    assert_eq!(order.upper_v, Some(SelfTradePreventionMode::ExpireMaker));
    assert_eq!(order.wt, Some(WorkingType::ContractPrice));
    assert_eq!(order.pm, Some(PriceMatch::None));
    assert_eq!(order.cp, Some(false));
    assert_eq!(order.p_p, Some(false));
    assert_eq!(order.upper_r, Some(false));
    assert_eq!((order.tt, order.gtd), (Some(0), Some(0)));
    assert_eq!(order.rm.as_deref(), Some("Reduce Only reject"));
    assert_eq!(order.ia, Some(false));
    assert_eq!(order.spt.as_deref(), Some("ChaseRatio"));
    assert_eq!(order.spv.as_deref(), Some("0.01"));
    assert_eq!(order.splv.as_deref(), Some("0.01"));
    assert_eq!(order.extra.as_value(), &json!({}));
}

#[tokio::test]
async fn triggered_algo_update_keeps_fill_price_and_quantity_apart_and_exact() {
    let mut frame = documented_algo_update();
    frame["o"]["X"] = json!("FINISHED");
    frame["o"]["ai"] = json!("155618472834");
    frame["o"]["ap"] = json!("41973.10000001");
    frame["o"]["aq"] = json!("3");
    frame["o"]["act"] = json!("MARKET");
    let mut events = delivered(vec![frame]).await;
    let UserPayload::AlgoUpdate(update) = user_payload(events.remove(0)) else {
        panic!("typed algo update required");
    };
    assert_eq!(update.o.upper_x, AlgoStatus::Finished);
    assert_eq!(update.o.ai.as_deref(), Some("155618472834"));
    assert_eq!(update.o.ap, Some(Decimal::new(4_197_310_000_001, 8)));
    assert_eq!(update.o.aq, Some(Decimal::from(3)));
    assert_eq!(update.o.act, Some(OrderType::Market));
}

#[tokio::test]
async fn documented_trigger_reject_arrives_typed_with_order_and_reason() {
    let mut events = delivered(vec![documented_trigger_reject()]).await;
    let UserPayload::ConditionalOrderTriggerReject(reject) = user_payload(events.remove(0)) else {
        panic!("typed trigger reject required");
    };
    assert_eq!(reject.upper_e, 1_685_517_224_945);
    assert_eq!(reject.upper_t, 1_685_517_224_955);
    assert_eq!(reject.or.s.as_str(), "BTCUSD_PERP");
    assert_eq!(reject.or.i, 155_618_472_834);
    assert_eq!(reject.or.r, "synthetic reject reason");
}

#[tokio::test]
async fn unreadable_algo_update_is_a_named_record_loss_and_the_stream_continues() {
    let mut unreadable_quantity = recorded_algo_update();
    unreadable_quantity["o"]["q"] = json!("not-a-quantity");
    let mut unreadable_fill_price = documented_algo_update();
    unreadable_fill_price["o"]["ap"] = json!("not-a-price");
    let mut missing_status = recorded_algo_update();
    missing_status["o"].as_object_mut().unwrap().remove("X");
    let mut missing_order = documented_trigger_reject();
    missing_order["or"].as_object_mut().unwrap().remove("i");
    let mut events = delivered(vec![
        unreadable_quantity,
        unreadable_fill_price,
        missing_status,
        missing_order,
        json!({"e":"futureCoinmEvent","E":2}),
        recorded_algo_update(),
    ])
    .await
    .into_iter();
    for (expected_kind, expected_field) in [
        ("ALGO_UPDATE", "o.q"),
        ("ALGO_UPDATE", "o.ap"),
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

/// The symbol and the client ID are validated as on `ORDER_TRADE_UPDATE` and on the REST
/// algo replies, so an ID outside the documented grammar is a loss that names its field.
#[tokio::test]
async fn an_unusable_algo_event_identity_is_a_named_record_loss() {
    let altered = |mut frame: Value, pointer: &str, value: &str| {
        *frame.pointer_mut(pointer).unwrap() = json!(value);
        frame
    };
    let (algo, reject) = (recorded_algo_update(), documented_trigger_reject());
    let symbol = "a nonempty symbol without control characters";
    let client = "a client order ID in the documented Futures grammar";
    let losses = [
        (
            altered(algo.clone(), "/o/s", ""),
            "ALGO_UPDATE",
            "o.s",
            symbol,
        ),
        (
            altered(algo.clone(), "/o/caid", ""),
            "ALGO_UPDATE",
            "o.caid",
            client,
        ),
        (
            altered(algo.clone(), "/o/caid", "web 1"),
            "ALGO_UPDATE",
            "o.caid",
            client,
        ),
        (
            altered(algo.clone(), "/o/caid", &"a".repeat(37)),
            "ALGO_UPDATE",
            "o.caid",
            client,
        ),
        (
            altered(reject, "/or/s", ""),
            "CONDITIONAL_ORDER_TRIGGER_REJECT",
            "or.s",
            symbol,
        ),
    ];
    let mut frames: Vec<Value> = losses.iter().map(|(frame, ..)| frame.clone()).collect();
    frames.push(algo);
    let mut events = delivered(frames).await.into_iter();
    for (_, expected_kind, expected_field, expected_type) in losses {
        let event = events.next().unwrap();
        let coinm::StreamEvent::RecordLoss {
            error:
                Error::MalformedEvent {
                    kind,
                    field,
                    expected,
                    ..
                },
            ..
        } = event
        else {
            panic!("named record loss required, got {event:?}");
        };
        assert_eq!(
            (kind.as_str(), field.as_str(), expected.as_str()),
            (expected_kind, expected_field, expected_type)
        );
    }
    assert!(matches!(
        user_payload(events.next().unwrap()),
        UserPayload::AlgoUpdate(_)
    ));
}
