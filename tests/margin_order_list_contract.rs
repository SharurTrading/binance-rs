// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A Margin order whose fields do not fit its type, and a list whose orders do not fit together,
//! are refused before sending where a Margin page rules them out, and only there. "Order types",
//! "Order lists" and "Iceberg orders" in `docs/margin-coverage.md` name the pages.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared fixture helpers")]
mod support;
use binance_client::{Credentials, Decimal, Error, Outcome, Symbol, margin};
use margin::rest_requests::{
    MarginAccountNewOco, MarginAccountNewOrder, MarginAccountNewOto, MarginAccountNewOtoco,
};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

const SIDES: [&str; 2] = ["BUY", "SELL"];
const PAIR_TYPES: [&str; 3] = ["LIMIT_MAKER", "STOP_LOSS", "STOP_LOSS_LIMIT"];
const ICEBERG: &str = "Margin iceberg requires GTC";
const AT_MARKET: &str = "a Margin order that executes at market cannot be an iceberg";
const NO_TRIGGER: &str = "a Margin trigger needs a stop-loss or take-profit type";
const WAITING: [&str; 4] = [
    "STOP_LOSS",
    "STOP_LOSS_LIMIT",
    "TAKE_PROFIT",
    "TAKE_PROFIT_LIMIT",
];

fn id(value: &str) -> margin::ClientOrderId {
    margin::ClientOrderId::new(value).unwrap()
}

fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}

fn opposite(side: &str) -> &'static str {
    if side == "BUY" { "SELL" } else { "BUY" }
}

/// The prices of the limit leg and the stop leg of a pair on this side.
fn prices(side: &str) -> (Decimal, Decimal) {
    if side == "BUY" {
        (Decimal::from(90), Decimal::from(120))
    } else {
        (Decimal::from(120), Decimal::from(90))
    }
}

fn refusal<T>(built: Result<T, Error>) -> Option<&'static str> {
    match built {
        Ok(_) => None,
        Err(Error::Validation(message)) => Some(message),
        Err(other) => panic!("{other:?}"),
    }
}

fn oco(side: &str) -> MarginAccountNewOco {
    let (limit, stop) = prices(side);
    MarginAccountNewOco::new()
        .symbol(symbol())
        .side(side)
        .quantity(Decimal::ONE)
        .price(limit)
        .stop_price(stop)
        .list_client_order_id(id("list"))
        .limit_client_order_id(id("limit"))
        .stop_client_order_id(id("stop"))
}

/// A list of two whose pending order is sent at market.
fn oto(pending_side: &str) -> MarginAccountNewOto {
    MarginAccountNewOto::new()
        .symbol(symbol())
        .working_type("LIMIT")
        .working_side(opposite(pending_side))
        .working_price(Decimal::from(100))
        .working_quantity(Decimal::ONE)
        .working_time_in_force("GTC")
        .pending_type("MARKET")
        .pending_side(pending_side)
        .pending_quantity(Decimal::ONE)
        .list_client_order_id(id("list"))
        .working_client_order_id(id("working"))
        .pending_client_order_id(id("pending"))
}

/// A list of three without its pending types and prices.
fn triggering(pending_side: &str) -> MarginAccountNewOtoco {
    MarginAccountNewOtoco::new()
        .symbol(symbol())
        .working_type("LIMIT")
        .working_side(opposite(pending_side))
        .working_price(Decimal::from(100))
        .working_quantity(Decimal::ONE)
        .working_time_in_force("GTC")
        .pending_side(pending_side)
        .pending_quantity(Decimal::ONE)
        .list_client_order_id(id("list"))
        .working_client_order_id(id("working"))
        .pending_above_client_order_id(id("above"))
        .pending_below_client_order_id(id("below"))
}

fn above(list: MarginAccountNewOtoco, side: &str, kind: &str) -> MarginAccountNewOtoco {
    let (limit, stop) = prices(side);
    let list = list.pending_above_type(kind);
    match kind {
        "LIMIT_MAKER" => list.pending_above_price(limit),
        "STOP_LOSS" => list.pending_above_stop_price(stop),
        _ => list
            .pending_above_stop_price(stop)
            .pending_above_price(stop)
            .pending_above_time_in_force("GTC"),
    }
}

