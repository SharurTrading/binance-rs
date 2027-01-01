// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Spot OCO pairs reach the venue with their exact leg types and amounts, and order lists
//! the venue's documentation rules out never do.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::{Credentials, Decimal, Error, RequestId, Symbol, WeightPools, spot};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use support::{FixedClock, HttpFixture, deadline};
use tokio::{net::TcpListener, task::JoinHandle};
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

/// A connected client, its running driver, and a peer that answers the first request it
/// reads and returns it once the client closes.
async fn open_websocket() -> (
    spot::WsClient,
    JoinHandle<Result<(), Error>>,
    JoinHandle<Value>,
) {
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
    let (client, events, driver) = spot::WsClient::connect(config().websocket_url(&url).unwrap())
        .await
        .unwrap();
    let driver = tokio::spawn(async move {
        // The socket closes when nothing can receive its events.
        let _events = events;
        driver.run().await
    });
    (client, driver, server)
}

async fn sent_over_websocket(request: &spot::ws_requests::OrderListPlaceOco) -> Value {
    let (client, driver, server) = open_websocket().await;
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

/// The same pair with a tenth of its `LIMIT_MAKER` leg on show. The example names no time in
/// force for that leg, so neither does the client.
#[tokio::test]
async fn a_limit_maker_leg_is_sent_as_an_iceberg_without_a_time_in_force_on_both_transports() {
    macro_rules! iceberg {
        ($request:ty) => {
            documented_buy_pair!($request).below_iceberg_qty(decimal("0.10"))
        };
    }
    let rest = sent_over_rest(&iceberg!(spot::rest_requests::OrderListOco)).await;
    let socket = sent_over_websocket(&iceberg!(spot::ws_requests::OrderListPlaceOco)).await;
    assert_eq!(rest["belowType"], "LIMIT_MAKER");
    assert_eq!(rest["belowIcebergQty"], "0.10");
    assert_eq!(rest.get("belowTimeInForce"), None);
    assert_eq!(socket["belowType"], "LIMIT_MAKER");
    assert_eq!(socket["belowIcebergQty"], "0.10");
    assert_eq!(socket.get("belowTimeInForce"), None);
}

/// The OTOCO request example of the WebSocket API document, without its pair:
/// <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#place-new-order-list---otoco-trade>.
macro_rules! documented_otoco {
    ($request:ty) => {
        <$request>::new()
            .symbol(Symbol::new("LTCBNB").unwrap())
            .working_type("LIMIT")
            .working_side("BUY")
            .working_price(decimal("1.5"))
            .working_quantity(Decimal::ONE)
            .working_time_in_force("GTC")
            .pending_side("SELL")
            .pending_quantity(decimal("5"))
            .list_client_order_id(id("list"))
            .working_client_order_id(id("working"))
            .pending_above_client_order_id(id("above"))
            .pending_below_client_order_id(id("below"))
    };
}

/// The example's stop-loss above and `LIMIT_MAKER` below contradict errors -1197 "A stop
/// loss order in a sell OCO must be below." and -1166 "A limit order in a sell OCO must be
/// above.": <https://developers.binance.com/en/docs/products/spot/errors>. Its own prices
/// put the stop, at 0.5, under the limit, at 5.
#[test]
fn the_websocket_otoco_example_is_accepted_only_with_its_legs_exchanged() {
    macro_rules! answers {
        ($request:ty) => {{
            let as_printed = documented_otoco!($request)
                .pending_above_type("STOP_LOSS")
                .pending_above_stop_price(decimal("0.5"))
                .pending_below_type("LIMIT_MAKER")
                .pending_below_price(decimal("5"));
            let exchanged = documented_otoco!($request)
                .pending_above_type("LIMIT_MAKER")
                .pending_above_price(decimal("5"))
                .pending_below_type("STOP_LOSS")
                .pending_below_stop_price(decimal("0.5"));
            (as_printed.build().err(), exchanged.build().err())
        }};
    }
    for (as_printed, exchanged) in [
        answers!(spot::rest_requests::OrderListOtoco),
        answers!(spot::ws_requests::OrderListPlaceOtoco),
    ] {
        assert!(
            matches!(
                as_printed,
                Some(Error::Validation(
                    "the stop-loss leg of a sell pair must be below"
                ))
            ),
            "{as_printed:?}"
        );
        assert!(exchanged.is_none(), "{exchanged:?}");
    }
}

/// The working order of the OPO and OPOCO request examples of the WebSocket API document:
/// <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#opo-trade>,
/// <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#opoco-trade>.
macro_rules! documented_opo {
    ($request:ty, $price:expr, $quantity:expr) => {
        <$request>::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .working_type("LIMIT")
            .working_side("BUY")
            .working_price(decimal($price))
            .working_quantity(decimal($quantity))
            .working_time_in_force("GTC")
            .pending_side("SELL")
            .list_client_order_id(id("list"))
            .working_client_order_id(id("working"))
    };
}

macro_rules! documented_opo_order {
    ($request:ty) => {
        documented_opo!($request, "101496", "0.0007")
            .pending_type("MARKET")
            .pending_client_order_id(id("pending"))
    };
}

macro_rules! documented_opoco {
    ($request:ty) => {
        documented_opo!($request, "102496", "0.0017")
            .pending_above_type("LIMIT_MAKER")
            .pending_above_price(decimal("104261"))
            .pending_above_client_order_id(id("above"))
            .pending_below_type("STOP_LOSS_LIMIT")
            .pending_below_price(decimal("101613"))
            .pending_below_stop_price(decimal("10100"))
            .pending_below_time_in_force("IOC")
            .pending_below_client_order_id(id("below"))
    };
}

#[test]
fn the_documented_opo_and_opoco_examples_are_accepted() {
    use spot::{rest_requests as rest, ws_requests as socket};
    for error in [
        documented_opo_order!(rest::OrderListOpo).build().err(),
        documented_opo_order!(socket::OrderListPlaceOpo)
            .build()
            .err(),
        documented_opoco!(rest::OrderListOpoco).build().err(),
        documented_opoco!(socket::OrderListPlaceOpoco).build().err(),
    ] {
        assert!(error.is_none(), "{error:?}");
    }
}

/// The catalog pages give other examples than the WebSocket API document. Their pairs are a
/// `STOP_LOSS_LIMIT` above a `STOP_LOSS`, and their OPO and OPOCO buy twice:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place-oco>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place-otoco>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place-opo>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place-opoco>.
/// The REST catalog pages give the same types and sides.
#[test]
fn the_types_and_sides_of_the_catalog_examples_are_refused() {
    const TWO_STOPS: &str = "a pair needs a LIMIT_MAKER or take-profit leg";
    const BUYS_TWICE: &str = "the pending side of an OPO or OPOCO must be SELL";
    macro_rules! answers {
        ($requests:ident, $oco:ident, $otoco:ident, $opo:ident, $opoco:ident) => {{
            use spot::$requests::{$oco, $opo, $opoco, $otoco};
            let two_stops = documented_otoco!($otoco)
                .pending_side("BUY")
                .pending_above_type("STOP_LOSS_LIMIT")
                .pending_above_price(Decimal::ONE)
                .pending_above_stop_price(Decimal::ONE)
                .pending_above_time_in_force("GTC")
                .pending_below_type("STOP_LOSS")
                .pending_below_stop_price(Decimal::ONE);
            let oco = $oco::new()
                .symbol(Symbol::new("BNBUSDT").unwrap())
                .side("BUY")
                .quantity(Decimal::ONE)
                .above_type("STOP_LOSS_LIMIT")
                .above_price(decimal("1.5"))
                .above_stop_price(decimal("1.50000001"))
                .above_time_in_force("GTC")
                .below_type("STOP_LOSS")
                .below_stop_price(decimal("1.50000001"))
                .list_client_order_id(id("list"))
                .above_client_order_id(id("above"))
                .below_client_order_id(id("below"));
            [
                (oco.build().err(), TWO_STOPS),
                (two_stops.build().err(), TWO_STOPS),
                (
                    documented_opo_order!($opo)
                        .pending_side("BUY")
                        .build()
                        .err(),
                    BUYS_TWICE,
                ),
                (
                    documented_opoco!($opoco)
                        .pending_side("BUY")
                        .pending_above_type("STOP_LOSS_LIMIT")
                        .pending_below_type("STOP_LOSS")
                        .build()
                        .err(),
                    BUYS_TWICE,
                ),
            ]
        }};
    }
    for (error, refusal) in [
        answers!(
            rest_requests,
            OrderListOco,
            OrderListOtoco,
            OrderListOpo,
            OrderListOpoco
        ),
        answers!(
            ws_requests,
            OrderListPlaceOco,
            OrderListPlaceOtoco,
            OrderListPlaceOpo,
            OrderListPlaceOpoco
        ),
    ]
    .into_iter()
    .flatten()
    {
        assert!(
            matches!(error, Some(Error::Validation(found)) if found == refusal),
            "{refusal}: {error:?}"
        );
    }
}

/// What the lists of one transport answer when they are sent with a pair or a side the
/// venue rules out. The setters return the request itself, so a caller can send one that
/// was never built, and only the send can refuse it.
macro_rules! send_ruled_out {
    ($client:ident [$($id:expr)?], $requests:ident, $place_oco:ident $oco:ident,
        $place_otoco:ident $otoco:ident, $place_opo:ident $opo:ident,
        $place_opoco:ident $opoco:ident) => {{
        use spot::$requests::{$oco, $opo, $opoco, $otoco};
        macro_rules! send {
            ($send:ident, $request:expr) => {
                $client.$send(&$request, $($id,)? deadline()).await.err()
            };
        }
        let two_stops = iceberg_sell_pair!($oco).above_type("STOP_LOSS_LIMIT");
        let two_profits = documented_otoco!($otoco)
            .pending_above_type("LIMIT_MAKER")
            .pending_above_price(decimal("5"))
            .pending_below_type("TAKE_PROFIT")
            .pending_below_stop_price(decimal("0.5"));
        [
            (
                send!($place_oco, two_stops),
                "a pair needs a LIMIT_MAKER or take-profit leg",
            ),
            (
                send!($place_oco, documented_buy_pair!($oco).side("SELL")),
                "the stop-loss leg of a sell pair must be below",
            ),
            (
                send!($place_otoco, two_profits),
                "a pair needs a stop-loss leg",
            ),
            (
                send!($place_opo, documented_opo_order!($opo).pending_side("BUY")),
                "the pending side of an OPO or OPOCO must be SELL",
            ),
            (
                send!($place_opoco, documented_opoco!($opoco).working_side("SELL")),
                "the working side of an OPO or OPOCO must be BUY",
            ),
        ]
    }};
}

fn assert_refused_at_send(answers: [(Option<Error>, &str); 5]) {
    for (error, refusal) in answers {
        assert!(
            matches!(error, Some(Error::Validation(found)) if found == refusal),
            "{refusal}: {error:?}"
        );
    }
}

#[tokio::test]
async fn a_ruled_out_list_reaches_no_rest_connection() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let client = spot::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    assert_refused_at_send(send_ruled_out!(
        client [], rest_requests, order_list_oco OrderListOco,
        order_list_otoco OrderListOtoco, order_list_opo OrderListOpo,
        order_list_opoco OrderListOpoco
    ));
    assert_eq!(fixture.connections_accepted(), 0);
}

