// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Spot OCO pairs reach the venue with their exact leg types and amounts.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::{Credentials, Decimal, RequestId, Symbol, WeightPools, spot};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use support::{FixedClock, HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::{Limits, Message, ServerBuilder};

fn config() -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn decimal(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

fn id(value: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(value).unwrap()
}

/// A sell pair around a last price of 100 whose legs each show their own fraction.
macro_rules! iceberg_sell_pair {
    ($request:ty) => {
        <$request>::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("SELL")
            .quantity(Decimal::ONE)
            .above_type("TAKE_PROFIT_LIMIT")
            .above_price(decimal("111"))
            .above_stop_price(decimal("110"))
            .above_time_in_force("GTC")
            .above_iceberg_qty(decimal("0.00125"))
            .below_type("STOP_LOSS_LIMIT")
            .below_price(decimal("89"))
            .below_stop_price(decimal("90"))
            .below_time_in_force("GTC")
            .below_iceberg_qty(decimal("0.00075"))
            .list_client_order_id(id("list"))
            .above_client_order_id(id("above"))
            .below_client_order_id(id("below"))
    };
}

const ICEBERG_SELL_PAIR: [(&str, &str); 11] = [
    ("side", "SELL"),
    ("aboveType", "TAKE_PROFIT_LIMIT"),
    ("abovePrice", "111"),
    ("aboveStopPrice", "110"),
    ("aboveTimeInForce", "GTC"),
    ("aboveIcebergQty", "0.00125"),
    ("belowType", "STOP_LOSS_LIMIT"),
    ("belowPrice", "89"),
    ("belowStopPrice", "90"),
    ("belowTimeInForce", "GTC"),
    ("belowIcebergQty", "0.00075"),
];

/// The venue's own request example, whose leg below is a `LIMIT_MAKER`:
/// <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#place-new-order-list---oco-trade>.
/// The REST rules place that leg "< Last Traded Price < `stopPrice`" on the buy side, and
/// error `-1165` says "A limit order in a buy OCO must be below.":
/// <https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#new-order-list---oco-trade>,
/// <https://github.com/binance/binance-spot-api-docs/blob/master/errors.md>.
macro_rules! documented_buy_pair {
    ($request:ty) => {
        <$request>::new()
            .symbol(Symbol::new("LTCBNB").unwrap())
            .side("BUY")
            .quantity(Decimal::ONE)
            .above_type("STOP_LOSS_LIMIT")
            .above_price(decimal("1.5"))
            .above_stop_price(decimal("1.50000001"))
            .above_time_in_force("GTC")
            .below_type("LIMIT_MAKER")
            .below_price(decimal("1.49999999"))
            .list_client_order_id(id("list"))
            .above_client_order_id(id("above"))
            .below_client_order_id(id("below"))
    };
}

const DOCUMENTED_BUY_PAIR: [(&str, &str); 9] = [
    ("symbol", "LTCBNB"),
    ("side", "BUY"),
    ("quantity", "1"),
    ("aboveType", "STOP_LOSS_LIMIT"),
    ("abovePrice", "1.5"),
    ("aboveStopPrice", "1.50000001"),
    ("aboveTimeInForce", "GTC"),
    ("belowType", "LIMIT_MAKER"),
    ("belowPrice", "1.49999999"),
];

fn receipt() -> Value {
    json!({"orderListId":1,"orders":[
        {"orderId":2,"clientOrderId":"above"},
        {"orderId":3,"clientOrderId":"below"}
    ]})
}

async fn sent_over_rest(request: &spot::rest_requests::OrderListOco) -> BTreeMap<String, String> {
    let mut fixture = HttpFixture::new(200, "", &receipt().to_string(), None, false).await;
    let client = spot::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    client.order_list_oco(request, deadline()).await.unwrap();
    let wire = fixture.requests.recv().await.unwrap();
    fixture.finish().await;
    assert!(
        wire.starts_with("POST /api/v3/orderList/oco HTTP"),
        "{wire}"
    );
    let (_, body) = wire.split_once("\r\n\r\n").unwrap();
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

async fn sent_over_websocket(request: &spot::ws_requests::OrderListPlaceOco) -> Value {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut peer) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        let frame = peer.next().await.unwrap().unwrap();
        let sent: Value = serde_json::from_slice(frame.as_payload()).unwrap();
        let reply = json!({"id": sent["id"], "status": 200, "result": receipt()});
        peer.send(Message::text(reply.to_string())).await.unwrap();
        while let Some(message) = peer.next().await {
            if message.unwrap().is_close() {
                peer.flush().await.unwrap();
                break;
            }
        }
        sent
    });
    let (client, _events, driver) = spot::WsClient::connect(config().websocket_url(&url).unwrap())
        .await
        .unwrap();
    let driver = tokio::spawn(driver.run());
    client
        .order_list_place_oco(request, RequestId::new("oco").unwrap(), deadline())
        .await
        .unwrap();
    client.close().await.unwrap();
    driver.await.unwrap().unwrap();
    let sent = server.await.unwrap();
    assert_eq!(sent["method"], "orderList.place.oco");
    sent["params"].clone()
}