fn below(list: MarginAccountNewOtoco, side: &str, kind: &str) -> MarginAccountNewOtoco {
    let (limit, stop) = prices(side);
    let list = list.pending_below_type(kind);
    match kind {
        "LIMIT_MAKER" => list.pending_below_price(limit),
        "STOP_LOSS" => list.pending_below_stop_price(stop),
        _ => list
            .pending_below_stop_price(stop)
            .pending_below_price(stop)
            .pending_below_time_in_force("GTC"),
    }
}

/// A list of three that no Margin page rules out.
fn otoco(pending_side: &str) -> MarginAccountNewOtoco {
    let (type_above, type_below) = if pending_side == "BUY" {
        ("STOP_LOSS", "LIMIT_MAKER")
    } else {
        ("LIMIT_MAKER", "STOP_LOSS")
    };
    let list = above(triggering(pending_side), pending_side, type_above);
    below(list, pending_side, type_below)
}

#[test]
fn a_pair_holds_one_limit_maker_and_one_stop_loss_each_where_its_side_puts_it() {
    for side in SIDES {
        for type_above in PAIR_TYPES {
            for type_below in PAIR_TYPES {
                let expected = match (
                    side,
                    type_above == "LIMIT_MAKER",
                    type_below == "LIMIT_MAKER",
                ) {
                    (_, true, true) => Some("a Margin pair needs a stop-loss leg"),
                    (_, false, false) => Some("a Margin pair needs a LIMIT_MAKER leg"),
                    ("BUY", true, false) => {
                        Some("the LIMIT_MAKER leg of a Margin buy pair must be below")
                    }
                    ("SELL", false, true) => {
                        Some("the LIMIT_MAKER leg of a Margin sell pair must be above")
                    }
                    _ => None,
                };
                let list = above(triggering(side), side, type_above);
                let list = below(list, side, type_below);
                assert_eq!(
                    refusal(list.build()),
                    expected,
                    "{side} {type_above} above {type_below}"
                );
            }
        }
    }
}

#[test]
fn a_pair_that_leaves_out_its_type_below_is_checked_by_the_type_above() {
    for (side, kind, expected) in [
        ("BUY", "STOP_LOSS", None),
        ("BUY", "STOP_LOSS_LIMIT", None),
        ("SELL", "LIMIT_MAKER", None),
        (
            "BUY",
            "LIMIT_MAKER",
            Some("the LIMIT_MAKER leg of a Margin buy pair must be below"),
        ),
        (
            "SELL",
            "STOP_LOSS",
            Some("the LIMIT_MAKER leg of a Margin sell pair must be above"),
        ),
    ] {
        let list = above(triggering(side), side, kind);
        assert_eq!(refusal(list.build()), expected, "{side} {kind}");
    }
}

/// The type above leaves one half of the pair, so some fields fit no type below.
#[test]
fn a_type_below_that_is_left_out_allows_no_field_that_its_half_of_the_pair_rules_out() {
    for kind in ["STOP_LOSS", "STOP_LOSS_LIMIT"] {
        let maker = || above(triggering("BUY"), "BUY", kind).pending_below_price(Decimal::from(80));
        assert_eq!(refusal(maker().build()), None, "{kind}");
        for (field, list) in [
            (
                "stopPrice",
                maker().pending_below_stop_price(Decimal::from(85)),
            ),
            (
                "trailingDelta",
                maker().pending_below_trailing_delta(Decimal::from(100)),
            ),
        ] {
            assert_eq!(refusal(list.build()), Some(NO_TRIGGER), "{kind} {field}");
        }
        let iceberg = maker()
            .pending_below_iceberg_qty(Decimal::new(1, 1))
            .pending_below_time_in_force("GTC");
        assert_eq!(refusal(iceberg.build()), None, "{kind}");
    }
    let stop = above(triggering("SELL"), "SELL", "LIMIT_MAKER")
        .pending_below_stop_price(Decimal::from(90));
    assert_eq!(refusal(stop.clone().build()), None);
    let trailing = stop
        .clone()
        .pending_below_price(Decimal::from(89))
        .pending_below_trailing_delta(Decimal::from(100));
    assert_eq!(refusal(trailing.build()), None);
    // Only a STOP_LOSS_LIMIT can be an iceberg, and it states a price.
    let iceberg = stop
        .pending_below_iceberg_qty(Decimal::new(1, 1))
        .pending_below_time_in_force("GTC");
    assert_eq!(refusal(iceberg.clone().build()), Some(AT_MARKET));
    let limit = iceberg.pending_below_price(Decimal::from(89));
    assert_eq!(refusal(limit.build()), None);
}

