// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A field that no model names is kept as the venue sent it, whatever number it holds and
//! however deep, and the event or reply around it is delivered. The numbers are synthetic.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    Credentials, Decimal, Error, Outcome, RequestId, Symbol, TransportFailure, WeightPools,
    advanced_trading::portfolio_margin, options, spot, usdm,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

/// What no model names: integers on both sides of 64 and of 128 bits, and decimals that no
/// float holds, by themselves and inside an object and an array.
const FUTURE: &str = r#"{
    "futureId": 18446744073709551616,
    "futureList": [-9223372036854775809, [340282366920938463463374607431768211455]],
    "futureObject": {
        "least": -170141183460469231731687303715884105728,
        "wider": 340282366920938463463374607431768211456,
        "narrower": -170141183460469231731687303715884105729,
        "fraction": 0.12345678901234567890123456789012345678901234567890,
        "trailingZero": 1.10,
        "rows": [{"id": 99999999999999999999999999999999}]
    }
}"#;

fn future() -> Value {
    serde_json::from_str(FUTURE).unwrap()
}

/// The object, with the members of [`FUTURE`] beside its own.
fn with_future(mut object: Value) -> Value {
    let Value::Object(members) = future() else {
        panic!("object required");
    };
    object.as_object_mut().unwrap().extend(members);
    object
}

#[test]
fn the_fixture_holds_every_digit_it_states() {
    let (shown, written) = (future().to_string(), FUTURE.replace([' ', '\n'], ""));
    for number in written.split(|c: char| !(c.is_ascii_digit() || "-.".contains(c))) {
        assert!(shown.contains(number), "{number}");
    }
}

fn spot_config(pools: &WeightPools) -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, pools)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn execution_report() -> Value {
    json!({
        "e": "executionReport", "E": 1_499_405_658_658_i64, "s": "ETHBTC",
        "c": "mUvoqJxFIILMdfAW5iGSOW", "S": "BUY", "o": "LIMIT", "f": "GTC",
        "q": "1.00000000", "p": "0.10264410", "P": "0.00000000", "F": "0.00000000", "g": -1,
        "C": "", "x": "NEW", "X": "NEW", "r": "NONE", "i": 4_293_153, "l": "0.00000000",
        "z": "0.00000000", "L": "0.00000000", "n": "0", "N": null,
        "T": 1_499_405_658_657_i64, "t": -1, "I": 8_641_984, "w": true, "m": false, "M": false,
        "O": 1_499_405_658_657_i64, "Z": "0.00000000", "Y": "0.00000000", "Q": "0.00000000",
        "V": "NONE"
    })
}

