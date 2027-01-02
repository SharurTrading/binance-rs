// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The order pages of both Futures markets give some fields to some order types only. An order
//! of another type that states one is refused before it is sent, alone, in a batch and as a test.

use binance_client::{ClientOrderId, Decimal, Error, Symbol, coinm, usdm};

const STOPS: [&str; 2] = ["STOP", "TAKE_PROFIT"];
const MARKET_STOPS: [&str; 2] = ["STOP_MARKET", "TAKE_PROFIT_MARKET"];
const TRAILING: &str = "TRAILING_STOP_MARKET";

fn symbol() -> Symbol {
    Symbol::new("BTCUSD_PERP").expect("a valid symbol")
}

fn id() -> ClientOrderId {
    ClientOrderId::new("order-type").expect("a valid client order ID")
}

fn price() -> Decimal {
    Decimal::from(10_000)
}

fn refusal<T>(built: Result<T, Error>) -> Option<&'static str> {
    match built {
        Ok(_) => None,
        Err(Error::Validation(message)) => Some(message),
        Err(other) => panic!("{other}"),
    }
}

const MATCHED: Option<&str> = Some("priceMatch needs a LIMIT, STOP or TAKE_PROFIT order");
const PRICED: Option<&str> = Some("a MARKET order has no price");
const TRAIL: Option<&str> = Some("an activation price or callback rate needs TRAILING_STOP_MARKET");
const TRIGGER: Option<&str> = Some("a stop price needs a stop or take-profit order");
const PROTECT: Option<&str> = Some("the order type has no price protection");
const DIRECTION: Option<&str> = Some("closePosition must reduce the position side");
const UNPRICED: Option<&str> = Some("LIMIT needs price or priceMatch");
const HEDGED: Option<&str> = Some("reduceOnly is forbidden in hedge mode");
const UNLISTED: Option<&str> = Some("request enum");
const CLOSE: Option<&str> = Some("closePosition conflicts with quantity/reduceOnly");

macro_rules! algo_orders {
    ($name:ident, $product:ident, $requests:ident) => {
        #[test]
        fn $name() {
            // Every type with just the fields that it needs.
            let order = |kind: &str| {
                let order = $product::$requests::NewAlgoOrder::new()
                    .algo_type("CONDITIONAL")
                    .symbol(symbol())
                    .side("SELL")
                    .type_value(kind)
                    .quantity(Decimal::ONE)
                    .client_algo_id(id());
                if kind == TRAILING {
                    order.callback_rate(Decimal::ONE)
                } else {
                    order.trigger_price(price())
                }
            };
            for kind in STOPS {
                let limit = || order(kind).price(price());
                assert_eq!(refusal(limit().build()), None, "{kind}");
                assert_eq!(
                    refusal(order(kind).build()),
                    Some("conditional limit price"),
                    "{kind}"
                );
                assert_eq!(
                    refusal(order(kind).price_match("QUEUE").build()),
                    None,
                    "{kind}"
                );
                assert_eq!(
                    refusal(limit().activate_price(price()).build()),
                    TRAIL,
                    "{kind}"
                );
                assert_eq!(
                    refusal(limit().callback_rate(Decimal::ONE).build()),
                    TRAIL,
                    "{kind}"
                );
                assert_eq!(
                    refusal(limit().price_protect("true").build()),
                    PROTECT,
                    "{kind}"
                );
                assert_eq!(
                    refusal(limit().price_protect("false").build()),
                    None,
                    "{kind}"
                );
                // These types need a quantity, which a closing order cannot have.
                assert_eq!(
                    refusal(limit().close_position("true").build()),
                    CLOSE,
                    "{kind}"
                );
            }
            for kind in MARKET_STOPS {
                assert_eq!(refusal(order(kind).build()), None, "{kind}");
                assert_eq!(
                    refusal(order(kind).price_protect("true").build()),
                    None,
                    "{kind}"
                );
                assert_eq!(
                    refusal(order(kind).price_match("QUEUE").build()),
                    MATCHED,
                    "{kind}"
                );
                assert_eq!(
                    refusal(order(kind).activate_price(price()).build()),
                    TRAIL,
                    "{kind}"
                );
                assert_eq!(
                    refusal(order(kind).callback_rate(Decimal::ONE).build()),
                    TRAIL,
                    "{kind}"
                );
                // It executes at market, but no page says that it cannot have a price.
                assert_eq!(refusal(order(kind).price(price()).build()), None, "{kind}");
            }
            let trailing = || order(TRAILING);
            assert_eq!(refusal(trailing().price(price()).build()), None);
            assert_eq!(refusal(trailing().trigger_price(price()).build()), None);
            assert_eq!(refusal(trailing().activate_price(price()).build()), None);
            assert_eq!(refusal(trailing().price_match("QUEUE").build()), MATCHED);
            assert_eq!(refusal(trailing().price_protect("true").build()), PROTECT);
            assert_eq!(refusal(trailing().close_position("true").build()), CLOSE);
        }
    };
}