#[test]
fn a_pair_takes_no_take_profit_order() {
    for kind in ["TAKE_PROFIT", "TAKE_PROFIT_LIMIT"] {
        for side in SIDES {
            let list = otoco(side).pending_above_type(kind);
            assert!(list.build().is_err(), "{side} {kind} above");
            let list = otoco(side).pending_below_type(kind);
            assert!(list.build().is_err(), "{side} {kind} below");
        }
    }
}

#[test]
fn the_pending_orders_of_a_list_take_the_side_opposite_to_its_working_order() {
    const REFUSED: &str = "Margin pendingSide must be the opposite of workingSide";
    for working in SIDES {
        for pending in SIDES {
            let expected = (working == pending).then_some(REFUSED);
            assert_eq!(
                refusal(oto(pending).working_side(working).build()),
                expected,
                "OTO {working} {pending}"
            );
            assert_eq!(
                refusal(otoco(pending).working_side(working).build()),
                expected,
                "OTOCO {working} {pending}"
            );
        }
    }
}

#[test]
fn the_pending_orders_of_a_list_take_the_quantity_of_its_working_order() {
    let refused = Some("Margin pendingQuantity must equal workingQuantity");
    for (quantity, expected) in [
        (Decimal::ONE, None),
        (Decimal::new(100, 2), None),
        (Decimal::new(99, 2), refused),
        (Decimal::from(2), refused),
    ] {
        assert_eq!(
            refusal(oto("SELL").pending_quantity(quantity).build()),
            expected,
            "OTO {quantity}"
        );
        assert_eq!(
            refusal(otoco("SELL").pending_quantity(quantity).build()),
            expected,
            "OTOCO {quantity}"
        );
    }
}

#[test]
fn the_limit_price_of_a_pair_is_above_its_stop_price_to_sell_and_below_it_to_buy() {
    const BUY: &str = "the limit price of a Margin buy pair must be below its stop price";
    const SELL: &str = "the limit price of a Margin sell pair must be above its stop price";
    let (low, high) = (Decimal::from(90), Decimal::from(120));
    for (limit, stop) in [(low, high), (high, low), (low, low)] {
        let buy = (limit >= stop).then_some(BUY);
        let sell = (limit <= stop).then_some(SELL);
        for (side, expected) in [("BUY", buy), ("SELL", sell)] {
            let pair = oco(side).price(limit).stop_price(stop);
            assert_eq!(
                refusal(pair.clone().build()),
                expected,
                "OCO {side} {limit}"
            );
            // The price a triggered stop-loss order then asks for is no part of the rule.
            for stop_limit in [low, high] {
                let pair = pair
                    .clone()
                    .stop_limit_price(stop_limit)
                    .stop_limit_time_in_force("GTC");
                assert_eq!(refusal(pair.build()), expected, "OCO {side} {limit}");
            }
        }
        let list = otoco("BUY")
            .pending_above_stop_price(stop)
            .pending_below_price(limit);
        assert_eq!(refusal(list.build()), buy, "OTOCO BUY {limit} {stop}");
        let list = otoco("SELL")
            .pending_above_price(limit)
            .pending_below_stop_price(stop);
        assert_eq!(refusal(list.build()), sell, "OTOCO SELL {limit} {stop}");
    }
}

#[test]
fn a_trailing_stop_without_a_stop_price_leaves_the_prices_of_its_pair_to_the_venue() {
    let list = above(triggering("SELL"), "SELL", "LIMIT_MAKER")
        .pending_below_type("STOP_LOSS")
        .pending_below_price(Decimal::from(500))
        .pending_below_trailing_delta(Decimal::from(100));
    assert_eq!(refusal(list.build()), None);
    let list = below(triggering("BUY"), "BUY", "LIMIT_MAKER")
        .pending_above_type("STOP_LOSS")
        .pending_above_price(Decimal::from(5))
        .pending_above_trailing_delta(Decimal::from(100));
    assert_eq!(refusal(list.build()), None);
}

#[test]
fn the_stop_limit_price_of_an_oco_and_its_time_in_force_are_stated_together() {
    let refused = Some("Margin stop limit price/timeInForce pair");
    for side in SIDES {
        let price = oco(side).stop_limit_price(Decimal::from(100));
        assert_eq!(refusal(price.clone().build()), refused, "{side} price");
        for stated in ["GTC", "IOC", "FOK"] {
            let alone = oco(side).stop_limit_time_in_force(stated);
            assert_eq!(refusal(alone.build()), refused, "{side} {stated}");
            let both = price.clone().stop_limit_time_in_force(stated);
            assert_eq!(refusal(both.build()), None, "{side} both {stated}");
        }
    }
}

