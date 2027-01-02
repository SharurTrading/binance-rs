// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Pegged Spot orders: what the venue's page rules out is refused before sending, by every
//! request and list leg that can carry a peg, and what it allows is not.
//!
//! The rules: <https://developers.binance.com/en/docs/products/spot/faqs/pegged_orders>.
#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::{
    Credentials, Decimal, Error, RequestId, Symbol, WeightPools, spot, spot::fix,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

/// The pegged terms of one order, or of the list leg that places it. Without a peg the
/// order carries its own price.
#[derive(Clone, Copy, Debug)]
struct Pegged {
    kind: &'static str,
    time_in_force: Option<&'static str>,
    peg: Option<&'static str>,
    offset: Option<i64>,
}

impl Pegged {
    /// A `LIMIT` or `LIMIT_MAKER`: the only types a working leg takes.
    fn is_limit(self) -> bool {
        matches!(self.kind, "LIMIT" | "LIMIT_MAKER")
    }
    fn has_trigger(self) -> bool {
        !self.is_limit() && self.kind != "MARKET"
    }
    fn is_stop_loss(self) -> bool {
        matches!(self.kind, "STOP_LOSS" | "STOP_LOSS_LIMIT")
    }
    /// The side of a pair that takes this order above, and the side that takes it below.
    fn side_above(self) -> &'static str {
        if self.is_stop_loss() { "BUY" } else { "SELL" }
    }
    fn side_below(self) -> &'static str {
        if self.is_stop_loss() { "SELL" } else { "BUY" }
    }
}

fn pegged(kind: &'static str, peg: &'static str, time_in_force: Option<&'static str>) -> Pegged {
    Pegged {
        kind,
        time_in_force,
        peg: Some(peg),
        offset: None,
    }
}

fn id(text: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(text).unwrap()
}

/// What building the request refuses once the setters of one leg carry the pegged terms.
/// A working leg has no stop price: it is a `LIMIT` or a `LIMIT_MAKER`.
macro_rules! refusal {
    ($request:expr, $terms:expr, single) => {
        refusal!($request, $terms, type_value time_in_force price [stop_price]
            peg_price_type peg_offset_type peg_offset_value)
    };
    ($request:expr, $terms:expr, above) => {
        refusal!($request, $terms, above_type above_time_in_force above_price [above_stop_price]
            above_peg_price_type above_peg_offset_type above_peg_offset_value)
    };
    ($request:expr, $terms:expr, below) => {
        refusal!($request, $terms, below_type below_time_in_force below_price [below_stop_price]
            below_peg_price_type below_peg_offset_type below_peg_offset_value)
    };
    ($request:expr, $terms:expr, working) => {
        refusal!($request, $terms, working_type working_time_in_force working_price []
            working_peg_price_type working_peg_offset_type working_peg_offset_value)
    };
    ($request:expr, $terms:expr, pending) => {
        refusal!($request, $terms,
            pending_type pending_time_in_force pending_price [pending_stop_price]
            pending_peg_price_type pending_peg_offset_type pending_peg_offset_value)
    };
    ($request:expr, $terms:expr, pending_above) => {
        refusal!($request, $terms,
            pending_above_type pending_above_time_in_force pending_above_price
            [pending_above_stop_price]
            pending_above_peg_price_type pending_above_peg_offset_type
            pending_above_peg_offset_value)
    };
    ($request:expr, $terms:expr, pending_below) => {
        refusal!($request, $terms,
            pending_below_type pending_below_time_in_force pending_below_price
            [pending_below_stop_price]
            pending_below_peg_price_type pending_below_peg_offset_type
            pending_below_peg_offset_value)
    };
    ($request:expr, $terms:expr, $kind:ident $time_in_force:ident $price:ident
        [$($stop_price:ident)?]
        $peg:ident $offset_type:ident $offset_value:ident) => {{
        let terms: Pegged = $terms;
        let mut request = $request.$kind(terms.kind);
        request = match terms.peg {
            Some(peg) => request.$peg(peg),
            None => request.$price(Decimal::from(50)),
        };
        if let Some(value) = terms.time_in_force {
            request = request.$time_in_force(value);
        }
        $(if terms.has_trigger() {
            request = request.$stop_price(Decimal::from(40));
        })?
        if let Some(levels) = terms.offset {
            request = request.$offset_type("PRICE_LEVEL").$offset_value(levels);
        }
        request.build().err()
    }};
}

/// A single order of one BTC, without its type.
macro_rules! single {
    ($order:ident) => {
        $order::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .quantity(Decimal::ONE)
            .new_client_order_id(id("new"))
    };
}

