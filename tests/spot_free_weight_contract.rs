// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Binance takes no request weight for a Spot order request that succeeds, and the full weight
//! for one that fails:
//! <https://developers.binance.com/en/docs/products/spot/CHANGELOG#2026-03-27>. An amendment is
//! free only when it makes its order expire:
//! <https://developers.binance.com/en/docs/products/spot/CHANGELOG#2026-04-02>.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::{BudgetLimits, Budgets, Credentials, Decimal, Error, RequestId, Symbol, spot};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};
use support::{FixedClock, HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::{Limits, Message, ServerBuilder};

/// Both lists of the change log entry, without the amendments, which have a rule of their own.
const FREE_REST: [&str; 12] = [
    "POST /api/v3/order",
    "POST /api/v3/sor/order",
    "DELETE /api/v3/order",
    "DELETE /api/v3/openOrders",
    "POST /api/v3/order/cancelReplace",
    "POST /api/v3/order/oco",
    "POST /api/v3/orderList/oco",
    "POST /api/v3/orderList/oto",
    "POST /api/v3/orderList/otoco",
    "POST /api/v3/orderList/opo",
    "POST /api/v3/orderList/opoco",
    "DELETE /api/v3/orderList",
];
const FREE_WEBSOCKET: [&str; 12] = [
    "order.place",
    "sor.order.place",
    "order.cancel",
    "openOrders.cancelAll",
    "order.cancelReplace",
    "orderList.place",
    "orderList.place.oco",
    "orderList.place.oto",
    "orderList.place.otoco",
    "orderList.place.opo",
    "orderList.place.opoco",
    "orderList.cancel",
];
const AMEND_REST: &str = "PUT /api/v3/order/amend/keepPriority";
const AMEND_WEBSOCKET: &str = "order.amend.keepPriority";
const AMEND_WEIGHT: u64 = 4;

fn config() -> spot::Config {
    let limits = BudgetLimits::spot().orders(1000, 1000);
    spot::Config::new(spot::Environment::Demo)
        .unwrap()
        .budgets(Budgets::new(limits).unwrap())
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}

fn id(value: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(value).unwrap()
}

// --- one valid request of every kind, alike on both transports ---

macro_rules! order {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(id("order"))
    };
}
macro_rules! cancel {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .orig_client_order_id(id("order"))
            .new_client_order_id(id("cancel"))
    };
}
macro_rules! cancel_replace {
    ($request:ty) => {
        order!($request)
            .cancel_replace_mode("ALLOW_FAILURE")
            .cancel_orig_client_order_id(id("old"))
            .cancel_new_client_order_id(id("cancel"))
    };
}
macro_rules! amend {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .orig_client_order_id(id("order"))
            .new_client_order_id(id("amend"))
            .new_qty(Decimal::ONE)
    };
}
macro_rules! legacy_oco {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .side("SELL")
            .quantity(Decimal::ONE)
            .price(Decimal::from(110))
            .stop_price(Decimal::from(90))
            .list_client_order_id(id("list"))
            .limit_client_order_id(id("limit"))
            .stop_client_order_id(id("stop"))
    };
}
macro_rules! oco {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .side("SELL")
            .quantity(Decimal::ONE)
            .above_type("LIMIT_MAKER")
            .above_price(Decimal::from(110))
            .below_type("STOP_LOSS")
            .below_stop_price(Decimal::from(90))
            .list_client_order_id(id("list"))
            .above_client_order_id(id("above"))
            .below_client_order_id(id("below"))
    };
}
macro_rules! working {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .working_type("LIMIT_MAKER")
            .working_side("BUY")
            .working_price(Decimal::from(100))
            .working_quantity(Decimal::ONE)
            .pending_side("SELL")
            .list_client_order_id(id("list"))
            .working_client_order_id(id("working"))
    };
}
macro_rules! one_pending {
    ($request:ty) => {
        working!($request)
            .pending_type("MARKET")
            .pending_client_order_id(id("pending"))
    };
}
macro_rules! pair_pending {
    ($request:ty) => {
        working!($request)
            .pending_above_type("LIMIT_MAKER")
            .pending_above_price(Decimal::from(110))
            .pending_below_type("STOP_LOSS")
            .pending_below_stop_price(Decimal::from(90))
            .pending_above_client_order_id(id("above"))
            .pending_below_client_order_id(id("below"))
    };
}
macro_rules! cancel_list {
    ($request:ty) => {
        <$request>::new()
            .symbol(symbol())
            .list_client_order_id(id("list"))
            .new_client_order_id(id("cancel"))
    };
}