#[test]
fn a_pending_order_with_a_trailing_delta_has_to_state_its_price() {
    let refused = Some("required Margin parameter");
    let delta = Decimal::from(100);
    let price = Decimal::from(95);
    for kind in ["STOP_LOSS", "TAKE_PROFIT"] {
        // A stop price beside the trailing delta does not stand in for the price.
        let trailing = oto("SELL").pending_type(kind).pending_trailing_delta(delta);
        for list in [trailing.clone(), trailing.pending_stop_price(price)] {
            assert_eq!(refusal(list.clone().build()), refused, "OTO {kind}");
            assert_eq!(refusal(list.pending_price(price).build()), None, "{kind}");
        }
    }
    let leg_above = otoco("BUY").pending_above_trailing_delta(delta);
    assert_eq!(refusal(leg_above.clone().build()), refused);
    assert_eq!(refusal(leg_above.pending_above_price(price).build()), None);
    let leg_below = otoco("SELL").pending_below_trailing_delta(delta);
    assert_eq!(refusal(leg_below.clone().build()), refused);
    assert_eq!(refusal(leg_below.pending_below_price(price).build()), None);
}

/// The example requests give every price and quantity as 1.0 and break the rules of their own
/// pages. Each is refused as printed and accepted once it follows them.
#[test]
fn the_example_request_of_each_list_page_is_accepted_once_it_follows_the_rules() {
    let one = Decimal::new(10, 1);
    let printed = oco("BUY").quantity(one).price(one).stop_price(one);
    assert_eq!(
        refusal(printed.clone().build()),
        Some("the limit price of a Margin buy pair must be below its stop price")
    );
    assert_eq!(refusal(printed.stop_price(Decimal::TWO).build()), None);

    let printed = MarginAccountNewOto::new()
        .symbol(symbol())
        .working_type("LIMIT")
        .working_side("SELL")
        .working_price(one)
        .working_quantity(one)
        .working_iceberg_qty(one)
        .pending_type("LIMIT")
        .pending_side("BUY")
        .pending_quantity(one)
        .list_client_order_id(id("list"))
        .working_client_order_id(id("working"))
        .pending_client_order_id(id("pending"));
    assert_eq!(
        refusal(printed.clone().build()),
        Some("required Margin parameter")
    );
    let completed = printed
        .working_time_in_force("GTC")
        .pending_price(one)
        .pending_time_in_force("GTC");
    assert_eq!(refusal(completed.build()), None);

    let printed = MarginAccountNewOtoco::new()
        .symbol(symbol())
        .working_type("LIMIT")
        .working_side("SELL")
        .working_price(one)
        .working_quantity(one)
        .pending_side("BUY")
        .pending_quantity(one)
        .pending_above_type("LIMIT_MAKER")
        .list_client_order_id(id("list"))
        .working_client_order_id(id("working"))
        .pending_above_client_order_id(id("above"))
        .pending_below_client_order_id(id("below"));
    assert_eq!(
        refusal(printed.clone().build()),
        Some("required Margin parameter")
    );
    let completed = printed
        .working_time_in_force("GTC")
        .pending_above_price(one);
    assert_eq!(
        refusal(completed.clone().build()),
        Some("the LIMIT_MAKER leg of a Margin buy pair must be below")
    );
    let exchanged = completed
        .pending_above_type("STOP_LOSS")
        .pending_above_stop_price(Decimal::TWO)
        .pending_below_type("LIMIT_MAKER")
        .pending_below_price(one);
    assert_eq!(refusal(exchanged.build()), None);
}