/// The same order in place of one that it cancels.
macro_rules! replacement {
    ($order:ident) => {
        single!($order)
            .cancel_replace_mode("STOP_ON_FAILURE")
            .cancel_order_id(7)
            .cancel_new_client_order_id(id("cancel"))
    };
}

/// The unpegged types above and below in a pair on this side.
fn pair(side: &str) -> (&'static str, &'static str) {
    if side == "BUY" {
        ("STOP_LOSS", "TAKE_PROFIT")
    } else {
        ("TAKE_PROFIT", "STOP_LOSS")
    }
}

/// The list with this order of its pair left unpegged.
macro_rules! unpegged {
    ($list:expr, $side:expr, above) => {
        $list
            .above_type(pair($side).0)
            .above_stop_price(Decimal::from(60))
    };
    ($list:expr, $side:expr, below) => {
        $list
            .below_type(pair($side).1)
            .below_stop_price(Decimal::from(20))
    };
    ($list:expr, $side:expr, pending_above) => {
        $list
            .pending_above_type(pair($side).0)
            .pending_above_stop_price(Decimal::from(60))
    };
    ($list:expr, $side:expr, pending_below) => {
        $list
            .pending_below_type(pair($side).1)
            .pending_below_stop_price(Decimal::from(20))
    };
}

/// The list with both orders of a pair that sells left unpegged.
macro_rules! unpegged_pair {
    ($list:expr) => {
        unpegged!(
            unpegged!($list, "SELL", pending_above),
            "SELL",
            pending_below
        )
    };
}

/// An OCO without the types of its two orders.
macro_rules! oco {
    ($list:ident, $side:expr) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .side($side)
            .quantity(Decimal::ONE)
            .above_client_order_id(id("above"))
            .below_client_order_id(id("below"))
    };
}

/// An unpegged working order that, once filled, places an unpegged `MARKET` order.
macro_rules! one_pending {
    ($list:ident) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .working_type("LIMIT_MAKER")
            .working_side("BUY")
            .working_client_order_id(id("working"))
            .working_price(Decimal::from(30))
            .working_quantity(Decimal::ONE)
            .pending_type("MARKET")
            .pending_side("SELL")
            .pending_client_order_id(id("pending"))
    };
}

/// An unpegged working order that, once filled, places a pair on `$side`, without the types
/// of that pair.
macro_rules! two_pending {
    ($list:ident, $side:expr) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .working_type("LIMIT_MAKER")
            .working_side(if $side == "BUY" { "SELL" } else { "BUY" })
            .working_client_order_id(id("working"))
            .working_price(Decimal::from(30))
            .working_quantity(Decimal::ONE)
            .pending_side($side)
            .pending_above_client_order_id(id("above"))
            .pending_below_client_order_id(id("below"))
    };
}

/// The result of placing the pegged order through one transport's every request and leg
/// that takes its type.
macro_rules! placements {
    ($name:ident, $requests:ident, $new:ident, $oco:ident, $oto:ident, $otoco:ident,
        $opo:ident, $opoco:ident) => {
        fn $name(terms: Pegged) -> Vec<(&'static str, Option<Error>)> {
            use spot::$requests::{
                OrderCancelReplace, OrderTest, $new, $oco, $opo, $opoco, $oto, $otoco,
            };
            let quantity = Decimal::ONE;
            let replace = replacement!(OrderCancelReplace);
            let oto = one_pending!($oto).pending_quantity(quantity);
            let opo = one_pending!($opo);
            let otoco = |side| two_pending!($otoco, side).pending_quantity(quantity);
            let opoco = two_pending!($opoco, "SELL");
            let mut results = vec![
                ("new order", refusal!(single!($new), terms, single)),
                ("order test", refusal!(single!(OrderTest), terms, single)),
                ("cancel-replace", refusal!(replace, terms, single)),
                ("OTO pending", refusal!(oto.clone(), terms, pending)),
                ("OPO pending", refusal!(opo.clone(), terms, pending)),
            ];
            if terms.is_limit() {
                results.extend([
                    ("OTO working", refusal!(oto, terms, working)),
                    ("OPO working", refusal!(opo, terms, working)),
                    (
                        "OTOCO working",
                        refusal!(unpegged_pair!(otoco("SELL")), terms, working),
                    ),
                    (
                        "OPOCO working",
                        refusal!(unpegged_pair!(opoco.clone()), terms, working),
                    ),
                ]);
            }
            if terms.has_trigger() || terms.kind == "LIMIT_MAKER" {
                let (above, below) = (terms.side_above(), terms.side_below());
                let oco_above = unpegged!(oco!($oco, above), above, below);
                let oco_below = unpegged!(oco!($oco, below), below, above);
                let otoco_above = unpegged!(otoco(above), above, pending_below);
                let otoco_below = unpegged!(otoco(below), below, pending_above);
                results.extend([
                    ("OCO above", refusal!(oco_above, terms, above)),
                    ("OCO below", refusal!(oco_below, terms, below)),
                    ("OTOCO above", refusal!(otoco_above, terms, pending_above)),
                    ("OTOCO below", refusal!(otoco_below, terms, pending_below)),
                    if terms.is_stop_loss() {
                        let opoco = unpegged!(opoco, "SELL", pending_above);
                        ("OPOCO below", refusal!(opoco, terms, pending_below))
                    } else {
                        let opoco = unpegged!(opoco, "SELL", pending_below);
                        ("OPOCO above", refusal!(opoco, terms, pending_above))
                    },
                ]);
            }
            results
        }
    };
}
placements!(
    rest,
    rest_requests,
    NewOrder,
    OrderListOco,
    OrderListOto,
    OrderListOtoco,
    OrderListOpo,
    OrderListOpoco
);
placements!(
    socket,
    ws_requests,
    OrderPlace,
    OrderListPlaceOco,
    OrderListPlaceOto,
    OrderListPlaceOtoco,
    OrderListPlaceOpo,
    OrderListPlaceOpoco
);

