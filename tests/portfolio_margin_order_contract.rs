// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Portfolio Margin orders are refused before sending for a field that a Portfolio Margin page
//! rules out for their type, and for a quantity or spend that is not positive. "Portfolio Margin
//! orders" in `docs/advanced-trading-coverage.md` names the pages and what is left to the venue.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared fixture helpers")]
mod support;
use binance_client::{
    ClientOrderId, Credentials, Decimal, Error, Outcome, Symbol, advanced_trading::portfolio_margin,
};
use portfolio_margin::rest_requests::{
    MarginAccountNewOco, NewCmAlgoOrder, NewCmConditionalOrder, NewCmOrder, NewMarginOrder,
    NewUmAlgoOrder, NewUmOrder,
};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

const SINGLE: [&str; 7] = [
    "LIMIT",
    "MARKET",
    "STOP_LOSS",
    "STOP_LOSS_LIMIT",
    "TAKE_PROFIT",
    "TAKE_PROFIT_LIMIT",
    "LIMIT_MAKER",
];
const CONDITIONAL: [&str; 5] = [
    "STOP",
    "STOP_MARKET",
    "TAKE_PROFIT",
    "TAKE_PROFIT_MARKET",
    "TRAILING_STOP_MARKET",
];
const TRAILING: &str = "TRAILING_STOP_MARKET";
const TRAILING_ONLY: &str =
    "a Portfolio Margin activation price or callback rate needs TRAILING_STOP_MARKET";
const NO_PRICE: &str = "a Portfolio Margin MARKET order has no price";

fn id(value: &str) -> ClientOrderId {
    ClientOrderId::new(value).unwrap()
}

fn btc() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}

fn hundred() -> Decimal {
    Decimal::from(100)
}

fn refusal<T>(built: Result<T, Error>) -> Option<&'static str> {
    match built {
        Ok(_) => None,
        Err(Error::Validation(message)) => Some(message),
        Err(other) => panic!("{other:?}"),
    }
}

/// A Margin order with the price, trigger and time in force its type has to state.
fn single(kind: &str) -> NewMarginOrder {
    let order = NewMarginOrder::new()
        .symbol(btc())
        .side("SELL")
        .type_value(kind)
        .quantity(Decimal::ONE)
        .new_client_order_id(id("margin"));
    match kind {
        "MARKET" => order,
        "LIMIT" => order.price(hundred()).time_in_force("GTC"),
        "LIMIT_MAKER" => order.price(hundred()),
        "STOP_LOSS" | "TAKE_PROFIT" => order.stop_price(hundred()),
        _ => order
            .price(hundred())
            .stop_price(hundred())
            .time_in_force("GTC"),
    }
}

fn um(kind: &str) -> NewUmOrder {
    NewUmOrder::new()
        .symbol(btc())
        .side("SELL")
        .type_value(kind)
        .quantity(Decimal::ONE)
        .new_client_order_id(id("um"))
}

fn cm(kind: &str) -> NewCmOrder {
    NewCmOrder::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap())
        .side("SELL")
        .type_value(kind)
        .quantity(Decimal::ONE)
        .new_client_order_id(id("cm"))
}

fn oco(side: &str, limit: i64, stop: i64) -> MarginAccountNewOco {
    MarginAccountNewOco::new()
        .symbol(btc())
        .side(side)
        .quantity(Decimal::ONE)
        .price(Decimal::from(limit))
        .stop_price(Decimal::from(stop))
        .list_client_order_id(id("list"))
        .limit_client_order_id(id("limit"))
        .stop_client_order_id(id("stop"))
}

/// A legacy COIN-M conditional order with the fields its type has to state.
fn strategy(kind: &str) -> NewCmConditionalOrder {
    let order = NewCmConditionalOrder::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap())
        .side("SELL")
        .strategy_type(kind)
        .quantity(Decimal::ONE)
        .new_client_strategy_id(id("strategy"));
    match kind {
        TRAILING => order.callback_rate(Decimal::ONE),
        "STOP" | "TAKE_PROFIT" => order.stop_price(hundred()).price(hundred()),
        _ => order.stop_price(hundred()),
    }
}

/// Both algo builders have the same setters and no common type.
macro_rules! algo {
    ($name:ident, $request:ident, $symbol:literal) => {
        fn $name(kind: &str) -> $request {
            let order = $request::new()
                .algo_type("CONDITIONAL")
                .symbol(Symbol::new($symbol).unwrap())
                .side("SELL")
                .type_value(kind)
                .client_algo_id(id("algo"));
            match kind {
                TRAILING => order.quantity(Decimal::ONE).callback_rate(Decimal::ONE),
                "STOP" | "TAKE_PROFIT" => order
                    .quantity(Decimal::ONE)
                    .trigger_price(hundred())
                    .price(hundred()),
                _ => order.quantity(Decimal::ONE).trigger_price(hundred()),
            }
        }
    };
}
algo!(um_algo, NewUmAlgoOrder, "BTCUSDT");
algo!(cm_algo, NewCmAlgoOrder, "BTCUSD_PERP");