/// The orders behind the example replies. A reply shows one order of its list, so the rest of
/// the list is filled in by the rules.
#[test]
fn the_orders_in_the_example_reply_of_each_list_page_are_accepted() {
    let stop_loss = oco("BUY")
        .symbol(Symbol::new("LTCBTC").unwrap())
        .quantity(Decimal::new(624_363, 6))
        .price(Decimal::new(9, 1))
        .stop_price(Decimal::new(960_664, 6));
    assert_eq!(refusal(stop_loss.build()), None);

    let working = oto("BUY")
        .working_price(Decimal::new(80_000, 0))
        .working_quantity(Decimal::new(2, 2))
        .pending_quantity(Decimal::new(2, 2));
    assert_eq!(refusal(working.build()), None);

    let working = otoco("SELL")
        .symbol(Symbol::new("BNBUSDT").unwrap())
        .working_price(Decimal::new(300, 0))
        .pending_above_price(Decimal::new(310, 0))
        .pending_below_stop_price(Decimal::new(299, 0));
    assert_eq!(refusal(working.build()), None);
}

/// A single order with the price, trigger and time in force its type has to state.
fn single(kind: &str) -> MarginAccountNewOrder {
    let price = Decimal::from(100);
    let order = MarginAccountNewOrder::new()
        .symbol(symbol())
        .side("SELL")
        .type_value(kind)
        .quantity(Decimal::ONE)
        .new_client_order_id(id("new"));
    match kind {
        "MARKET" => order,
        "LIMIT" => order.price(price).time_in_force("GTC"),
        "LIMIT_MAKER" => order.price(price),
        "STOP_LOSS" | "TAKE_PROFIT" => order.stop_price(price),
        _ => order.price(price).stop_price(price).time_in_force("GTC"),
    }
}

/// The same order as the pending one of a list of two.
fn pending(kind: &str) -> MarginAccountNewOto {
    let price = Decimal::from(100);
    let list = oto("SELL").pending_type(kind);
    match kind {
        "MARKET" => list,
        "LIMIT" => list.pending_price(price).pending_time_in_force("GTC"),
        "LIMIT_MAKER" => list.pending_price(price),
        "STOP_LOSS" | "TAKE_PROFIT" => list.pending_stop_price(price),
        _ => list
            .pending_price(price)
            .pending_stop_price(price)
            .pending_time_in_force("GTC"),
    }
}

#[test]
fn an_order_with_the_fields_of_its_type_is_sent_alone_and_in_a_list() {
    for kind in ["MARKET", "LIMIT", "LIMIT_MAKER"].iter().chain(&WAITING) {
        assert_eq!(refusal(single(kind).build()), None, "{kind}");
        assert_eq!(refusal(pending(kind).build()), None, "OTO {kind}");
    }
}

/// Were the venue to ignore the trigger, the order would trade or rest at once.
#[test]
fn a_trigger_is_refused_on_an_order_that_does_not_wait() {
    let stop = Decimal::from(90);
    for kind in ["MARKET", "LIMIT", "LIMIT_MAKER"] {
        for (field, order) in [
            ("stopPrice", single(kind).stop_price(stop)),
            ("trailingDelta", single(kind).trailing_delta(100)),
        ] {
            assert_eq!(
                refusal(order.build()),
                Some(NO_TRIGGER),
                "{kind} with {field}"
            );
        }
        for (field, list) in [
            ("stopPrice", pending(kind).pending_stop_price(stop)),
            (
                "trailingDelta",
                pending(kind).pending_trailing_delta(Decimal::from(100)),
            ),
        ] {
            assert_eq!(
                refusal(list.build()),
                Some(NO_TRIGGER),
                "OTO {kind} with {field}"
            );
        }
    }
    let leg = otoco("SELL").pending_above_stop_price(stop);
    assert_eq!(refusal(leg.build()), Some(NO_TRIGGER), "OTOCO above");
    let leg = otoco("BUY").pending_below_stop_price(stop);
    assert_eq!(refusal(leg.build()), Some(NO_TRIGGER), "OTOCO below");
    let leg = otoco("SELL").pending_above_trailing_delta(Decimal::from(100));
    assert_eq!(refusal(leg.build()), Some(NO_TRIGGER), "OTOCO trailing");
}

#[test]
fn an_order_that_waits_takes_either_trigger_or_both() {
    for kind in WAITING {
        let both = single(kind).trailing_delta(100);
        assert_eq!(refusal(both.build()), None, "{kind} with both");
        let trailing = MarginAccountNewOrder::new()
            .symbol(symbol())
            .side("SELL")
            .type_value(kind)
            .quantity(Decimal::ONE)
            .new_client_order_id(id("new"))
            .trailing_delta(100);
        let trailing = if kind.ends_with("LIMIT") {
            trailing.price(Decimal::from(100)).time_in_force("GTC")
        } else {
            trailing
        };
        assert_eq!(refusal(trailing.build()), None, "{kind} trailing");
    }
}