/// The peer returns the first request it reads, which is the allowed one sent last.
#[tokio::test]
async fn a_ruled_out_list_is_never_written_to_an_open_websocket() {
    let (client, driver, server) = open_websocket().await;
    assert_refused_at_send(send_ruled_out!(
        client [RequestId::new("ruled-out").unwrap()], ws_requests,
        order_list_place_oco OrderListPlaceOco, order_list_place_otoco OrderListPlaceOtoco,
        order_list_place_opo OrderListPlaceOpo, order_list_place_opoco OrderListPlaceOpoco
    ));
    client
        .order_list_place_oco(
            &documented_buy_pair!(spot::ws_requests::OrderListPlaceOco),
            RequestId::new("allowed").unwrap(),
            deadline(),
        )
        .await
        .unwrap();
    client.close().await.unwrap();
    driver.await.unwrap().unwrap();
    assert_eq!(server.await.unwrap()["id"], "allowed");
}

/// The report of an exit whose size its entry's fill still had to give, as Spot Demo sent
/// it on 2026-12-23. The ids are stand-ins, and an absent commission asset is left out.
fn waiting_exit() -> Value {
    json!({"e":"executionReport","E":1_798_046_244_572_i64,"s":"BTCUSDT",
        "c":"00000000-0000-7000-8000-000000000002","S":"SELL","o":"STOP_LOSS","f":"GTC",
        "p":"0.00000000","P":"45977.36000000","F":"0.00000000","g":1004,"C":"","x":"NEW",
        "X":"PENDING_NEW","r":"NONE","i":1002,"l":"0.00000000","z":"0.00000000",
        "L":"0.00000000","n":"0","T":1_798_046_244_571_i64,"t":-1,"I":1006,"w":false,"m":false,
        "M":false,"O":1_798_046_244_571_i64,"Z":"0.00000000","Y":"0.00000000",
        "Q":"0.00000000","V":"EXPIRE_MAKER"})
}