#[test]
fn every_order_with_the_fields_of_its_type_is_sent() {
    for kind in SINGLE {
        assert_eq!(refusal(single(kind).build()), None, "margin {kind}");
    }
    for kind in CONDITIONAL {
        assert_eq!(refusal(strategy(kind).build()), None, "strategy {kind}");
        assert_eq!(refusal(um_algo(kind).build()), None, "UM algo {kind}");
        assert_eq!(refusal(cm_algo(kind).build()), None, "CM algo {kind}");
    }
}

/// Were the venue to ignore the trigger, the order would trade or rest at once.
#[test]
fn a_margin_stop_price_is_refused_on_an_order_that_does_not_wait() {
    let refused = Some("a Portfolio Margin stop price needs a stop-loss or take-profit type");
    for kind in ["LIMIT", "LIMIT_MAKER", "MARKET"] {
        let order = single(kind).stop_price(hundred());
        assert_eq!(refusal(order.build()), refused, "{kind}");
    }
}

#[test]
fn only_the_types_its_page_names_can_be_a_margin_iceberg() {
    for kind in SINGLE {
        let named = matches!(kind, "LIMIT" | "STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT");
        let refused = (!named).then_some(
            "a Portfolio Margin iceberg needs LIMIT, STOP_LOSS_LIMIT or TAKE_PROFIT_LIMIT",
        );
        // No Portfolio Margin page asks an iceberg for GTC.
        for stated in ["GTC", "IOC", "FOK"] {
            let order = single(kind)
                .iceberg_qty(Decimal::new(1, 1))
                .time_in_force(stated);
            assert_eq!(refusal(order.build()), refused, "{kind} {stated}");
        }
        let order = single(kind).iceberg_qty(Decimal::new(1, 1));
        assert_eq!(refusal(order.build()), refused, "{kind}");
    }
}

#[test]
fn a_quantity_is_positive_on_every_portfolio_margin_market() {
    let refused = Some("positive financial magnitude");
    for (amount, expected) in [
        (Decimal::ONE, None),
        (Decimal::ZERO, refused),
        (Decimal::NEGATIVE_ONE, refused),
    ] {
        for (market, answer) in [
            ("margin", refusal(single("MARKET").quantity(amount).build())),
            ("UM", refusal(um("MARKET").quantity(amount).build())),
            ("CM", refusal(cm("MARKET").quantity(amount).build())),
            (
                "OCO",
                refusal(oco("SELL", 120, 90).quantity(amount).build()),
            ),
            ("UM algo", refusal(um_algo("STOP").quantity(amount).build())),
            ("CM algo", refusal(cm_algo("STOP").quantity(amount).build())),
            (
                "strategy",
                refusal(strategy("STOP").quantity(amount).build()),
            ),
        ] {
            assert_eq!(answer, expected, "{market} {amount}");
        }
    }
}

/// The error page refuses a price (-4001) and a stop price (-4006) below zero. The client does
/// not check the sign of a price, so the refusal is the venue's.
#[test]
fn the_sign_of_a_price_is_left_to_the_venue() {
    let below = -hundred();
    for (order, answer) in [
        (
            "margin",
            refusal(
                single("STOP_LOSS_LIMIT")
                    .price(below)
                    .stop_price(below)
                    .build(),
            ),
        ),
        (
            "UM",
            refusal(um("LIMIT").price(below).time_in_force("GTC").build()),
        ),
        (
            "CM",
            refusal(cm("LIMIT").price(below).time_in_force("GTC").build()),
        ),
        ("OCO", refusal(oco("SELL", -90, -120).build())),
        (
            "strategy",
            refusal(strategy("STOP").price(below).stop_price(below).build()),
        ),
        (
            "UM algo",
            refusal(um_algo("STOP").price(below).trigger_price(below).build()),
        ),
        (
            "CM algo",
            refusal(cm_algo("STOP").price(below).trigger_price(below).build()),
        ),
    ] {
        assert_eq!(answer, None, "{order}");
    }
}

