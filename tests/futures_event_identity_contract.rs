// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Identities on Futures stream events.
//!
//! Both markets carry the same validated types. An event that reports an order, a fill, a
//! balance or a position near liquidation can be the only push that does, so an identity the
//! type refuses stays on the event exactly as the venue sent it. The grammar of a client
//! order ID is a rule for requests:
//! <https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams>
//! shows order events whose IDs the venue assigned itself. Any other event is a loss that
//! names the field.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{Error, SensitiveString, StatedIdentity, WeightPools, coinm, usdm};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_websockets::{Message, ServerBuilder};

/// The official schema's own example of one event.
fn documented(product: &str, operation: &str) -> Value {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["product"] == product && case["operation"] == operation)
        .unwrap()["response"]
        .clone()
}

fn altered(product: &str, operation: &str, pointer: &str, stated: &Value) -> Value {
    let mut frame = documented(product, operation);
    *frame.pointer_mut(pointer).unwrap() = stated.clone();
    frame
}

async fn serve(frames: Vec<String>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        for frame in frames {
            ws.send(Message::text(frame)).await.unwrap();
        }
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    (url, server)
}

/// Sends the frames over one loopback user stream and returns one event per frame.
macro_rules! delivered {
    ($market:ident, $frames:expr) => {{
        let frames: Vec<String> = $frames.iter().map(Value::to_string).collect();
        let count = frames.len();
        let (url, server) = serve(frames).await;
        let config = $market::Config::with_pools($market::Environment::Demo, &WeightPools::new())
            .unwrap()
            .streams_url(&url)
            .unwrap();
        let key = SensitiveString::new("synthetic-listen-key");
        let (mut streams, driver) = $market::Streams::user_data(config, &key).await.unwrap();
        let driver = tokio::spawn(driver.run());
        assert!(matches!(
            streams.recv().await,
            Some($market::StreamEvent::Established(_))
        ));
        let mut events = Vec::new();
        for _ in 0..count {
            events.push(streams.recv().await.unwrap());
        }
        streams.close().await.unwrap();
        while !matches!(streams.recv().await, Some($market::StreamEvent::Retired(_))) {}
        driver.await.unwrap().unwrap();
        server.await.unwrap();
        events
    }};
}

/// Statements that no validated identity accepts.
fn refused_statements() -> [Value; 4] {
    [
        json!(""),
        json!("line\nbreak"),
        json!(7),
        json!({"id": "x"}),
    ]
}

/// Sends each event once per refused statement. The event must arrive, state that identity
/// exactly as sent, and differ in nothing else from the event with its documented identity.
macro_rules! events_keep_a_refused_identity {
    ($test:ident, $market:ident, $product:literal, [
        $($variant:ident, $operation:literal, $pointer:literal, $update:ident => $stated:expr;)+
    ]) => {
        #[tokio::test]
        async fn $test() {
            use $market::{StreamEvent, event_payloads::UserPayload, streams::StreamPayload};
            $(
                let mut frames = vec![documented($product, $operation)];
                frames.extend(
                    refused_statements().map(|stated| altered($product, $operation, $pointer, &stated)),
                );
                let mut events = delivered!($market, frames).into_iter().map(|event| {
                    let StreamEvent::Data {
                        payload: StreamPayload::User(UserPayload::$variant($update)),
                        ..
                    } = event
                    else {
                        panic!("{} must arrive with any {}, got {event:?}", $operation, $pointer);
                    };
                    (
                        $stated.named().map(|identity| identity.as_str().to_owned()),
                        serde_json::to_value(&$update).unwrap(),
                    )
                });
                let (named, expected) = events.next().unwrap();
                let original = expected.pointer($pointer).unwrap();
                assert_eq!(named.as_deref(), original.as_str());
                for statement in refused_statements() {
                    let (named, mut event) = events.next().unwrap();
                    assert_eq!(named, None, "{statement}");
                    assert_eq!(event.pointer($pointer), Some(&statement));
                    *event.pointer_mut($pointer).unwrap() = original.clone();
                    assert_eq!(event, expected, "{statement}");
                }
            )+
        }
    };
}
events_keep_a_refused_identity!(usdm_events_arrive_with_an_identity_the_type_refuses, usdm, "usdm", [
    OrderTradeUpdate, "orderTradeUpdate", "/o/s", update => update.o.s;
    OrderTradeUpdate, "orderTradeUpdate", "/o/c", update => update.o.c;
    OrderTradeUpdate, "orderTradeUpdate", "/o/N", update => update.o.upper_n.as_ref().unwrap();
    TradeLite, "tradeLite", "/s", update => update.s;
    TradeLite, "tradeLite", "/c", update => update.c;
    AlgoUpdate, "algoUpdate", "/o/s", update => update.o.s;
    AlgoUpdate, "algoUpdate", "/o/caid", update => update.o.caid;
    ConditionalOrderTriggerReject, "conditionalOrderTriggerReject", "/or/s", reject => reject.or.s;
    AccountUpdate, "accountUpdate", "/a/B/0/a", update => update.a.balances.as_ref().unwrap()[0].a;
    AccountUpdate, "accountUpdate", "/a/P/0/s", update => update.a.positions.as_ref().unwrap()[0].s;
    AccountUpdate, "accountUpdate", "/a/S", update => update.a.upper_s.as_ref().unwrap();
    MarginCall, "marginCall", "/p/0/s", call => call.p[0].s;
]);
events_keep_a_refused_identity!(coinm_events_arrive_with_an_identity_the_type_refuses, coinm, "coinm", [
    OrderTradeUpdate, "orderTradeUpdate", "/o/s", update => update.o.s;
    OrderTradeUpdate, "orderTradeUpdate", "/o/c", update => update.o.c;
    OrderTradeUpdate, "orderTradeUpdate", "/o/N", update => update.o.upper_n.as_ref().unwrap();
    OrderTradeUpdate, "orderTradeUpdate", "/o/ma", update => update.o.ma.as_ref().unwrap();
    AlgoUpdate, "algoUpdate", "/o/s", update => update.o.s;
    AlgoUpdate, "algoUpdate", "/o/caid", update => update.o.caid;
    ConditionalOrderTriggerReject, "conditionalOrderTriggerReject", "/or/s", reject => reject.or.s;
    AccountUpdate, "accountUpdate", "/a/B/0/a", update => update.a.balances.as_ref().unwrap()[0].a;
    AccountUpdate, "accountUpdate", "/a/P/0/s", update => update.a.positions.as_ref().unwrap()[0].s;
    AccountUpdate, "accountUpdate", "/a/S", update => update.a.upper_s.as_ref().unwrap();
    MarginCall, "marginCall", "/p/0/s", call => call.p.as_ref().unwrap()[0].s.as_ref().unwrap();
]);