async fn send_rest(client: &spot::RestClient, operation: &str) -> Result<(), Error> {
    use spot::rest_requests as rest;
    macro_rules! send {
        ($method:ident, $request:expr) => {
            client.$method(&$request, deadline()).await.map(drop)
        };
    }
    match operation {
        "POST /api/v3/order" => send!(new_order, order!(rest::NewOrder)),
        "POST /api/v3/sor/order" => send!(sor_order, order!(rest::SorOrder)),
        "DELETE /api/v3/order" => send!(delete_order, cancel!(rest::DeleteOrder)),
        "DELETE /api/v3/openOrders" => {
            send!(
                delete_open_orders,
                rest::DeleteOpenOrders::new().symbol(symbol())
            )
        }
        "POST /api/v3/order/cancelReplace" => {
            send!(
                order_cancel_replace,
                cancel_replace!(rest::OrderCancelReplace)
            )
        }
        "POST /api/v3/order/oco" => send!(order_oco, legacy_oco!(rest::OrderOco)),
        "POST /api/v3/orderList/oco" => send!(order_list_oco, oco!(rest::OrderListOco)),
        "POST /api/v3/orderList/oto" => {
            let request = one_pending!(rest::OrderListOto).pending_quantity(Decimal::ONE);
            send!(order_list_oto, request)
        }
        "POST /api/v3/orderList/otoco" => {
            let request = pair_pending!(rest::OrderListOtoco).pending_quantity(Decimal::ONE);
            send!(order_list_otoco, request)
        }
        "POST /api/v3/orderList/opo" => send!(order_list_opo, one_pending!(rest::OrderListOpo)),
        "POST /api/v3/orderList/opoco" => {
            send!(order_list_opoco, pair_pending!(rest::OrderListOpoco))
        }
        "DELETE /api/v3/orderList" => {
            send!(delete_order_list, cancel_list!(rest::DeleteOrderList))
        }
        AMEND_REST => {
            send!(
                order_amend_keep_priority,
                amend!(rest::OrderAmendKeepPriority)
            )
        }
        other => panic!("{other}"),
    }
}

async fn send_websocket(client: &spot::WsClient, method: &str, call: &str) -> Result<(), Error> {
    use spot::ws_requests as socket;
    macro_rules! send {
        ($method:ident, $request:expr) => {
            client
                .$method(&$request, RequestId::new(call).unwrap(), deadline())
                .await
                .map(drop)
        };
    }
    match method {
        "order.place" => send!(order_place, order!(socket::OrderPlace)),
        "sor.order.place" => send!(sor_order_place, order!(socket::SorOrderPlace)),
        "order.cancel" => send!(order_cancel, cancel!(socket::OrderCancel)),
        "openOrders.cancelAll" => {
            send!(
                open_orders_cancel_all,
                socket::OpenOrdersCancelAll::new().symbol(symbol())
            )
        }
        "order.cancelReplace" => {
            send!(
                order_cancel_replace,
                cancel_replace!(socket::OrderCancelReplace)
            )
        }
        "orderList.place" => send!(order_list_place, legacy_oco!(socket::OrderListPlace)),
        "orderList.place.oco" => send!(order_list_place_oco, oco!(socket::OrderListPlaceOco)),
        "orderList.place.oto" => {
            let request = one_pending!(socket::OrderListPlaceOto).pending_quantity(Decimal::ONE);
            send!(order_list_place_oto, request)
        }
        "orderList.place.otoco" => {
            let request = pair_pending!(socket::OrderListPlaceOtoco).pending_quantity(Decimal::ONE);
            send!(order_list_place_otoco, request)
        }
        "orderList.place.opo" => {
            send!(
                order_list_place_opo,
                one_pending!(socket::OrderListPlaceOpo)
            )
        }
        "orderList.place.opoco" => {
            send!(
                order_list_place_opoco,
                pair_pending!(socket::OrderListPlaceOpoco)
            )
        }
        "orderList.cancel" => send!(order_list_cancel, cancel_list!(socket::OrderListCancel)),
        AMEND_WEBSOCKET => {
            send!(
                order_amend_keep_priority,
                amend!(socket::OrderAmendKeepPriority)
            )
        }
        other => panic!("{other}"),
    }
}

// --- what the venue answers ---

/// The documented shape of a success, in as much as its reply model needs.
fn success(operation: &str) -> Value {
    let order = json!({"symbol": "BTCUSDT", "orderId": 9, "orderListId": -1,
        "clientOrderId": "order", "transactTime": 1_700_000_001_000_i64});
    if operation.contains("openOrders") {
        json!([])
    } else if operation.contains("cancelReplace") {
        json!({"cancelResult": "SUCCESS", "newOrderResult": "SUCCESS",
            "cancelResponse": order, "newOrderResponse": order})
    } else if operation.contains("orderList") || operation.ends_with("/oco") {
        json!({"orderListId": 1, "listClientOrderId": "list", "symbol": "BTCUSDT",
            "orders": [order]})
    } else {
        order
    }
}

