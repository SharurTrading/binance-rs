// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The order pages reserve every strategy type below 1,000,000. Each request and list leg
//! that labels an order refuses a reserved one before sending.
//!
//! The pages: <https://developers.binance.com/en/docs/products/spot/rest-api> and
//! <https://developers.binance.com/en/docs/products/spot/web-socket-api>.
#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
use binance_client::{Decimal, Error, Symbol, spot};

fn id(text: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(text).unwrap()
}

/// An order to buy one BTC at the market price.
macro_rules! single {
    ($order:ident) => {
        $order::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(id("new"))
    };
}

macro_rules! replacement {
    ($order:ident) => {
        single!($order)
            .cancel_replace_mode("STOP_ON_FAILURE")
            .cancel_order_id(7)
            .cancel_new_client_order_id(id("cancel"))
    };
}

macro_rules! oco {
    ($list:ident) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .side("SELL")
            .quantity(Decimal::ONE)
            .above_type("TAKE_PROFIT")
            .above_stop_price(Decimal::from(60))
            .above_client_order_id(id("above"))
            .below_type("STOP_LOSS")
            .below_stop_price(Decimal::from(40))
            .below_client_order_id(id("below"))
    };
}

/// The deprecated OCO, which names its orders `limit` and `stop`.
macro_rules! deprecated_oco {
    ($list:ident) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .side("SELL")
            .quantity(Decimal::ONE)
            .price(Decimal::from(60))
            .limit_client_order_id(id("limit"))
            .stop_price(Decimal::from(40))
            .stop_client_order_id(id("stop"))
    };
}

/// A list whose working order buys, without the orders that follow it.
macro_rules! triggering {
    ($list:ident) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .working_type("LIMIT_MAKER")
            .working_side("BUY")
            .working_client_order_id(id("working"))
            .working_price(Decimal::from(50))
            .working_quantity(Decimal::ONE)
            .pending_side("SELL")
    };
}

macro_rules! then_one {
    ($list:ident) => {
        triggering!($list)
            .pending_type("MARKET")
            .pending_client_order_id(id("pending"))
    };
}

macro_rules! then_pair {
    ($list:ident) => {
        triggering!($list)
            .pending_above_type("TAKE_PROFIT")
            .pending_above_stop_price(Decimal::from(60))
            .pending_above_client_order_id(id("above"))
            .pending_below_type("STOP_LOSS")
            .pending_below_stop_price(Decimal::from(40))
            .pending_below_client_order_id(id("below"))
    };
}

/// What one transport's every request and leg refuses about an order with this strategy type.
macro_rules! placements {
    ($name:ident, $requests:ident, $new:ident, $sor:ident, $deprecated_oco:ident, $oco:ident,
        $oto:ident, $otoco:ident, $opo:ident, $opoco:ident) => {
        fn $name(strategy: i64) -> [(&'static str, Option<Error>); 19] {
            use spot::$requests::{
                OrderCancelReplace, OrderTest, SorOrderTest, $deprecated_oco, $new, $oco, $opo,
                $opoco, $oto, $otoco, $sor,
            };
            macro_rules! label {
                ($request:expr, $setter:ident) => {
                    $request.$setter(strategy).build().err()
                };
            }
            let deprecated_oco = || deprecated_oco!($deprecated_oco);
            let oco = || oco!($oco);
            let oto = || then_one!($oto).pending_quantity(Decimal::ONE);
            let otoco = || then_pair!($otoco).pending_quantity(Decimal::ONE);
            let opo = || then_one!($opo);
            let opoco = || then_pair!($opoco);
            [
                ("new order", label!(single!($new), strategy_type)),
                ("order test", label!(single!(OrderTest), strategy_type)),
                ("SOR", label!(single!($sor), strategy_type)),
                ("SOR test", label!(single!(SorOrderTest), strategy_type)),
                (
                    "cancel-replace",
                    label!(replacement!(OrderCancelReplace), strategy_type),
                ),
                (
                    "deprecated OCO limit",
                    label!(deprecated_oco(), limit_strategy_type),
                ),
                (
                    "deprecated OCO stop",
                    label!(deprecated_oco(), stop_strategy_type),
                ),
                ("OCO above", label!(oco(), above_strategy_type)),
                ("OCO below", label!(oco(), below_strategy_type)),
                ("OTO working", label!(oto(), working_strategy_type)),
                ("OTO pending", label!(oto(), pending_strategy_type)),
                ("OTOCO working", label!(otoco(), working_strategy_type)),
                ("OTOCO above", label!(otoco(), pending_above_strategy_type)),
                ("OTOCO below", label!(otoco(), pending_below_strategy_type)),
                ("OPO working", label!(opo(), working_strategy_type)),
                ("OPO pending", label!(opo(), pending_strategy_type)),
                ("OPOCO working", label!(opoco(), working_strategy_type)),
                ("OPOCO above", label!(opoco(), pending_above_strategy_type)),
                ("OPOCO below", label!(opoco(), pending_below_strategy_type)),
            ]
        }
    };
}
placements!(
    rest,
    rest_requests,
    NewOrder,
    SorOrder,
    OrderOco,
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
    SorOrderPlace,
    OrderListPlace,
    OrderListPlaceOco,
    OrderListPlaceOto,
    OrderListPlaceOtoco,
    OrderListPlaceOpo,
    OrderListPlaceOpoco
);

#[test]
fn every_request_and_leg_refuses_a_reserved_strategy_type() {
    for (strategy, allowed) in [
        (i64::MIN, false),
        (0, false),
        (5, false),
        (999_999, false),
        (1_000_000, true),
        (i64::MAX, true),
    ] {
        for (transport, results) in [("REST", rest(strategy)), ("WebSocket", socket(strategy))] {
            for (place, error) in results {
                // Requests whose own page entry carries the minimum refuse it as an integer range.
                let expected = match &error {
                    None => allowed,
                    Some(Error::Validation("strategy type minimum" | "integer range")) => !allowed,
                    Some(_) => false,
                };
                assert!(expected, "{transport} {place} {strategy}: {error:?}");
            }
        }
    }
}