#[tokio::test]
async fn a_spot_socket_keeps_wide_numbers_in_events_and_replies() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        for event in [
            json!({"e":"balanceUpdate","E":1,"a":"BTC","d":"1.5","T":2}),
            execution_report(),
        ] {
            let frame = json!({"subscriptionId": 7, "event": with_future(event)});
            ws.send(Message::text(frame.to_string())).await.unwrap();
        }
        while let Some(message) = ws.next().await {
            let message = message.unwrap();
            if message.is_close() {
                break;
            }
            let Some(text) = message.as_text() else {
                continue;
            };
            let request: Value = serde_json::from_str(text).unwrap();
            let result = with_future(json!({"symbol": "BTCUSDT", "price": "4.5"}));
            let reply = json!({"id": request["id"], "status": 200, "result": result});
            ws.send(Message::text(reply.to_string())).await.unwrap();
        }
    });
    let config = spot_config(&WeightPools::new())
        .websocket_url(&url)
        .unwrap();
    let (client, mut events, driver) = spot::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        events.recv().await,
        Some(spot::ApiEvent::Established(_))
    ));
    let mut next = async || match events.recv().await {
        Some(spot::ApiEvent::UserData { payload, .. }) => payload,
        other => panic!("user event required, got {other:?}"),
    };
    let spot::event_payloads::UserPayload::BalanceUpdate(balance) = next().await else {
        panic!("balance update required");
    };
    assert_eq!(balance.d, Decimal::new(15, 1));
    assert_eq!(balance.extra.as_value(), &future());
    let spot::event_payloads::UserPayload::ExecutionReport(report) = next().await else {
        panic!("execution report required");
    };
    assert_eq!(
        report.c.as_ref().map(spot::ClientOrderId::as_str),
        Some("mUvoqJxFIILMdfAW5iGSOW")
    );
    assert_eq!(report.extra.as_value(), &future());

    let request = spot::ws_requests::TickerPrice::new().symbol(Symbol::new("BTCUSDT").unwrap());
    let reply = client
        .ticker_price(&request, RequestId::new("ticker").unwrap(), deadline())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&reply.data).unwrap(),
        with_future(json!({"symbol": "BTCUSDT", "price": "4.5"}))
    );
    client.close().await.unwrap();
    while !matches!(events.recv().await, Some(spot::ApiEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

async fn spot_venue(status: u16, body: &Value) -> (HttpFixture, spot::RestClient) {
    let venue = HttpFixture::new(status, "", &body.to_string(), None, false).await;
    let config = spot_config(&WeightPools::new())
        .rest_url(&venue.url)
        .unwrap();
    (venue, spot::RestClient::new(config).unwrap())
}

#[tokio::test]
async fn a_spot_rest_reply_keeps_wide_numbers_in_an_order_and_in_each_list_member() {
    let order = with_future(json!({"symbol":"BTCUSDT","orderId":7,"clientOrderId":"caller-1"}));
    let (venue, client) = spot_venue(200, &order).await;
    let request = spot::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(spot::ClientOrderId::new("caller-1").unwrap());
    let reply = client.new_order(&request, deadline()).await.unwrap();
    venue.finish().await;
    assert_eq!(reply.data.order_id, 7);
    assert_eq!(reply.data.extra.as_value(), &future());

    let refusal = with_future(json!({"code": -2011, "msg": "synthetic"}));
    let (venue, client) = spot_venue(200, &json!([order, refusal])).await;
    let request =
        spot::rest_requests::DeleteOpenOrders::new().symbol(Symbol::new("BTCUSDT").unwrap());
    let reply = client
        .delete_open_orders(&request, deadline())
        .await
        .unwrap();
    venue.finish().await;
    let [
        spot::wire::BatchResult::Success(spot::rest_models::DeleteOpenOrdersResponseItem::Order(
            cancelled,
        )),
        spot::wire::BatchResult::Failure(refused),
    ] = reply.data.as_slice()
    else {
        panic!("a cancelled order and a refusal required");
    };
    assert_eq!(cancelled.extra.as_value(), &future());
    assert_eq!(refused.extra.as_value(), &future());
}

/// A leg of a cancel-replace counts as accepted only if its receipt decodes.
#[tokio::test]
async fn a_cancel_replace_leg_with_wide_numbers_keeps_its_outcome() {
    let receipt = |id: &str| with_future(json!({"orderId": 11, "clientOrderId": id}));
    let refusal = |code: i64| with_future(json!({"code": code, "msg": "synthetic"}));
    for (cancel, new_order, accepted, rejected) in [
        (receipt("cancel"), refusal(-2010), "cancel", "newOrder"),
        (refusal(-2011), receipt("new"), "newOrder", "cancel"),
    ] {
        let result = |leg: &str| {
            if leg == accepted {
                "SUCCESS"
            } else {
                "FAILURE"
            }
        };
        let body = json!({"code": -2021, "msg": "synthetic", "data": {
            "cancelResult": result("cancel"), "cancelResponse": cancel,
            "newOrderResult": result("newOrder"), "newOrderResponse": new_order,
        }});
        let (venue, client) = spot_venue(409, &body).await;
        let request = spot::rest_requests::OrderCancelReplace::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .cancel_replace_mode("ALLOW_FAILURE")
            .cancel_orig_client_order_id(spot::ClientOrderId::new("old").unwrap())
            .cancel_new_client_order_id(spot::ClientOrderId::new("cancel").unwrap())
            .new_client_order_id(spot::ClientOrderId::new("new").unwrap());
        let error = client
            .order_cancel_replace(&request, deadline())
            .await
            .unwrap_err();
        venue.finish().await;
        let Error::Venue(failure) = error else {
            panic!("venue evidence required: {error:?}");
        };
        let legs = failure.partial.unwrap().legs;
        assert_eq!(legs[accepted].outcome, Outcome::Accepted);
        assert_eq!(legs[rejected].outcome, Outcome::Rejected);
        assert_eq!(failure.outcome, Outcome::Partial);
    }
}

/// A model that reads a part of a reply by itself keeps what the whole reply would.
#[test]
fn a_part_that_is_decoded_by_itself_keeps_wide_numbers() {
    use portfolio_margin::rest_models::CancelMarginAccountAllOpenOrdersOnASymbolResponseItem as Cancelled;
    use spot::rest_models::ExchangeInfoResponseSymbolsItemFiltersItem as Filter;
    let filter: Filter = serde_json::from_value(with_future(json!({
        "filterType": "MAX_NUM_ORDERS", "maxNumOrders": 200
    })))
    .unwrap();
    let Filter::MaxNumOrders(filter) = filter else {
        panic!("a documented filter required");
    };
    assert_eq!(filter.extra.as_value(), &future());

    let order = with_future(json!({
        "symbol": "BTCUSDT", "origClientOrderId": "E6APeyTJvkMvLMYMqu1KQ4", "orderId": 11,
        "orderListId": -1, "clientOrderId": "pXLV6Hz6mprAcVYpVMTGgx", "price": "0.089853",
        "origQty": "0.178622", "executedQty": "0.000000", "cummulativeQuoteQty": "0.000000",
        "status": "CANCELED", "timeInForce": "GTC", "type": "LIMIT", "side": "BUY"
    }));
    let Cancelled::Order(order) = serde_json::from_value(order).unwrap() else {
        panic!("a cancelled order required");
    };
    assert_eq!(order.extra.as_value(), &future());

    let order = with_future(json!({"orderId": 7, "clientOrderId": "caller-1"}));
    let member = serde_json::from_value(order).unwrap();
    let usdm::wire::BatchResult::<usdm::rest_models::NewOrderResponse>::Success(placed) = member
    else {
        panic!("a placed order required");
    };
    assert_eq!(json!(placed.extra), future());

    let order = with_future(json!({
        "orderId": 4_611_875_134_427_365_377_i64, "symbol": "BTC-200730-9000-C",
        "price": "100", "quantity": "1", "executedQty": "0", "side": "BUY", "type": "LIMIT",
        "timeInForce": "GTC", "reduceOnly": false, "createTime": 1_592_465_880_683_i64,
        "updateTime": 1_566_818_724_722_i64, "status": "NEW", "avgPrice": "0", "source": "API",
        "clientOrderId": "", "priceScale": 2, "quantityScale": 2, "optionSide": "CALL",
        "quoteAsset": "USDT", "mmp": false, "selfTradePreventionMode": "EXPIRE_MAKER"
    }));
    let member = serde_json::from_value(order).unwrap();
    let options::wire::BatchResult::<options::rest_models::NewOrderResponse>::Success(placed) =
        member
    else {
        panic!("a placed order required");
    };
    assert_eq!(placed.extra.as_value(), &future());
}

/// A refused member of a batch is known not to have been placed. Kept as unknown evidence, it
/// would have to be resolved by a read.
#[test]
fn a_refused_batch_member_with_wide_numbers_stays_a_refusal() {
    // A member is a refusal when its code is negative, and also when it is no order.
    for code in [-2011, 400] {
        let member = with_future(json!({"code": code, "msg": "synthetic"}));
        let usdm::wire::BatchResult::<usdm::rest_models::NewOrderResponse>::Failure(refused) =
            serde_json::from_value(member.clone()).unwrap()
        else {
            panic!("a refusal required for {code}");
        };
        assert_eq!((refused.code, json!(refused.extra)), (code, future()));
        let options::wire::BatchResult::<options::rest_models::NewOrderResponse>::Failure(refused) =
            serde_json::from_value(member.clone()).unwrap()
        else {
            panic!("a refusal required for {code}");
        };
        assert_eq!((refused.code, json!(refused.extra)), (code, future()));
        let spot::wire::BatchResult::<spot::rest_models::DeleteOpenOrdersResponseItem>::Failure(
            refused,
        ) = serde_json::from_value(member).unwrap()
        else {
            panic!("a refusal required for {code}");
        };
        assert_eq!((refused.code, json!(refused.extra)), (code, future()));
    }
}

/// A number is no object, so no reply is read from one as an object that states none of its
/// members.
#[tokio::test]
async fn a_number_in_the_place_of_an_object_is_refused() {
    for body in [
        "7",
        "18446744073709551616",
        "[-9223372036854775809]",
        "340282366920938463463374607431768211456",
        "1.10",
        "[1.10]",
    ] {
        let (venue, client) = spot_venue(200, &serde_json::from_str(body).unwrap()).await;
        let error = client
            .ticker_price(&spot::rest_requests::TickerPrice::new(), deadline())
            .await
            .unwrap_err();
        venue.finish().await;
        assert!(
            matches!(
                error,
                Error::Transport {
                    failure: Some(TransportFailure::ResponseDecodeFailed),
                    ..
                }
            ),
            "{body}: {error:?}"
        );
    }
}