/// A sign error is the caller's to correct, and is refused before sending as for `quantity`.
#[test]
fn a_quote_spend_and_a_visible_quantity_are_positive() {
    let refused = Some("positive Portfolio Margin magnitude");
    let tenth = Decimal::new(1, 1);
    for (amount, expected) in [(tenth, None), (Decimal::ZERO, refused), (-tenth, refused)] {
        let spend = NewMarginOrder::new()
            .symbol(btc())
            .side("BUY")
            .type_value("MARKET")
            .quote_order_qty(amount)
            .new_client_order_id(id("spend"));
        assert_eq!(refusal(spend.build()), expected, "quoteOrderQty {amount}");
        let order = single("LIMIT").iceberg_qty(amount);
        assert_eq!(refusal(order.build()), expected, "icebergQty {amount}");
        let pair = oco("SELL", 120, 90).limit_iceberg_qty(amount);
        assert_eq!(refusal(pair.build()), expected, "limitIcebergQty {amount}");
        let pair = oco("SELL", 120, 90)
            .stop_limit_price(Decimal::from(89))
            .stop_limit_time_in_force("GTC")
            .stop_iceberg_qty(amount);
        assert_eq!(refusal(pair.build()), expected, "stopIcebergQty {amount}");
    }
}

#[test]
fn a_market_order_has_no_price_on_any_portfolio_margin_market() {
    let price = hundred();
    assert_eq!(
        refusal(single("MARKET").price(price).build()),
        Some(NO_PRICE)
    );
    assert_eq!(refusal(um("MARKET").price(price).build()), Some(NO_PRICE));
    assert_eq!(refusal(cm("MARKET").price(price).build()), Some(NO_PRICE));
}

#[test]
fn price_match_is_for_limit_orders() {
    let refused = Some("Portfolio Margin priceMatch needs a LIMIT order");
    for (kind, expected) in [("MARKET", refused), ("LIMIT", None)] {
        let order = um(kind).price_match("QUEUE").time_in_force("GTC");
        assert_eq!(refusal(order.build()), expected, "UM {kind}");
        let order = cm(kind).price_match("QUEUE").time_in_force("GTC");
        assert_eq!(refusal(order.build()), expected, "CM {kind}");
    }
}

#[test]
fn an_order_that_closes_a_position_at_market_is_sent() {
    for stated in [None, Some("GTC"), Some("IOC")] {
        let mut um = um("MARKET").reduce_only("true");
        let mut cm = cm("MARKET").reduce_only("true");
        let mut margin = single("MARKET").side_effect_type("AUTO_REPAY");
        if let Some(value) = stated {
            um = um.time_in_force(value);
            cm = cm.time_in_force(value);
            margin = margin.time_in_force(value);
        }
        assert_eq!(refusal(um.build()), None, "UM {stated:?}");
        assert_eq!(refusal(cm.build()), None, "CM {stated:?}");
        assert_eq!(refusal(margin.build()), None, "margin {stated:?}");
    }
    for kind in ["STOP_MARKET", "TAKE_PROFIT_MARKET"] {
        let close = NewUmAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(btc())
            .side("SELL")
            .position_side("LONG")
            .type_value(kind)
            .trigger_price(hundred())
            .close_position("true")
            .time_in_force("GTC")
            .price_protect("true")
            .client_algo_id(id("close"));
        assert_eq!(refusal(close.build()), None, "{kind}");
    }
}

/// The page cuts its line for a pair that buys off after "Limit Price".
#[test]
fn the_limit_price_of_an_oco_that_sells_is_above_its_stop_price() {
    let refused =
        Some("the limit price of a Portfolio Margin sell pair must be above its stop price");
    for (limit, stop, expected) in [
        (120, 90, None),
        (91, 90, None),
        (90, 90, refused),
        (90, 120, refused),
    ] {
        let pair = oco("SELL", limit, stop);
        assert_eq!(
            refusal(pair.clone().build()),
            expected,
            "SELL {limit} {stop}"
        );
        // The price a triggered stop-loss order then asks for is no part of the rule.
        let pair = pair
            .stop_limit_price(Decimal::from(200))
            .stop_limit_time_in_force("GTC");
        assert_eq!(refusal(pair.build()), expected, "SELL {limit} {stop}");
        let pair = oco("BUY", limit, stop);
        assert_eq!(refusal(pair.build()), None, "BUY {limit} {stop}");
    }
}