algo_orders!(
    usdm_rest_algo_orders_state_the_fields_of_their_type,
    usdm,
    rest_requests
);
algo_orders!(
    usdm_ws_algo_orders_state_the_fields_of_their_type,
    usdm,
    ws_requests
);
algo_orders!(
    coinm_rest_algo_orders_state_the_fields_of_their_type,
    coinm,
    rest_requests
);
algo_orders!(
    coinm_ws_algo_orders_state_the_fields_of_their_type,
    coinm,
    ws_requests
);

/// The pages say that in Hedge Mode `closePosition` cannot be used with a `BUY` on the `LONG`
/// side or a `SELL` on the `SHORT` side.
#[test]
fn a_closing_order_trades_against_its_position_side() {
    macro_rules! directions {
        ($($product:ident :: $requests:ident),+) => {$(
            for (side, position_side, expected) in [
                ("SELL", "LONG", None),
                ("BUY", "SHORT", None),
                ("SELL", "BOTH", None),
                ("BUY", "BOTH", None),
                ("BUY", "LONG", DIRECTION),
                ("SELL", "SHORT", DIRECTION),
            ] {
                let order = || $product::$requests::NewAlgoOrder::new()
                    .algo_type("CONDITIONAL")
                    .symbol(symbol())
                    .side(side)
                    .position_side(position_side)
                    .type_value("STOP_MARKET")
                    .trigger_price(price())
                    .client_algo_id(id());
                let case = format!("{} {side} {position_side}", stringify!($product::$requests));
                assert_eq!(refusal(order().close_position("true").build()), expected, "{case}");
                // A closing order takes its size from the position.
                let closing = || order().close_position("true");
                if expected.is_none() {
                    assert_eq!(refusal(closing().quantity(Decimal::ONE).build()), CLOSE, "{case}");
                }
                if (expected, position_side) == (None, "BOTH") {
                    assert_eq!(refusal(closing().reduce_only("true").build()), CLOSE, "{case}");
                }
                // An order that opens or adds states a quantity instead.
                let sized = order().close_position("false").quantity(Decimal::ONE);
                assert_eq!(refusal(sized.build()), None, "{case}");
            }
        )+};
    }
    directions!(
        usdm::rest_requests,
        usdm::ws_requests,
        coinm::rest_requests,
        coinm::ws_requests
    );
    let test = |side: &str| {
        usdm::rest_requests::TestOrder::new()
            .symbol(symbol())
            .side(side)
            .position_side("LONG")
            .type_value("STOP_MARKET")
            .stop_price(price())
            .close_position("true")
            .new_client_order_id(id())
            .build()
    };
    assert_eq!(refusal(test("SELL")), None);
    assert_eq!(refusal(test("BUY")), DIRECTION);
}

macro_rules! regular {
    ($product:ident :: $requests:ident, $kind:expr) => {{
        let order = $product::$requests::NewOrder::new()
            .symbol(symbol())
            .side("SELL")
            .type_value($kind)
            .quantity(Decimal::ONE)
            .new_client_order_id(id());
        if $kind == "LIMIT" {
            order.time_in_force("GTC")
        } else {
            order
        }
    }};
}