fn assert_accepted(terms: Pegged) {
    for (transport, results) in [("REST", rest(terms)), ("WebSocket", socket(terms))] {
        for (place, error) in results {
            assert!(
                error.is_none(),
                "{transport} {place} {terms:?} is allowed: {error:?}"
            );
        }
    }
}

fn assert_refused(terms: Pegged, reasons: &[&str]) {
    for (transport, results) in [("REST", rest(terms)), ("WebSocket", socket(terms))] {
        for (place, error) in results {
            assert!(
                matches!(error, Some(Error::Validation(found)) if reasons.contains(&found)),
                "{transport} {place} {terms:?} must be refused for {reasons:?}: {error:?}"
            );
        }
    }
}

/// "All order types, with the exception of `MARKET` orders, are supported", and only
/// `LIMIT` and `LIMIT_MAKER` restrict which peg or time in force they take.
#[test]
fn every_documented_pegged_order_is_accepted_by_every_request_and_leg() {
    for terms in [
        pegged("LIMIT", "PRIMARY_PEG", Some("GTC")),
        pegged("LIMIT", "MARKET_PEG", Some("GTC")),
        pegged("LIMIT", "MARKET_PEG", Some("IOC")),
        pegged("LIMIT", "MARKET_PEG", Some("FOK")),
        pegged("LIMIT_MAKER", "PRIMARY_PEG", None),
    ] {
        assert_accepted(terms);
    }
    for kind in ["STOP_LOSS_LIMIT", "TAKE_PROFIT_LIMIT"] {
        for peg in ["PRIMARY_PEG", "MARKET_PEG"] {
            for time_in_force in ["GTC", "IOC", "FOK"] {
                assert_accepted(pegged(kind, peg, Some(time_in_force)));
            }
        }
    }
}

/// "Since both `STOP_LOSS` and `TAKE_PROFIT` orders place a `MARKET` order once the stop
/// condition is met, these order types cannot be pegged", and neither can `MARKET` itself.
#[test]
fn an_order_that_executes_at_market_cannot_be_pegged() {
    for peg in ["PRIMARY_PEG", "MARKET_PEG"] {
        assert_refused(pegged("MARKET", peg, None), &["MARKET price/peg"]);
    }
    for kind in ["STOP_LOSS", "TAKE_PROFIT"] {
        for peg in ["PRIMARY_PEG", "MARKET_PEG"] {
            assert_refused(
                pegged(kind, peg, None),
                &["STOP_LOSS and TAKE_PROFIT cannot be pegged"],
            );
        }
    }
}

/// `LIMIT_MAKER`: "Only `pegPriceType=PRIMARY_PEG` is allowed."
#[test]
fn a_limit_maker_order_pegs_only_to_its_own_side_of_the_book() {
    assert_refused(
        pegged("LIMIT_MAKER", "MARKET_PEG", None),
        &["LIMIT_MAKER allows only PRIMARY_PEG"],
    );
}