fn refusal() -> Value {
    json!({"code": -2010, "msg": "denied"})
}

/// A failure that gives no error code, so only its status shows that the request failed.
fn uncoded_failure() -> Value {
    json!({"msg": "Unknown error"})
}

/// A cancel/replace of which only the cancel succeeded, as Binance answers it with a 409.
fn half_done() -> Value {
    json!({"code": -2021, "msg": "Order cancel-replace partially failed.", "data": {
        "cancelResult": "SUCCESS", "newOrderResult": "FAILURE",
        "cancelResponse": {"symbol": "BTCUSDT", "orderId": 9, "clientOrderId": "cancel"},
        "newOrderResponse": refusal()}})
}

/// An accepted amendment. `EXHAUSTED` is the documented sign that it made the order expire:
/// <https://developers.binance.com/en/docs/products/spot/enums#expiry-reasons>.
fn amended(status: &str, reason: Option<&str>) -> Value {
    let mut order = json!({"symbol": "BTCUSDT", "orderId": 9, "orderListId": -1,
        "origClientOrderId": "order", "clientOrderId": "amend", "qty": "1.00000000",
        "executedQty": "1.00000000", "status": status});
    if let Some(reason) = reason {
        order["expiryReason"] = json!(reason);
    }
    json!({"transactTime": 1_700_000_001_000_i64, "executionId": 75, "amendedOrder": order})
}

/// One answer: its status, its body, and the weight count that it states, if it does.
type Answer = (u16, Value, Option<u64>);

/// The weight a request leaves charged when it is the first of its minute.
async fn charged_over_rest(operation: &str, answer: Answer) -> u64 {
    let succeeds = succeeds(&answer);
    let (status, body, count) = answer;
    let headers = count.map_or(String::new(), |count| {
        format!("X-MBX-USED-WEIGHT-1M: {count}\r\n")
    });
    let mut fixture = HttpFixture::new(status, &headers, &body.to_string(), None, false).await;
    let config = config().rest_url(&fixture.url).unwrap();
    let client = spot::RestClient::new(config).unwrap();
    let result = send_rest(&client, operation).await;
    assert_eq!(result.is_ok(), succeeds, "{operation}: {result:?}");
    let wire = fixture.requests.recv().await.unwrap();
    let sent = wire.split(['?', ' ']).take(2).collect::<Vec<_>>().join(" ");
    assert_eq!(sent, operation);
    fixture.finish().await;
    client.pool_usage().unwrap().request_weight.used
}

/// The weight that each request adds over one WebSocket API connection. The count that an
/// answer states is given above the count before its request.
async fn charged_over_websocket(calls: Vec<(&'static str, Answer)>) -> Vec<u64> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let config = config().websocket_url(&url).unwrap();
    let pool = config.clone();
    let used = move || pool.pool_usage().unwrap().request_weight.used;
    let (answers, mut scripted) = tokio::sync::mpsc::unbounded_channel::<(&str, Value)>();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut peer) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        while let Some(frame) = peer.next().await {
            let frame = frame.unwrap();
            if frame.is_close() {
                peer.flush().await.unwrap();
                break;
            }
            let sent: Value = serde_json::from_slice(frame.as_payload()).unwrap();
            let (method, mut answer) = scripted.recv().await.unwrap();
            assert_eq!(sent["method"], method);
            answer["id"] = sent["id"].clone();
            peer.send(Message::text(answer.to_string())).await.unwrap();
        }
    });
    let (client, events, driver) = spot::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(async move {
        let _events = events;
        driver.run().await
    });
    let mut charged = Vec::new();
    for (index, (method, answer)) in calls.into_iter().enumerate() {
        let succeeds = succeeds(&answer);
        let (status, body, count) = answer;
        let before = used();
        let payload = if status == 200 { "result" } else { "error" };
        let mut answer = json!({"status": status, payload: body});
        if let Some(count) = count {
            answer["rateLimits"] = json!([{"rateLimitType": "REQUEST_WEIGHT",
                "interval": "MINUTE", "intervalNum": 1, "limit": 6000, "count": before + count}]);
        }
        answers.send((method, answer)).unwrap();
        let result = send_websocket(&client, method, &format!("call-{index}")).await;
        assert_eq!(result.is_ok(), succeeds, "{method}: {result:?}");
        charged.push(used() - before);
    }
    client.close().await.unwrap();
    driver.await.unwrap().unwrap();
    server.await.unwrap();
    charged
}