/// "Since `MARKET` orders have no price". A time in force is no price, and is sent.
#[test]
fn a_market_order_has_no_price() {
    macro_rules! priced {
        ($($product:ident :: $requests:ident),+) => {$(
            let order = |kind: &str| regular!($product::$requests, kind);
            assert_eq!(refusal(order("LIMIT").price(price()).build()), None);
            assert_eq!(refusal(order("LIMIT").price_match("QUEUE").build()), None);
            assert_eq!(refusal(order("LIMIT").build()), UNPRICED);
            assert_eq!(refusal(order("MARKET").build()), None);
            assert_eq!(refusal(order("MARKET").price(price()).build()), PRICED);
            assert_eq!(refusal(order("MARKET").price_match("QUEUE").build()), MATCHED);
            assert_eq!(refusal(order("MARKET").time_in_force("GTC").build()), None);
        )+};
    }
    priced!(
        usdm::rest_requests,
        usdm::ws_requests,
        coinm::rest_requests,
        coinm::ws_requests
    );
}

/// The regular endpoint takes `LIMIT` and `MARKET` alone, so none of these has a type there.
#[test]
fn a_regular_coinm_order_has_no_conditional_fields() {
    macro_rules! conditional {
        ($($requests:ident),+) => {$(
            for kind in ["LIMIT", "MARKET"] {
                let order = || {
                    let order = regular!(coinm::$requests, kind);
                    if kind == "LIMIT" { order.price(price()) } else { order }
                };
                assert_eq!(refusal(order().build()), None, "{kind}");
                assert_eq!(refusal(order().stop_price(price()).build()), TRIGGER, "{kind}");
                assert_eq!(refusal(order().activation_price(price()).build()), TRAIL, "{kind}");
                assert_eq!(refusal(order().callback_rate(Decimal::ONE).build()), TRAIL, "{kind}");
                assert_eq!(refusal(order().price_protect("true").build()), PROTECT, "{kind}");
                assert_eq!(refusal(order().price_protect("false").build()), None, "{kind}");
                assert_eq!(refusal(order().close_position("true").build()), CLOSE, "{kind}");
            }
        )+};
    }
    conditional!(rest_requests, ws_requests);
}

#[test]
fn a_batch_member_states_the_fields_of_its_type() {
    macro_rules! batch {
        ($product:ident, $member:expr) => {
            refusal(
                $product::rest_requests::PlaceMultipleOrders::new()
                    .batch_orders(vec![$member])
                    .build(),
            )
        };
    }
    macro_rules! market {
        ($product:ident) => {
            $product::rest_models::PlaceMultipleOrdersBatchOrdersInputItem::new()
                .symbol(symbol())
                .side("SELL")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .new_client_order_id(id())
        };
    }
    assert_eq!(batch!(usdm, market!(usdm)), None);
    assert_eq!(batch!(usdm, market!(usdm).price(price())), PRICED);
    assert_eq!(batch!(usdm, market!(usdm).price_match("QUEUE")), MATCHED);
    assert_eq!(batch!(coinm, market!(coinm)), None);
    assert_eq!(batch!(coinm, market!(coinm).price(price())), PRICED);
    assert_eq!(batch!(coinm, market!(coinm).stop_price(price())), TRIGGER);
}

/// The batch pages list the same values for a member as the order pages do for an order.
#[test]
fn a_batch_member_states_the_values_that_its_page_lists() {
    macro_rules! member {
        ($product:ident, $kind:expr) => {
            $product::rest_models::PlaceMultipleOrdersBatchOrdersInputItem::new()
                .symbol(symbol())
                .side("SELL")
                .type_value($kind)
                .quantity(Decimal::ONE)
                .new_client_order_id(id())
        };
    }
    // Both the member's own build and the request that holds it refuse.
    macro_rules! batch {
        ($product:ident, $member:expr) => {{
            let alone = refusal($member.build());
            let held = refusal(
                $product::rest_requests::PlaceMultipleOrders::new()
                    .batch_orders(vec![$member])
                    .build(),
            );
            assert_eq!(alone, held, "{}", stringify!($member));
            held
        }};
    }
    macro_rules! both_products {
        ($($product:ident),+) => {$(
            let limit = || member!($product, "LIMIT").time_in_force("GTC");
            assert_eq!(batch!($product, limit().price_match("QUEUE")), None);
            assert_eq!(batch!($product, limit()), UNPRICED);
            // It asks for no match, so the order would have no price either.
            assert_eq!(batch!($product, limit().price_match("NONE")), UNLISTED);
            let market = || member!($product, "MARKET");
            for mode in ["NONE", "EXPIRE_TAKER", "EXPIRE_MAKER", "EXPIRE_BOTH"] {
                assert_eq!(batch!($product, market().self_trade_prevention_mode(mode)), None);
            }
            assert_eq!(
                batch!($product, market().self_trade_prevention_mode("EXPIRE")),
                UNLISTED
            );
        )+};
    }
    both_products!(usdm, coinm);
    let market = || member!(coinm, "MARKET");
    assert_eq!(batch!(coinm, market().price_protect("false")), None);
    assert_eq!(batch!(coinm, market().price_protect("true")), PROTECT);
    assert_eq!(batch!(coinm, market().price_protect("TRUE")), UNLISTED);
    assert_eq!(batch!(coinm, market().working_type("MARK_PRICE")), None);
    assert_eq!(batch!(coinm, market().working_type("LAST_PRICE")), UNLISTED);
}