/// `LIMIT`: "With `pegPriceType=PRIMARY_PEG` only `timeInForce=GTC` is allowed."
#[test]
fn a_limit_order_pegged_to_its_own_side_rests_until_canceled() {
    for time_in_force in ["IOC", "FOK"] {
        assert_refused(
            pegged("LIMIT", "PRIMARY_PEG", Some(time_in_force)),
            &["PRIMARY_PEG on LIMIT requires GTC"],
        );
    }
}

/// The order pages cap the offset at 100 price levels, and the pegged orders page counts
/// it "deeper into the order book":
/// <https://developers.binance.com/en/docs/products/spot/rest-api>,
/// <https://developers.binance.com/en/docs/products/spot/web-socket-api>.
#[test]
fn a_peg_offset_is_at_most_a_hundred_levels_deeper_into_the_book() {
    for terms in [
        pegged("LIMIT", "PRIMARY_PEG", Some("GTC")),
        pegged("LIMIT_MAKER", "PRIMARY_PEG", None),
        pegged("STOP_LOSS_LIMIT", "MARKET_PEG", Some("IOC")),
        pegged("TAKE_PROFIT_LIMIT", "PRIMARY_PEG", Some("GTC")),
    ] {
        let levels = |offset| Pegged {
            offset: Some(offset),
            ..terms
        };
        // No page rules out 0, the best level itself, so that stays the venue's answer.
        for allowed in [0, 1, 100] {
            assert_accepted(levels(allowed));
        }
        for refused in [i64::MIN, -1, 101, i64::MAX] {
            // Requests whose own page states the maximum refuse it as an integer range.
            assert_refused(
                levels(refused),
                &["peg offset price levels", "integer range"],
            );
        }
    }
}

/// The offset counts from the peg, and its fields are "Only for pegged orders":
/// <https://developers.binance.com/en/docs/products/spot/rest-api>. An order that carries
/// its own price and an offset has lost its peg, so it is not sent at that price.
#[test]
fn a_peg_offset_without_a_peg_is_refused_by_every_request_and_leg() {
    for terms in [
        pegged("LIMIT", "PRIMARY_PEG", Some("GTC")),
        pegged("LIMIT_MAKER", "PRIMARY_PEG", None),
        pegged("STOP_LOSS_LIMIT", "PRIMARY_PEG", Some("GTC")),
        pegged("TAKE_PROFIT_LIMIT", "PRIMARY_PEG", Some("GTC")),
    ] {
        let unpegged = Pegged { peg: None, ..terms };
        assert_accepted(unpegged);
        assert_refused(
            Pegged {
                offset: Some(1),
                ..unpegged
            },
            &["peg offset needs pegPriceType"],
        );
    }
}

/// What each request of one transport answers when it is sent with a `LIMIT_MAKER` pegged
/// to the opposite side. The setters return the request itself, so a caller can send one
/// that was never built, and only the send can refuse it.
macro_rules! send_unbuilt {
    ($client:ident [$($id:expr)?], $requests:ident, $place:ident $new:ident,
        $place_oco:ident $oco:ident, $place_oto:ident $oto:ident,
        $place_otoco:ident $otoco:ident, $place_opo:ident $opo:ident,
        $place_opoco:ident $opoco:ident) => {{
        use spot::$requests::{
            OrderCancelReplace, OrderTest, $new, $oco, $opo, $opoco, $oto, $otoco,
        };
        macro_rules! send {
            ($send:ident, $request:expr) => {
                $client.$send(&$request, $($id,)? deadline()).await.err()
            };
        }
        macro_rules! ruled_out {
            ($request:expr) => {
                $request.type_value("LIMIT_MAKER").peg_price_type("MARKET_PEG")
            };
        }
        let oco = unpegged!(oco!($oco, "SELL"), "SELL", below)
            .above_type("LIMIT_MAKER")
            .above_peg_price_type("MARKET_PEG");
        let oto = one_pending!($oto).pending_quantity(Decimal::ONE);
        let otoco = unpegged_pair!(two_pending!($otoco, "SELL")).pending_quantity(Decimal::ONE);
        let opo = one_pending!($opo);
        let opoco = unpegged_pair!(two_pending!($opoco, "SELL"));
        [
            ("new order", send!($place, ruled_out!(single!($new)))),
            ("order test", send!(order_test, ruled_out!(single!(OrderTest)))),
            ("cancel-replace",
                send!(order_cancel_replace, ruled_out!(replacement!(OrderCancelReplace)))),
            ("OCO", send!($place_oco, oco)),
            ("OTO", send!($place_oto, oto.working_peg_price_type("MARKET_PEG"))),
            ("OTOCO", send!($place_otoco, otoco.working_peg_price_type("MARKET_PEG"))),
            ("OPO", send!($place_opo, opo.working_peg_price_type("MARKET_PEG"))),
            ("OPOCO", send!($place_opoco, opoco.working_peg_price_type("MARKET_PEG"))),
        ]
    }};
}