#[tokio::test]
async fn sell_pair_sends_each_leg_its_own_fractional_iceberg_on_both_transports() {
    let rest = sent_over_rest(&iceberg_sell_pair!(spot::rest_requests::OrderListOco)).await;
    let socket =
        sent_over_websocket(&iceberg_sell_pair!(spot::ws_requests::OrderListPlaceOco)).await;
    for (key, expected) in ICEBERG_SELL_PAIR {
        assert_eq!(rest.get(key).map(String::as_str), Some(expected), "{key}");
        assert_eq!(socket[key], expected, "{key}");
    }
}

#[tokio::test]
async fn documented_buy_pair_sends_its_limit_maker_leg_below_on_both_transports() {
    let rest = sent_over_rest(&documented_buy_pair!(spot::rest_requests::OrderListOco)).await;
    let socket =
        sent_over_websocket(&documented_buy_pair!(spot::ws_requests::OrderListPlaceOco)).await;
    for (key, expected) in DOCUMENTED_BUY_PAIR {
        assert_eq!(rest.get(key).map(String::as_str), Some(expected), "{key}");
        assert_eq!(socket[key], expected, "{key}");
    }
}

/// The report of an exit that waits for its size, as Spot Demo sent its order's terms on
/// 2026-12-23 beside an entry that filled at once. The ids are stand-ins.
fn waiting_exit() -> serde_json::Value {
    serde_json::json!({"e":"executionReport","E":1_798_045_203_219_i64,"s":"BTCUSDT",
        "c":"waiting","S":"SELL","o":"STOP_LOSS","f":"GTC","p":"0.00000000",
        "P":"45826.15000000","F":"0.00000000","g":1004,"C":"","x":"NEW","X":"PENDING_NEW",
        "r":"NONE","i":1002,"l":"0.00000000","z":"0.00000000","L":"0.00000000","n":"0",
        "N":null,"T":1_798_045_203_219_i64,"t":-1,"I":1005,"w":false,"m":false,"M":false,
        "O":1_798_045_203_219_i64,"Z":"0.00000000","Y":"0.00000000","Q":"0.00000000",
        "V":"EXPIRE_MAKER"})
}

#[test]
fn a_waiting_exit_without_a_quantity_is_read_and_states_none() {
    let mut row = waiting_exit();
    let report: binance_client::core_trading::spot::stream_models::ExecutionReportEvent =
        serde_json::from_value(row.clone()).unwrap();
    assert_eq!(report.q, None);
    assert!(serde_json::to_value(&report).unwrap().get("q").is_none());

    row["q"] = "0.00013000".into();
    let sized: binance_client::core_trading::spot::stream_models::ExecutionReportEvent =
        serde_json::from_value(row).unwrap();
    assert_eq!(
        sized.q.map(|q| q.to_string()).as_deref(),
        Some("0.00013000")
    );
}