/// A client order ID the venue made or another client chose: text that no request may carry.
macro_rules! client_ids_outside_the_request_grammar {
    ($test:ident, $market:ident, $product:literal) => {
        #[tokio::test]
        async fn $test() {
            use $market::{StreamEvent, event_payloads::UserPayload, streams::StreamPayload};
            let foreign = ["web 1".to_owned(), "a".repeat(37)];
            let frames: Vec<Value> = foreign
                .iter()
                .flat_map(|id| {
                    [
                        altered($product, "orderTradeUpdate", "/o/c", &json!(id)),
                        altered($product, "algoUpdate", "/o/caid", &json!(id)),
                    ]
                })
                .collect();
            let stated: Vec<_> = delivered!($market, frames)
                .into_iter()
                .map(|event| match event {
                    StreamEvent::Data {
                        payload: StreamPayload::User(UserPayload::OrderTradeUpdate(update)),
                        ..
                    } => update.o.c,
                    StreamEvent::Data {
                        payload: StreamPayload::User(UserPayload::AlgoUpdate(update)),
                        ..
                    } => update.o.caid,
                    other => panic!("order event required, got {other:?}"),
                })
                .collect();
            for (pair, id) in stated.chunks(2).zip(&foreign) {
                for stated in pair {
                    let StatedIdentity::Unreadable(kept) = stated else {
                        panic!("{id} is outside the grammar");
                    };
                    assert_eq!(kept.as_value(), &json!(id));
                }
            }
        }
    };
}
client_ids_outside_the_request_grammar!(
    usdm_order_events_keep_a_client_id_no_request_may_carry,
    usdm,
    "usdm"
);
client_ids_outside_the_request_grammar!(
    coinm_order_events_keep_a_client_id_no_request_may_carry,
    coinm,
    "coinm"
);

/// The stream goes on after each loss, and the loss names the event and the field.
macro_rules! other_events_name_the_field {
    ($test:ident, $market:ident, $product:literal) => {
        #[tokio::test]
        async fn $test() {
            use $market::StreamEvent;
            let cases = [
                (
                    "accountConfigUpdate",
                    "/ac/s",
                    "ACCOUNT_CONFIG_UPDATE",
                    "ac.s",
                ),
                ("gridUpdate", "/gu/s", "GRID_UPDATE", "gu.s"),
                ("strategyUpdate", "/su/s", "STRATEGY_UPDATE", "su.s"),
            ];
            let mut frames: Vec<Value> = cases
                .iter()
                .map(|(operation, pointer, ..)| altered($product, operation, pointer, &json!("")))
                .collect();
            let mut no_identity = documented($product, "orderTradeUpdate");
            no_identity["o"].as_object_mut().unwrap().remove("c");
            frames.push(no_identity);
            frames.push(documented($product, "marginCall"));
            let mut events = delivered!($market, frames);
            assert!(matches!(events.pop(), Some(StreamEvent::Data { .. })));
            let expected = cases
                .iter()
                .map(|(_, _, kind, field)| (*kind, *field))
                // An order event without the field at all lacks required evidence.
                .chain([("ORDER_TRADE_UPDATE", "o.c")]);
            for (event, expected) in events.into_iter().zip(expected) {
                let StreamEvent::RecordLoss {
                    error: Error::MalformedEvent { kind, field, .. },
                    ..
                } = event
                else {
                    panic!("named record loss required, got {event:?}");
                };
                assert_eq!((kind.as_str(), field.as_str()), expected);
            }
        }
    };
}
other_events_name_the_field!(
    usdm_other_events_name_an_identity_the_type_refuses,
    usdm,
    "usdm"
);
other_events_name_the_field!(
    coinm_other_events_name_an_identity_the_type_refuses,
    coinm,
    "coinm"
);