fn assert_refused_at_send(answers: [(&str, Option<Error>); 8]) {
    for (request, error) in answers {
        assert!(
            matches!(
                error,
                Some(Error::Validation("LIMIT_MAKER allows only PRIMARY_PEG"))
            ),
            "{request}: {error:?}"
        );
    }
}

fn config() -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

#[tokio::test]
async fn a_ruled_out_peg_reaches_no_rest_connection() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let client = spot::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    assert_refused_at_send(send_unbuilt!(
        client [], rest_requests, new_order NewOrder, order_list_oco OrderListOco,
        order_list_oto OrderListOto, order_list_otoco OrderListOtoco,
        order_list_opo OrderListOpo, order_list_opoco OrderListOpoco
    ));
    assert_eq!(fixture.connections_accepted(), 0);
}

/// The socket is open and carries an allowed peg, so the peer would have read a ruled-out
/// one.
#[tokio::test]
async fn a_ruled_out_peg_is_never_written_to_an_open_websocket() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut peer) = ServerBuilder::new().accept(stream).await.unwrap();
        let mut read = Vec::new();
        while let Some(message) = peer.next().await {
            let message = message.unwrap();
            if message.is_close() {
                peer.flush().await.unwrap();
                break;
            }
            let request: Value = serde_json::from_slice(message.as_payload()).unwrap();
            let answer = json!({"id": request["id"], "status": 200, "result": {}});
            peer.send(Message::text(answer.to_string())).await.unwrap();
            read.push((request["method"].clone(), request["id"].clone()));
        }
        read
    });
    let (client, _events, driver) = spot::WsClient::connect(config().websocket_url(&url).unwrap())
        .await
        .unwrap();
    let driver = tokio::spawn(driver.run());
    assert_refused_at_send(send_unbuilt!(
        client [RequestId::new("ruled-out").unwrap()], ws_requests, order_place OrderPlace,
        order_list_place_oco OrderListPlaceOco, order_list_place_oto OrderListPlaceOto,
        order_list_place_otoco OrderListPlaceOtoco, order_list_place_opo OrderListPlaceOpo,
        order_list_place_opoco OrderListPlaceOpoco
    ));
    let allowed = {
        use spot::ws_requests::OrderTest;
        single!(OrderTest)
            .type_value("LIMIT_MAKER")
            .peg_price_type("PRIMARY_PEG")
    };
    client
        .order_test(&allowed, RequestId::new("allowed").unwrap(), deadline())
        .await
        .unwrap();
    client.close().await.unwrap();
    driver.await.unwrap().unwrap();
    assert_eq!(
        peer.await.unwrap(),
        [(json!("order.test"), json!("allowed"))]
    );
}

