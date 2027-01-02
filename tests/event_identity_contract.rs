// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Identities on the stream events of every product other than Futures, whose events have
//! their own file.
//!
//! An event that reports an order, a fill, a balance, a liability or a position can be the only
//! push that does, so a symbol, asset or client order ID its type refuses stays on the event
//! exactly as the venue sent it. So do a token's name and contract in Alpha's list of all tokens
//! and the reference-only asset codes of Stocks market events. Any other refused identity is a loss
//! that names the field.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{
    Error, WeightPools,
    advanced_trading::{alpha, portfolio_margin, stocks},
    margin, options, spot,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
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
    *frame
        .pointer_mut(pointer)
        .unwrap_or_else(|| panic!("{product} {operation} {pointer}")) = stated.clone();
    frame
}

/// The documented event naming an identity at the pointer. Some examples show none there.
fn readable(product: &str, operation: &str, pointer: &str) -> Value {
    let frame = documented(product, operation);
    match frame.pointer(pointer).and_then(Value::as_str) {
        Some(text) if !text.is_empty() && text != "null" => frame,
        _ => altered(product, operation, pointer, &json!("BTC")),
    }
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

/// One readable event, then the same event with each refused statement.
fn frames(product: &str, operation: &str, pointer: &str) -> Vec<Value> {
    let refused = refused_statements().map(|stated| altered(product, operation, pointer, &stated));
    std::iter::once(readable(product, operation, pointer))
        .chain(refused)
        .collect()
}

/// What one delivered event says: the identity it names, if it names one, and all it holds.
type Delivered = (Option<String>, Value);

/// Each event states its identity exactly as sent and differs in nothing else from the
/// readable one.
fn assert_only_the_identity_differs(case: &str, pointer: &str, events: Vec<Delivered>) {
    let mut events = events.into_iter();
    let (named, expected) = events.next().unwrap();
    let original = expected.pointer(pointer).unwrap();
    assert!(named.is_some(), "{case} {pointer}");
    assert_eq!(named.as_deref(), original.as_str(), "{case} {pointer}");
    for statement in refused_statements() {
        let (named, mut event) = events.next().unwrap();
        // The pages show `C` empty on a report that cancels no order.
        let cancels_nothing =
            pointer == "/C" && case.ends_with("executionReport") && statement == json!("");
        assert_eq!(named, None, "{case} {pointer} {statement}");
        if cancels_nothing {
            assert_eq!(event.pointer(pointer), None, "{case}");
            event["C"] = original.clone();
        } else {
            assert_eq!(event.pointer(pointer), Some(&statement), "{case} {pointer}");
            *event.pointer_mut(pointer).unwrap() = original.clone();
        }
        assert_eq!(event, expected, "{case} {pointer} {statement}");
    }
    assert!(events.next().is_none());
}

macro_rules! events_keep_a_refused_identity {
    ($(#[$meta:meta])* $test:ident, $payload:path, $decode:expr, $product:literal, [
        $($variant:ident, $operation:literal, $pointer:literal, $event:ident => $stated:expr;)+
    ]) => {
        $(#[$meta])*
        #[test]
        fn $test() {
            use $payload as Payload;
            $(
                let delivered = frames($product, $operation, $pointer).into_iter().map(|frame| {
                    let Payload::$variant($event) = $decode(frame).unwrap() else {
                        panic!("{} must arrive with any {}", $operation, $pointer);
                    };
                    (
                        $stated.and_then(|stated| stated.named()).map(|name| name.as_str().to_owned()),
                        serde_json::to_value(&$event).unwrap(),
                    )
                });
                let case = concat!($product, " ", $operation);
                assert_only_the_identity_differs(case, $pointer, delivered.collect());
            )+
        }
    };
}

events_keep_a_refused_identity!(
    /// <https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/user-data-streams>
    portfolio_margin_events_arrive_with_an_identity_the_type_refuses,
    portfolio_margin::event_payloads::Payload,
    |frame| portfolio_margin::event_payloads::decode(None, frame),
    "portfolio_margin",
    [
        OrderTradeUpdate, "orderTradeUpdate", "/o/s", event => Some(&event.o.s);
        OrderTradeUpdate, "orderTradeUpdate", "/o/c", event => Some(&event.o.c);
        OrderTradeUpdate, "orderTradeUpdate", "/o/N", event => event.o.upper_n.as_ref();
        ConditionalOrderTradeUpdate, "conditionalOrderTradeUpdate", "/so/s", event => Some(&event.so.s);
        ConditionalOrderTradeUpdate, "conditionalOrderTradeUpdate", "/so/c", event => Some(&event.so.c);
        AlgoOrderUpdate, "algoOrderUpdate", "/ao/s", event => Some(&event.ao.s);
        AlgoOrderUpdate, "algoOrderUpdate", "/ao/caid", event => event.ao.caid.as_ref();
        ExecutionReport, "executionReport", "/s", event => Some(&event.s);
        ExecutionReport, "executionReport", "/c", event => event.c.as_ref();
        ExecutionReport, "executionReport", "/C", event => event.upper_c.as_ref();
        ExecutionReport, "executionReport", "/N", event => event.upper_n.as_ref();
        ExecutionReport, "executionReport", "/Cs", event => event.cs.as_ref();
        AccountUpdate, "accountUpdate", "/a/B/0/a", event => event.a.upper_b.as_ref().map(|rows| &rows[0].a);
        AccountUpdate, "accountUpdate", "/a/P/0/s", event => event.a.upper_p.as_ref().map(|rows| &rows[0].s);
        AccountUpdate, "accountUpdate", "/a/S", event => event.a.upper_s.as_ref();
        BalanceUpdate, "balanceUpdate", "/a", event => Some(&event.a);
        OutboundAccountPosition, "outboundAccountPosition", "/B/0/a", event => Some(&event.upper_b[0].a);
        LiabilityChange, "liabilityChange", "/a", event => Some(&event.a);
    ]
);

events_keep_a_refused_identity!(
    /// <https://developers.binance.com/en/docs/products/derivatives-trading-options/user-data-streams>
    options_events_arrive_with_an_identity_the_type_refuses,
    options::event_payloads::UserPayload,
    options::event_payloads::user_payload,
    "options",
    [
        OrderTradeUpdate, "orderTradeUpdate", "/o/s", event => Some(&event.o.s);
        OrderTradeUpdate, "orderTradeUpdate", "/o/c", event => Some(&event.o.c);
        OrderTradeUpdate, "orderTradeUpdate", "/o/N", event => event.o.upper_n.as_ref();
        BalancePositionUpdate, "balancePositionUpdate", "/B/0/a", event => Some(&event.upper_b[0].a);
        BalancePositionUpdate, "balancePositionUpdate", "/P/0/s", event => Some(&event.upper_p[0].s);
    ]
);

events_keep_a_refused_identity!(
    /// <https://developers.binance.com/en/docs/products/margin-trading/trade-data-stream>
    /// and <https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream>
    margin_events_arrive_with_an_identity_the_type_refuses,
    margin::event_payloads::UserPayload,
    margin::event_payloads::user_payload,
    "margin",
    [
        ExecutionReport, "executionReport", "/s", event => Some(&event.s);
        ExecutionReport, "executionReport", "/c", event => event.c.as_ref();
        ExecutionReport, "executionReport", "/C", event => event.upper_c.as_ref();
        ExecutionReport, "executionReport", "/N", event => event.upper_n.as_ref();
        ExecutionReport, "executionReport", "/Cs", event => event.cs.as_ref();
        ListStatus, "listStatus", "/s", event => Some(&event.s);
        ListStatus, "listStatus", "/C", event => Some(&event.upper_c);
        ListStatus, "listStatus", "/O/0/s", event => Some(&event.upper_o[0].s);
        ListStatus, "listStatus", "/O/0/c", event => Some(&event.upper_o[0].c);
        BalanceUpdate, "balanceUpdate", "/a", event => Some(&event.a);
        OutboundAccountPosition, "outboundAccountPosition", "/B/0/a", event => Some(&event.upper_b[0].a);
        UserLiabilityChange, "userLiabilityChange", "/a", event => Some(&event.a);
        LiabilityChange, "liabilityChange", "/L/0/a", event => Some(&event.upper_l[0].a);
    ]
);

events_keep_a_refused_identity!(
    /// <https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/ws-streams/user-streams#order-report-stream>.
    /// The market streams mark their asset code as reference only, so a refused one costs no
    /// price or halt:
    /// <https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/ws-streams/market-streams>
    stocks_events_arrive_with_an_asset_the_type_refuses,
    stocks::event_payloads::Payload,
    |frame| stocks::event_payloads::decode(None, frame),
    "stocks",
    [
        OrderReportStream, "orderReportStream", "/b", event => Some(&event.b);
        OrderReportStream, "orderReportStream", "/q", event => Some(&event.q);
        OrderReportStream, "orderReportStream", "/ai", event => event.ai.as_ref();
        PriceStream, "priceStream", "/rates/0/ac", event => event.rates[0].ac.as_ref();
        TradabilityStream, "tradabilityStream", "/assetCode", event => event.asset_code.as_ref();
        TradingStatusStream, "tradingStatusStream", "/assetCode", event => event.asset_code.as_ref();
    ]
);

events_keep_a_refused_identity!(
    /// One push lists every token, and neither a token's name nor its contract address is
    /// Binance's choice:
    /// <https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/ws-streams>
    an_alpha_token_list_arrives_with_a_token_identity_the_type_refuses,
    alpha::event_payloads::Payload,
    |frame| alpha::event_payloads::decode(Some("allTokens24hTickerStream"), frame),
    "alpha",
    [
        AllTokens24hTickerStream, "allTokens24hTickerStream", "/d/0/s", event => Some(&event.d[0].s);
        AllTokens24hTickerStream, "allTokens24hTickerStream", "/d/0/ca", event => Some(&event.d[0].ca);
    ]
);

/// Sends Spot user events over one loopback session and returns one payload per event.
async fn spot_events(events: Vec<Value>) -> Vec<spot::event_payloads::UserPayload> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let count = events.len();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        for event in events {
            let frame = json!({"subscriptionId": 7, "event": event});
            ws.send(Message::text(frame.to_string())).await.unwrap();
        }
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&url)
        .unwrap();
    let (client, mut events, driver) = spot::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    let established = events.recv().await;
    assert!(matches!(established, Some(spot::ApiEvent::Established(_))));
    let mut payloads = Vec::new();
    for _ in 0..count {
        match events.recv().await {
            Some(spot::ApiEvent::UserData { payload, .. }) => payloads.push(payload),
            other => panic!("user event required, got {other:?}"),
        }
    }
    client.close().await.unwrap();
    while !matches!(events.recv().await, Some(spot::ApiEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
    payloads
}

macro_rules! spot_events_keep_a_refused_identity {
    ($($variant:ident, $operation:literal, $pointer:literal, $event:ident => $stated:expr;)+) => {
        /// <https://developers.binance.com/en/docs/products/spot/user-data-stream>
        #[tokio::test]
        async fn spot_events_arrive_with_an_identity_the_type_refuses() {
            let sent = [$(frames("spot", $operation, $pointer)),+].concat();
            let mut payloads = spot_events(sent).await.into_iter();
            $(
                let delivered = payloads.by_ref().take(refused_statements().len() + 1).map(|payload| {
                    let spot::event_payloads::UserPayload::$variant($event) = payload else {
                        panic!("{} must arrive with any {}", $operation, $pointer);
                    };
                    (
                        $stated.and_then(|stated| stated.named()).map(|name| name.as_str().to_owned()),
                        serde_json::to_value(&$event).unwrap(),
                    )
                });
                let case = concat!("spot ", $operation);
                assert_only_the_identity_differs(case, $pointer, delivered.collect());
            )+
        }
    };
}
spot_events_keep_a_refused_identity!(
    ExecutionReport, "executionReport", "/s", event => Some(&event.s);
    ExecutionReport, "executionReport", "/c", event => event.c.as_ref();
    ExecutionReport, "executionReport", "/C", event => event.upper_c.as_ref();
    ExecutionReport, "executionReport", "/N", event => event.upper_n.as_ref();
    ExecutionReport, "executionReport", "/Cs", event => event.cs.as_ref();
    ListStatus, "listStatus", "/s", event => event.s.as_ref();
    ListStatus, "listStatus", "/C", event => event.upper_c.as_ref();
    ListStatus, "listStatus", "/O/0/s", event => event.upper_o.as_ref().unwrap()[0].s.as_ref();
    ListStatus, "listStatus", "/O/0/c", event => event.upper_o.as_ref().unwrap()[0].c.as_ref();
    BalanceUpdate, "balanceUpdate", "/a", event => Some(&event.a);
    ExternalLockUpdate, "externalLockUpdate", "/a", event => Some(&event.a);
    OutboundAccountPosition, "outboundAccountPosition", "/B/0/a", event => Some(&event.upper_b[0].a);
);

/// Spot states `null` for the client order ID of an OCO side that the venue ends itself.
/// Margin and Portfolio Margin document the same report. A report can be the only push of a
/// fill, so one that leaves `c` or `C` out also arrives and names no such order.
#[tokio::test]
async fn an_execution_report_that_names_no_client_order_id_arrives_on_every_product() {
    fn reports(product: &str) -> Vec<Value> {
        let null = altered(product, "executionReport", "/c", &Value::Null);
        let mut absent = documented(product, "executionReport");
        for key in ["c", "C"] {
            assert!(absent.as_object_mut().unwrap().remove(key).is_some());
        }
        vec![null, absent]
    }
    for payload in spot_events(reports("spot")).await {
        let spot::event_payloads::UserPayload::ExecutionReport(report) = payload else {
            panic!("report required")
        };
        assert_eq!((report.c, report.upper_c), (None, None));
    }
    for report in reports("margin") {
        let margin::event_payloads::UserPayload::ExecutionReport(report) =
            margin::event_payloads::user_payload(report).unwrap()
        else {
            panic!("report required")
        };
        assert_eq!((report.c, report.upper_c), (None, None));
    }
    for report in reports("portfolio_margin") {
        let portfolio_margin::event_payloads::Payload::ExecutionReport(report) =
            portfolio_margin::event_payloads::decode(None, report).unwrap()
        else {
            panic!("report required")
        };
        assert_eq!((report.c, report.upper_c), (None, None));
    }
}

fn lost_field<T: std::fmt::Debug>(decoded: Result<T, Error>) -> String {
    match decoded {
        Err(Error::MalformedEvent { field, .. }) => field,
        other => panic!("a loss that names the field is required, got {other:?}"),
    }
}

/// An order without the field at all lacks required evidence, and a price or a setting is
/// worth nothing without the contract it is about.
#[test]
fn any_other_event_names_the_identity_the_type_refuses() {
    let mut unnamed = documented("options", "orderTradeUpdate");
    unnamed["o"].as_object_mut().unwrap().remove("c");
    let lost = options::event_payloads::user_payload(unnamed);
    assert_eq!(lost_field(lost), "o.c");

    let setting = altered(
        "portfolio_margin",
        "accountConfigUpdate",
        "/ac/s",
        &json!(""),
    );
    let lost = portfolio_margin::event_payloads::decode(None, setting);
    assert_eq!(lost_field(lost), "ac.s");

    for (operation, pointer, field) in [
        ("priceStream", "/rates/0/s", "rates[0].s"),
        ("quoteStream", "/s", "s"),
        ("klineStream", "/s", "s"),
        ("klineStream", "/k/s", "k.s"),
        ("tradabilityStream", "/symbol", "symbol"),
        ("tradingStatusStream", "/symbol", "symbol"),
    ] {
        let price = altered("stocks", operation, pointer, &json!(""));
        let lost = stocks::event_payloads::decode(Some(operation), price);
        assert_eq!(lost_field(lost), field, "{operation}");
    }
    for (operation, pointer, field) in [
        ("aggregateTradeStream", "/s", "s"),
        ("tradeStream", "/s", "s"),
        ("klineStream", "/s", "s"),
        ("klineStream", "/k/s", "k.s"),
        ("contractKlineStream", "/ca", "ca"),
        ("bookTickerStream", "/s", "s"),
        ("allBookTickerStream", "/s", "s"),
        ("miniTickerStream", "/s", "s"),
        ("allMiniTickerStream", "/s", "s"),
        ("tickerStream", "/s", "s"),
        ("allTickerStream", "/s", "s"),
        ("partialDepthStream", "/s", "s"),
        ("fullDepthStream", "/s", "s"),
    ] {
        let price = altered("alpha", operation, pointer, &json!(""));
        let lost = alpha::event_payloads::decode(Some(operation), price);
        assert_eq!(lost_field(lost), field, "{operation}");
    }
}