/// Whether an answer reports success. Its status and its error code can each say that it does not.
fn succeeds((status, body, _): &Answer) -> bool {
    *status == 200 && body["code"].as_i64().is_none_or(|code| code >= 0)
}

/// Success is free, unless Binance itself counts more. Every failure keeps its charge, also one
/// that only its status or only its error code shows.
fn answers(operation: &str) -> [(Answer, u64); 5] {
    [
        ((200, success(operation), None), 0),
        ((200, success(operation), Some(3)), 3),
        ((400, refusal(), None), 1),
        ((503, uncoded_failure(), None), 1),
        ((200, refusal(), None), 1),
    ]
}

#[tokio::test]
async fn every_free_rest_request_gives_its_weight_back_only_when_it_succeeds() {
    assert_eq!(FREE_REST.iter().collect::<BTreeSet<_>>().len(), 12);
    for operation in FREE_REST {
        for (answer, expected) in answers(operation) {
            let case = format!("{operation} {answer:?}");
            let charged = charged_over_rest(operation, answer).await;
            assert_eq!(charged, expected, "{case}");
        }
    }
}

#[tokio::test]
async fn every_free_websocket_request_gives_its_weight_back_only_when_it_succeeds() {
    assert_eq!(FREE_WEBSOCKET.iter().collect::<BTreeSet<_>>().len(), 12);
    let (calls, expected): (Vec<_>, Vec<_>) = FREE_WEBSOCKET
        .into_iter()
        .flat_map(|method| answers(method).map(|(answer, charge)| ((method, answer), charge)))
        .unzip();
    let charged = charged_over_websocket(calls.clone()).await;
    for ((call, charged), expected) in calls.iter().zip(charged).zip(expected) {
        assert_eq!(charged, expected, "{call:?}");
    }
}

/// The change log tells only successful requests from failed ones. Binance answers a partly
/// successful cancel/replace with an error, so its charge stays.
#[tokio::test]
async fn a_partly_successful_cancel_replace_keeps_its_charge() {
    let answer = (409, half_done(), None);
    let rest = charged_over_rest("POST /api/v3/order/cancelReplace", answer.clone()).await;
    assert_eq!(rest, 1);
    let socket = charged_over_websocket(vec![("order.cancelReplace", answer)]).await;
    assert_eq!(socket, [1]);
}

#[tokio::test]
async fn an_amendment_is_free_only_when_its_reply_shows_that_it_exhausted_the_order() {
    let cases = [
        ((200, amended("EXPIRED", Some("EXHAUSTED")), None), 0),
        ((200, amended("EXPIRED", Some("EXHAUSTED")), Some(3)), 3),
        // The order rests on.
        ((200, amended("PARTIALLY_FILLED", None), None), AMEND_WEIGHT),
        // The reply does not say that the amendment is why the order expired.
        ((200, amended("EXPIRED", None), None), AMEND_WEIGHT),
        (
            (200, amended("EXPIRED", Some("EXCHANGE_CANCELED")), None),
            AMEND_WEIGHT,
        ),
        ((400, refusal(), None), AMEND_WEIGHT),
        // A failure keeps its charge whatever its body says.
        (
            (503, amended("EXPIRED", Some("EXHAUSTED")), None),
            AMEND_WEIGHT,
        ),
    ];
    for (answer, expected) in cases.clone() {
        let case = format!("{answer:?}");
        let charged = charged_over_rest(AMEND_REST, answer).await;
        assert_eq!(charged, expected, "{case}");
    }
    let (calls, expected): (Vec<_>, Vec<_>) = cases
        .into_iter()
        .map(|(answer, charge)| ((AMEND_WEBSOCKET, answer), charge))
        .unzip();
    assert_eq!(charged_over_websocket(calls).await, expected);
}

/// The behaviour guide says that an SBE amend reply cannot state the expiry reason. When the
/// pinned schema gains the field, that text has to change.
#[test]
fn an_sbe_amend_reply_has_no_expiry_reason() {
    let schema: Value = serde_json::from_str(include_str!("../schema/spot/api-sbe.json")).unwrap();
    let message = |name: &str| {
        let messages = schema["schema"]["children"].as_array().unwrap();
        let found = messages.iter().find(|node| node["name"] == name).unwrap();
        found.to_string().contains("expiryReason")
    };
    assert!(message("NewOrderFullResponse"));
    assert!(!message("OrderAmendKeepPriorityResponse"));
}