type FixFields = Vec<(&'static str, fix::Value)>;

fn code(value: &str) -> fix::Value {
    fix::Value::Code(value.into())
}

fn fix_id(text: &str) -> fix::Value {
    fix::Value::ClientId(fix::ClientId::new(text).unwrap())
}

/// A FIX order of one BTC with these coded fields.
fn fix_order(terms: &[(&'static str, &str)]) -> FixFields {
    let mut fields: FixFields = vec![
        ("ClOrdID", fix_id("new")),
        (
            "Symbol",
            fix::Value::Symbol(Symbol::new("BTCUSDT").unwrap()),
        ),
        ("Side", code("1")),
        ("OrderQty", fix::Value::Quantity(Decimal::ONE)),
    ];
    fields.extend(terms.iter().map(|(name, value)| (*name, code(value))));
    fields
}

/// The same order with the trigger that makes it a stop order.
fn fix_stop_order(terms: &[(&'static str, &str)]) -> FixFields {
    let mut fields = fix_order(terms);
    fields.extend([
        ("TriggerType", code("4")),
        ("TriggerAction", code("1")),
        ("TriggerPriceType", code("2")),
        ("TriggerPriceDirection", code("U")),
        ("TriggerPrice", fix::Value::Price(Decimal::from(40))),
    ]);
    fields
}

fn fix_refusal(kind: fix::RequestKind, fields: FixFields) -> Option<Error> {
    fields
        .into_iter()
        .fold(
            fix::Request::builder(fix::Role::OrderEntry, kind),
            |request, (name, value)| request.field(name, value).unwrap(),
        )
        .build()
        .err()
}

/// The reason of a refusal, and the tag of the field if it names one.
fn fix_reason(error: Option<&Error>) -> Option<String> {
    match error? {
        Error::Validation(reason) => Some((*reason).into()),
        Error::FixField { tag, reason } => Some(format!("{reason} {tag}")),
        _ => None,
    }
}

/// What each FIX order message refuses about the order: alone, as a replacement, and as
/// the pending and the working order of a list.
fn fix_refusals(order: &FixFields) -> [Option<Error>; 4] {
    use fix::{Fields, RequestKind, Role, Value};
    let replacement = [
        ("CancelClOrdID", fix_id("cancel")),
        ("OrigClOrdID", fix_id("old")),
        ("OrderCancelRequestAndNewOrderSingleMode", code("1")),
    ];
    let leg = |fields: FixFields| {
        fields
            .into_iter()
            .fold(Fields::new(Role::OrderEntry), |leg, (name, value)| {
                leg.with(name, value).unwrap()
            })
    };
    let list = |legs: [FixFields; 2]| {
        vec![
            ("ClListID", fix_id("list")),
            ("ContingencyType", code("2")),
            ("NoOrders", Value::Group(legs.map(leg).into())),
        ]
    };
    let mut limit = fix_order(&[("OrdType", "2"), GTC]);
    limit[0].1 = fix_id("other");
    limit.push(("Price", fix::Value::Price(Decimal::from(40))));
    [
        fix_refusal(RequestKind::NewOrderSingle, order.clone()),
        fix_refusal(
            RequestKind::CancelReplace,
            order.iter().cloned().chain(replacement).collect(),
        ),
        fix_refusal(
            RequestKind::NewOrderList,
            list([limit.clone(), order.clone()]),
        ),
        fix_refusal(RequestKind::NewOrderList, list([order.clone(), limit])),
    ]
}

const FIXED: (&str, &str) = ("PegMoveType", "1");
const PEGGED: (&str, &str) = ("OrdType", "P");
const MARKET_PEG: (&str, &str) = ("PegPriceType", "4");
const PRIMARY_PEG: (&str, &str) = ("PegPriceType", "5");
const POST_ONLY: (&str, &str) = ("ExecInst", "6");
const GTC: (&str, &str) = ("TimeInForce", "1");
const IOC: (&str, &str) = ("TimeInForce", "3");

/// FIX marks a pegged order with `OrdType (40)` `P`, a `LIMIT_MAKER` with `ExecInst (18)`
/// `6` and a stop order with its trigger:
/// <https://developers.binance.com/en/docs/products/spot/fix-api>.
///
/// Only the price of a pegged order comes from the book, so the other fields that page
/// requires of a limit or stop-limit order, `TimeInForce (59)` and the trigger, stay
/// required.
#[test]
fn every_fix_order_message_applies_the_same_peg_rules() {
    const UNTIMED: &str = "missing conditional FIX field 59";
    const UNTYPED: &str = "missing conditional FIX field 1100";
    const INACTIVE: &str = "missing conditional FIX field 1101";
    const UNWATCHED: &str = "missing conditional FIX field 1107";
    const UNDIRECTED: &str = "missing conditional FIX field 1109";
    const NO_ACTIVATION: &str = "FIX trigger price or trailing delta required";
    let stop_limit = fix_stop_order(&[PEGGED, FIXED, PRIMARY_PEG, IOC]);
    let until_canceled = fix_stop_order(&[PEGGED, FIXED, PRIMARY_PEG, GTC]);
    let pegged_with = |name, value| fix_order(&[PEGGED, FIXED, PRIMARY_PEG, GTC, (name, value)]);
    let without = |order: &FixFields, missing: &str| -> FixFields {
        let fields = order.iter().filter(|(name, _)| *name != missing);
        fields.cloned().collect()
    };
    let mut trailing_stop_limit = without(
        &without(&stop_limit, "TriggerPrice"),
        "TriggerPriceDirection",
    );
    trailing_stop_limit.push(("TriggerTrailingDeltaBips", fix::Value::Integer(100)));
    for allowed in [
        fix_order(&[PEGGED, FIXED, PRIMARY_PEG, GTC]),
        fix_order(&[PEGGED, FIXED, MARKET_PEG, IOC]),
        fix_order(&[PEGGED, FIXED, PRIMARY_PEG, POST_ONLY]),
    ] {
        for error in fix_refusals(&allowed) {
            assert!(error.is_none(), "{allowed:?}: {error:?}");
        }
    }
    // Only a limit order can be the working order of a list.
    for allowed in [stop_limit.clone(), trailing_stop_limit] {
        let [alone, replacement, pending, working] = fix_refusals(&allowed);
        for error in [alone, replacement, pending] {
            assert!(error.is_none(), "{allowed:?}: {error:?}");
        }
        assert!(
            matches!(
                working,
                Some(Error::Validation(
                    "the working order of a FIX list is LIMIT or LIMIT_MAKER"
                ))
            ),
            "{allowed:?}: {working:?}"
        );
    }
    for (refused, reason) in [
        (
            fix_order(&[("OrdType", "1"), FIXED, MARKET_PEG]),
            "FIX market and stop orders cannot be pegged",
        ),
        (
            fix_stop_order(&[("OrdType", "3"), FIXED, MARKET_PEG]),
            "FIX market and stop orders cannot be pegged",
        ),
        (
            fix_order(&[PEGGED, FIXED, MARKET_PEG, POST_ONLY]),
            "FIX post-only order allows only PRIMARY_PEG",
        ),
        (
            fix_order(&[PEGGED, FIXED, PRIMARY_PEG, IOC]),
            "FIX PRIMARY_PEG on a limit order requires GTC",
        ),
        (fix_order(&[PEGGED, FIXED, PRIMARY_PEG]), UNTIMED),
        (fix_order(&[PEGGED, FIXED, MARKET_PEG]), UNTIMED),
        (fix_stop_order(&[PEGGED, FIXED, PRIMARY_PEG]), UNTIMED),
        (without(&stop_limit, "TriggerType"), UNTYPED),
        (without(&stop_limit, "TriggerAction"), INACTIVE),
        (without(&stop_limit, "TriggerPriceType"), UNWATCHED),
        (without(&stop_limit, "TriggerPriceDirection"), UNDIRECTED),
        (without(&stop_limit, "TriggerPrice"), NO_ACTIVATION),
        (without(&until_canceled, "TriggerPrice"), NO_ACTIVATION),
        // Each trigger field alone still says that the order waits for a trigger.
        (pegged_with("TriggerType", "4"), NO_ACTIVATION),
        (pegged_with("TriggerAction", "1"), NO_ACTIVATION),
        (pegged_with("TriggerPriceType", "2"), NO_ACTIVATION),
        (pegged_with("TriggerPriceDirection", "U"), NO_ACTIVATION),
    ] {
        for error in fix_refusals(&refused) {
            let found = fix_reason(error.as_ref());
            assert_eq!(found.as_deref(), Some(reason), "{refused:?}: {error:?}");
        }
    }
}

/// An order of one BTC with these coded fields and these numbers.
fn fix_priced(
    order: FixFields,
    price: Option<i64>,
    offset_type: Option<&str>,
    offset: Option<i64>,
) -> FixFields {
    let price = price.map(|price| ("Price", fix::Value::Price(Decimal::from(price))));
    let offset_type = offset_type.map(|kind| ("PegOffsetType", code(kind)));
    let offset = offset.map(|levels| ("PegOffsetValue", fix::Value::Decimal(levels.into())));
    let extra = [price, offset_type, offset].into_iter().flatten();
    order.into_iter().chain(extra).collect()
}

/// The two offset fields go together and count from `PegPriceType (1094)`, as they do on
/// REST and the WebSocket API. Only `OrdType (40)` `P` makes a FIX order pegged, and that
/// needs `PegMoveType (835)`:
/// <https://developers.binance.com/en/docs/products/spot/faqs/pegged_orders>,
/// <https://developers.binance.com/en/docs/products/spot/fix-api>.
#[test]
fn a_fix_order_with_half_of_its_peg_is_refused_by_every_order_message() {
    const TIER: Option<&str> = Some("3");
    const LIMIT: (&str, &str) = ("OrdType", "2");
    const NO_OFFSET_VALUE: &str = "FIX peg offset pair 211";
    const NO_OFFSET_TYPE: &str = "FIX peg offset pair 836";
    const UNPEGGED: &str = "FIX peg offset needs PegPriceType 1094";
    const NOT_PEGGED_TYPE: &str = "FIX PegPriceType needs the pegged order type";
    const MOVE_ONLY: &str = "FIX PegMoveType needs PegPriceType 1094";
    let pegged = || fix_order(&[PEGGED, FIXED, PRIMARY_PEG, GTC]);
    let limit = || fix_order(&[LIMIT, GTC]);
    let market = || fix_order(&[("OrdType", "1")]);
    let stop_limit = |terms: &[(&'static str, &str)]| {
        let terms: Vec<_> = [("OrdType", "4"), GTC]
            .iter()
            .chain(terms)
            .copied()
            .collect();
        fix_stop_order(&terms)
    };
    // The FIX page states no limit for the offset, so its value is the venue's to judge.
    for levels in [-3, 0, 5, 101] {
        for error in fix_refusals(&fix_priced(pegged(), None, TIER, Some(levels))) {
            assert!(error.is_none(), "{levels}: {error:?}");
        }
    }
    for (refused, reason) in [
        (fix_priced(pegged(), None, None, Some(5)), NO_OFFSET_TYPE),
        (fix_priced(pegged(), None, TIER, None), NO_OFFSET_VALUE),
        (fix_priced(limit(), Some(50), None, Some(5)), NO_OFFSET_TYPE),
        (fix_priced(limit(), Some(50), TIER, None), NO_OFFSET_VALUE),
        (fix_priced(limit(), Some(50), TIER, Some(5)), UNPEGGED),
        (fix_priced(market(), None, TIER, Some(5)), UNPEGGED),
        (
            fix_priced(stop_limit(&[]), Some(50), TIER, Some(5)),
            UNPEGGED,
        ),
        (
            fix_priced(fix_order(&[LIMIT, GTC, PRIMARY_PEG]), Some(50), None, None),
            NOT_PEGGED_TYPE,
        ),
        (
            fix_priced(
                fix_order(&[LIMIT, GTC, FIXED, PRIMARY_PEG]),
                Some(50),
                TIER,
                Some(5),
            ),
            NOT_PEGGED_TYPE,
        ),
        (
            fix_priced(stop_limit(&[FIXED, MARKET_PEG]), Some(50), None, None),
            NOT_PEGGED_TYPE,
        ),
        (
            fix_priced(fix_order(&[LIMIT, GTC, FIXED]), Some(50), None, None),
            MOVE_ONLY,
        ),
        (fix_order(&[("OrdType", "1"), FIXED]), MOVE_ONLY),
        (
            fix_order(&[PEGGED, PRIMARY_PEG, GTC]),
            "missing conditional FIX field 835",
        ),
        (
            fix_order(&[PEGGED, FIXED, GTC]),
            "missing conditional FIX field 1094",
        ),
    ] {
        for error in fix_refusals(&refused) {
            let found = fix_reason(error.as_ref());
            assert_eq!(found.as_deref(), Some(reason), "{refused:?}: {error:?}");
        }
    }
}

/// A pegged order with a trigger is a stop-limit order: it states its time in force, takes
/// either peg, and cannot be post-only, which only a `LIMIT_MAKER` is.
#[test]
fn a_triggered_fix_peg_is_a_stop_limit_order() {
    for peg in [PRIMARY_PEG, MARKET_PEG] {
        let untimed = fix_stop_order(&[PEGGED, FIXED, peg]);
        for error in fix_refusals(&untimed) {
            assert!(
                matches!(
                    error,
                    Some(Error::FixField {
                        tag: 59,
                        reason: "missing conditional FIX field"
                    })
                ),
                "{untimed:?}: {error:?}"
            );
        }
        for time_in_force in [GTC, IOC] {
            let timed = fix_stop_order(&[PEGGED, FIXED, peg, time_in_force]);
            // Only a limit order can be the working order of a list, the last of the four.
            for error in &fix_refusals(&timed)[..3] {
                assert!(error.is_none(), "{timed:?}: {error:?}");
            }
            let post_only = fix_stop_order(&[PEGGED, FIXED, peg, POST_ONLY, time_in_force]);
            for error in fix_refusals(&post_only) {
                assert!(
                    matches!(
                        error,
                        Some(Error::Validation(
                            "FIX ExecInst 6 needs a limit order without a trigger"
                        ))
                    ),
                    "{post_only:?}: {error:?}"
                );
            }
        }
    }
}

/// "Currently, Smart Order Routing (SOR) does not support pegged orders." The REST and
/// WebSocket SOR requests have no peg setter; a single FIX order can ask for both.
#[test]
fn a_fix_order_cannot_be_pegged_and_smart_routed() {
    let routed = |sor| {
        let mut order = fix_order(&[PEGGED, FIXED, PRIMARY_PEG, GTC]);
        order.push(("SOR", fix::Value::Boolean(sor)));
        fix_refusal(fix::RequestKind::NewOrderSingle, order)
    };
    assert!(routed(false).is_none());
    assert!(matches!(
        routed(true),
        Some(Error::Validation("FIX SOR does not support pegged orders"))
    ));
}