#[test]
fn a_market_order_has_no_price() {
    let refused = Some("a Margin MARKET order has no price");
    let price = Decimal::from(100);
    assert_eq!(refusal(single("MARKET").price(price).build()), refused);
    let list = pending("MARKET").pending_price(price);
    assert_eq!(refusal(list.build()), refused, "OTO");
}

/// No Margin page rules these out, so the venue answers.
#[test]
fn what_the_pages_leave_open_is_sent_as_given() {
    for stated in ["GTC", "IOC", "FOK"] {
        for kind in ["MARKET", "LIMIT_MAKER", "STOP_LOSS", "TAKE_PROFIT"] {
            let order = single(kind).time_in_force(stated).build().unwrap();
            let wire = serde_json::to_value(&order).unwrap();
            assert_eq!(wire["timeInForce"], stated, "{kind}");
            let list = pending(kind).pending_time_in_force(stated);
            assert_eq!(refusal(list.build()), None, "OTO {kind} {stated}");
        }
    }
    for kind in ["STOP_LOSS", "TAKE_PROFIT"] {
        let order = single(kind).price(Decimal::from(95)).build().unwrap();
        assert_eq!(serde_json::to_value(&order).unwrap()["price"], "95");
        let list = pending(kind).pending_price(Decimal::from(95));
        assert_eq!(refusal(list.build()), None, "OTO {kind}");
    }
}

/// A single order that shows a tenth of its quantity, with this time in force alone.
fn iceberg(kind: &str, time_in_force: Option<&str>) -> MarginAccountNewOrder {
    let order = MarginAccountNewOrder::new()
        .symbol(symbol())
        .side("BUY")
        .type_value(kind)
        .quantity(Decimal::ONE)
        .iceberg_qty(Decimal::new(1, 1))
        .new_client_order_id(id("new"));
    let order = if matches!(kind, "MARKET" | "STOP_LOSS" | "TAKE_PROFIT") {
        order
    } else {
        order.price(Decimal::from(100))
    };
    let order = if WAITING.contains(&kind) {
        order.stop_price(Decimal::from(100))
    } else {
        order
    };
    match time_in_force {
        Some(value) => order.time_in_force(value),
        None => order,
    }
}

#[test]
fn a_single_limit_maker_iceberg_may_leave_its_time_in_force_out_but_not_state_another() {
    let unstated = iceberg("LIMIT_MAKER", None).build().unwrap();
    let wire = serde_json::to_value(&unstated).unwrap();
    assert_eq!(wire["icebergQty"], "0.1");
    assert!(wire.get("timeInForce").is_none());
    let stated = iceberg("LIMIT_MAKER", Some("GTC")).build().unwrap();
    assert_eq!(serde_json::to_value(&stated).unwrap()["timeInForce"], "GTC");
    for other in ["IOC", "FOK"] {
        let order = iceberg("LIMIT_MAKER", Some(other));
        assert_eq!(refusal(order.build()), Some(ICEBERG), "{other}");
    }
}

#[test]
fn every_other_single_iceberg_has_to_state_gtc() {
    for kind in ["LIMIT", "STOP_LOSS_LIMIT", "TAKE_PROFIT_LIMIT"] {
        assert_eq!(refusal(iceberg(kind, Some("GTC")).build()), None, "{kind}");
        for other in [None, Some("IOC"), Some("FOK")] {
            assert!(
                refusal(iceberg(kind, other).build()).is_some(),
                "{kind} {other:?}"
            );
        }
    }
}

#[test]
fn an_order_that_executes_at_market_is_no_iceberg_whatever_it_states() {
    let visible = Decimal::new(1, 1);
    for stated in [None, Some("GTC"), Some("IOC"), Some("FOK")] {
        for kind in ["MARKET", "STOP_LOSS", "TAKE_PROFIT"] {
            let order = iceberg(kind, stated);
            assert_eq!(refusal(order.build()), Some(AT_MARKET), "{kind} {stated:?}");
            let mut list = pending(kind).pending_iceberg_qty(visible);
            if let Some(value) = stated {
                list = list.pending_time_in_force(value);
            }
            assert_eq!(
                refusal(list.build()),
                Some(AT_MARKET),
                "OTO {kind} {stated:?}"
            );
        }
        let mut leg_above = otoco("BUY").pending_above_iceberg_qty(visible);
        let mut leg_below = otoco("SELL").pending_below_iceberg_qty(visible);
        if let Some(value) = stated {
            leg_above = leg_above.pending_above_time_in_force(value);
            leg_below = leg_below.pending_below_time_in_force(value);
        }
        assert_eq!(refusal(leg_above.build()), Some(AT_MARKET), "{stated:?}");
        assert_eq!(refusal(leg_below.build()), Some(AT_MARKET), "{stated:?}");
    }
}