/// "Cannot be sent in Hedge Mode", whichever value it has.
#[test]
fn an_order_on_a_hedge_side_has_no_reduce_only() {
    macro_rules! hedged {
        ($($product:ident :: $requests:ident),+) => {$(
            for side in ["LONG", "SHORT"] {
                let order = || regular!($product::$requests, "MARKET").position_side(side);
                assert_eq!(refusal(order().build()), None, "{side}");
                for value in ["true", "false"] {
                    assert_eq!(refusal(order().reduce_only(value).build()), HEDGED, "{side}");
                }
            }
            let order = regular!($product::$requests, "MARKET").position_side("BOTH");
            assert_eq!(refusal(order.reduce_only("true").build()), None);
        )+};
    }
    hedged!(
        usdm::rest_requests,
        usdm::ws_requests,
        coinm::rest_requests,
        coinm::ws_requests
    );
}

#[test]
fn a_usdm_test_order_states_the_fields_of_its_type() {
    let order = |kind: &str| {
        let order = usdm::rest_requests::TestOrder::new()
            .symbol(symbol())
            .side("SELL")
            .type_value(kind)
            .quantity(Decimal::ONE)
            .new_client_order_id(id());
        match kind {
            "LIMIT" => order.time_in_force("GTC"),
            "MARKET" => order,
            TRAILING => order.callback_rate(Decimal::ONE),
            _ => order.stop_price(price()),
        }
    };
    for (kind, unpriced) in [
        ("LIMIT", UNPRICED),
        ("STOP", Some("conditional test price")),
        ("TAKE_PROFIT", Some("conditional test price")),
    ] {
        assert_eq!(refusal(order(kind).build()), unpriced, "{kind}");
        assert_eq!(
            refusal(order(kind).price_match("QUEUE").build()),
            None,
            "{kind}"
        );
    }
    for kind in ["MARKET", "STOP_MARKET", "TAKE_PROFIT_MARKET", TRAILING] {
        assert_eq!(refusal(order(kind).build()), None, "{kind}");
        assert_eq!(
            refusal(order(kind).price_match("QUEUE").build()),
            MATCHED,
            "{kind}"
        );
        let expected = if kind == "MARKET" { PRICED } else { None };
        assert_eq!(
            refusal(order(kind).price(price()).build()),
            expected,
            "{kind}"
        );
    }
    for kind in ["LIMIT", "STOP", "TAKE_PROFIT"] {
        let order = || order(kind).price(price());
        assert_eq!(
            refusal(order().activation_price(price()).build()),
            TRAIL,
            "{kind}"
        );
        assert_eq!(
            refusal(order().callback_rate(Decimal::ONE).build()),
            TRAIL,
            "{kind}"
        );
    }
    assert_eq!(
        refusal(order("LIMIT").price(price()).stop_price(price()).build()),
        TRIGGER
    );
    for kind in ["MARKET", TRAILING] {
        assert_eq!(
            refusal(order(kind).stop_price(price()).build()),
            TRIGGER,
            "{kind}"
        );
        // The page names no type for the protection of a test order.
        assert_eq!(
            refusal(order(kind).price_protect("true").build()),
            None,
            "{kind}"
        );
    }
}