#[test]
fn a_waiting_exit_without_a_quantity_is_read_and_states_none() {
    use spot::stream_models::ExecutionReportEvent;
    let mut row = waiting_exit();
    let report: ExecutionReportEvent = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(report.q, None);
    assert_eq!(serde_json::to_value(&report).unwrap().get("q"), None);

    row["q"] = json!("0.00013000");
    let sized: ExecutionReportEvent = serde_json::from_value(row).unwrap();
    assert_eq!(sized.q, Some(decimal("0.00013000")));
}

/// The report of a pair's stop that the venue ended because the target had filled, as Spot
/// Demo sent it on 2026-12-26. The ids are stand-ins.
#[test]
fn the_side_of_a_pair_the_venue_ends_names_no_client_id_of_its_own() {
    use spot::stream_models::ExecutionReportEvent;
    let mut row = json!({"e":"executionReport","E":1_798_276_993_013_i64,"s":"BTCUSDT",
        "c":null,"S":"SELL","o":"STOP_LOSS","f":"GTC","q":"0.00014000","p":"0.00000000",
        "P":"48152.20000000","F":"0.00000000","g":1019,
        "C":"00000000-0000-7000-8000-000000000008","x":"EXPIRED","X":"EXPIRED","r":"NONE",
        "i":1017,"l":"0.00000000","z":"0.00000000","L":"0.00000000","n":"0","N":null,
        "T":1_798_276_993_012_i64,"t":-1,"I":1023,"w":false,"m":false,"M":false,
        "O":1_798_276_796_479_i64,"Z":"0.00000000","Y":"0.00000000","Q":"0.00000000",
        "V":"EXPIRE_MAKER","eR":"OCO_TRIGGER"});
    let report: ExecutionReportEvent = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(report.c, None);
    assert_eq!(
        report.upper_c.as_deref(),
        Some("00000000-0000-7000-8000-000000000008")
    );
    assert_eq!(report.i, 1017);
    assert_eq!(report.e_r.as_deref(), Some("OCO_TRIGGER"));

    row["c"] = json!("00000000-0000-7000-8000-000000000008");
    let named: ExecutionReportEvent = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(named.c, Some(id("00000000-0000-7000-8000-000000000008")));

    row["c"] = json!("");
    assert!(serde_json::from_value::<ExecutionReportEvent>(row).is_err());
}