#[test]
fn the_stop_iceberg_of_an_oco_needs_its_stop_limit_price() {
    let visible = Decimal::new(1, 1);
    let stop = oco("SELL", 120, 90).stop_iceberg_qty(visible);
    let refused = Some("a Portfolio Margin stop iceberg needs stopLimitPrice");
    assert_eq!(refusal(stop.clone().build()), refused);
    for stated in ["GTC", "IOC", "FOK"] {
        let without_price = stop.clone().stop_limit_time_in_force(stated);
        assert_eq!(refusal(without_price.build()), refused, "{stated}");
        let limit = stop
            .clone()
            .stop_limit_price(Decimal::from(89))
            .stop_limit_time_in_force(stated);
        assert_eq!(refusal(limit.build()), None, "{stated}");
    }
    let limit = oco("SELL", 120, 90).limit_iceberg_qty(visible);
    assert_eq!(refusal(limit.build()), None);
}

#[test]
fn only_a_trailing_stop_has_an_activation_price_and_a_callback_rate() {
    for kind in CONDITIONAL {
        let expected = (kind != TRAILING).then_some(TRAILING_ONLY);
        let price = hundred();
        let rate = Decimal::ONE;
        assert_eq!(
            refusal(strategy(kind).activation_price(price).build()),
            expected,
            "strategy {kind}"
        );
        assert_eq!(
            refusal(strategy(kind).callback_rate(rate).build()),
            expected,
            "strategy {kind}"
        );
        assert_eq!(
            refusal(um_algo(kind).activate_price(price).build()),
            expected,
            "UM algo {kind}"
        );
        assert_eq!(
            refusal(um_algo(kind).callback_rate(rate).build()),
            expected,
            "UM algo {kind}"
        );
        assert_eq!(
            refusal(cm_algo(kind).activate_price(price).build()),
            expected,
            "CM algo {kind}"
        );
        assert_eq!(
            refusal(cm_algo(kind).callback_rate(rate).build()),
            expected,
            "CM algo {kind}"
        );
    }
}

#[test]
fn a_legacy_trailing_stop_has_no_stop_price_or_price_protection() {
    let stop = strategy(TRAILING).stop_price(hundred());
    assert_eq!(
        refusal(stop.build()),
        Some("a Portfolio Margin trailing strategy has no stop price")
    );
    for kind in CONDITIONAL {
        let refused = (kind == TRAILING)
            .then_some("a Portfolio Margin trailing strategy has no price protection");
        let protected = strategy(kind).price_protect("true");
        assert_eq!(refusal(protected.build()), refused, "{kind}");
        // The default, which protects nothing.
        let unprotected = strategy(kind).price_protect("false");
        assert_eq!(refusal(unprotected.build()), None, "{kind}");
    }
}

/// No Portfolio Margin page rules these out, so the venue answers.
#[test]
fn what_the_pages_leave_open_is_sent_as_given() {
    for kind in ["STOP_LOSS", "TAKE_PROFIT"] {
        let order = single(kind).price(hundred());
        assert_eq!(refusal(order.build()), None, "{kind}");
    }
    let order = oco("SELL", 120, 90).stop_limit_time_in_force("GTC");
    assert_eq!(refusal(order.build()), None);
    for kind in ["STOP_MARKET", "TAKE_PROFIT_MARKET", TRAILING] {
        assert_eq!(refusal(um_algo(kind).price(hundred()).build()), None);
        assert_eq!(refusal(cm_algo(kind).price_match("QUEUE").build()), None);
        assert_eq!(refusal(strategy(kind).price(hundred()).build()), None);
        assert_eq!(refusal(strategy(kind).time_in_force("GTC").build()), None);
    }
    let trailing = um_algo(TRAILING).trigger_price(hundred());
    assert_eq!(refusal(trailing.price_protect("true").build()), None);
}

#[test]
fn a_margin_order_states_whether_to_repay_when_it_is_cancelled() {
    for repay in [true, false] {
        let order = single("LIMIT")
            .side_effect_type("MARGIN_BUY")
            .auto_repay_at_cancel(repay)
            .build()
            .unwrap();
        let wire = serde_json::to_value(&order).unwrap();
        assert_eq!(wire["autoRepayAtCancel"], repay);
    }
}

#[tokio::test]
async fn an_order_sent_without_being_built_is_refused_before_any_connection() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let config = portfolio_margin::Config::with_pools(&binance_client::WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1000)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
        .rest_url(&fixture.url)
        .unwrap();
    let client = portfolio_margin::RestClient::new(config).unwrap();
    let errors = [
        client
            .new_margin_order(&single("MARKET").stop_price(hundred()), deadline())
            .await
            .unwrap_err(),
        client
            .margin_account_new_oco(&oco("SELL", 90, 120), deadline())
            .await
            .unwrap_err(),
        client
            .new_um_order(&um("MARKET").price(hundred()), deadline())
            .await
            .unwrap_err(),
        client
            .new_cm_conditional_order(&strategy(TRAILING).stop_price(hundred()), deadline())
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