#[test]
fn a_limit_maker_iceberg_of_an_oto_or_otoco_has_to_state_gtc() {
    let visible = Decimal::new(1, 1);
    for stated in [None, Some("GTC"), Some("IOC"), Some("FOK")] {
        let expected = (stated != Some("GTC")).then_some(ICEBERG);
        // The working time in force of the lists above is GTC already, so start without one.
        let maker = || {
            MarginAccountNewOto::new()
                .symbol(symbol())
                .working_type("LIMIT_MAKER")
                .working_side("BUY")
                .working_price(Decimal::from(100))
                .working_quantity(Decimal::ONE)
                .pending_type("LIMIT_MAKER")
                .pending_side("SELL")
                .pending_price(Decimal::from(120))
                .pending_quantity(Decimal::ONE)
                .list_client_order_id(id("list"))
                .working_client_order_id(id("working"))
                .pending_client_order_id(id("pending"))
        };
        assert_eq!(refusal(maker().build()), None);
        let mut working = maker().working_iceberg_qty(visible);
        let mut pending = maker().pending_iceberg_qty(visible);
        let mut leg_above = otoco("SELL").pending_above_iceberg_qty(visible);
        let mut leg_below = otoco("BUY").pending_below_iceberg_qty(visible);
        if let Some(value) = stated {
            working = working.working_time_in_force(value);
            pending = pending.pending_time_in_force(value);
            leg_above = leg_above.pending_above_time_in_force(value);
            leg_below = leg_below.pending_below_time_in_force(value);
        }
        assert_eq!(refusal(working.build()), expected, "working {stated:?}");
        assert_eq!(refusal(pending.build()), expected, "pending {stated:?}");
        assert_eq!(refusal(leg_above.build()), expected, "above {stated:?}");
        assert_eq!(refusal(leg_below.build()), expected, "below {stated:?}");
    }
}

#[test]
fn an_oco_limit_iceberg_has_no_time_in_force_to_state_and_its_stop_iceberg_needs_gtc() {
    let visible = Decimal::new(1, 1);
    for side in SIDES {
        let limit = oco(side).limit_iceberg_qty(visible);
        assert_eq!(refusal(limit.build()), None, "{side}");
        let stop = oco(side).stop_iceberg_qty(visible);
        let refused = Some("Margin stop iceberg requires GTC");
        assert_eq!(refusal(stop.clone().build()), refused, "{side}");
        for (stated, expected) in [("GTC", None), ("IOC", refused), ("FOK", refused)] {
            let stop = stop
                .clone()
                .stop_limit_price(Decimal::from(100))
                .stop_limit_time_in_force(stated);
            assert_eq!(refusal(stop.build()), expected, "{side} {stated}");
        }
    }
}

#[tokio::test]
async fn a_list_sent_without_being_built_is_refused_before_any_connection() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let config = margin::Config::with_pools(&binance_client::WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1000)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
        .rest_url(&fixture.url)
        .unwrap();
    let client = margin::RestClient::new(config).unwrap();
    client
        .observe_order_limits(
            &serde_json::from_str(
                r#"[{"rateLimitType":"ORDERS","interval":"SECOND","intervalNum":10,"limit":10000,"count":0}]"#,
            )
            .unwrap(),
        )
        .unwrap();
    let equal = Decimal::from(100);
    let errors = [
        client
            .margin_account_new_oco(&oco("SELL").price(equal).stop_price(equal), deadline())
            .await
            .unwrap_err(),
        client
            .margin_account_new_oto(&oto("SELL").working_side("SELL"), deadline())
            .await
            .unwrap_err(),
        client
            .margin_account_new_otoco(&otoco("SELL").pending_side("BUY"), deadline())
            .await
            .unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, Error::Validation(_)), "{error:?}");
        assert_eq!(error.outcome(), Some(Outcome::NotSent));
    }
    assert_eq!(fixture.connections_accepted(), 0);
    fixture.finish().await;
}
