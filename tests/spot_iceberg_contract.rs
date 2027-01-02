// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A Spot iceberg rests until it is canceled. A `LIMIT_MAKER` does so without naming a time
//! in force; every other order has to say `GTC`. Each request and list leg that can show
//! only a part of its quantity applies that one rule.
//!
//! "Spot iceberg orders" in `docs/spot-coinm-coverage.md` lists the pages that state it and
//! where they disagree.
#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
use binance_client::{Decimal, Error, Symbol, spot};

fn id(text: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(text).unwrap()
}

/// The order that shows a tenth of its quantity: a `LIMIT_MAKER`, or else the limit order
/// its place in the request takes.
#[derive(Clone, Copy, Debug)]
struct Iceberg {
    maker: bool,
    time_in_force: Option<&'static str>,
}

/// What building the request refuses once the named setters make one order of it the
/// iceberg. `$limit` is the type it has there when it is no `LIMIT_MAKER`, and the last
/// setter gives that type its trigger.
macro_rules! refusal {
    ($request:expr, $iceberg:expr, $limit:literal: $kind:ident $time_in_force:ident
        $price:ident $visible:ident $($stop_price:ident)?) => {{
        let iceberg: Iceberg = $iceberg;
        let request = $request
            .$kind(if iceberg.maker { "LIMIT_MAKER" } else { $limit })
            .$price(Decimal::from(50))
            .$visible(Decimal::new(1, 1));
        $(let request = if iceberg.maker {
            request
        } else {
            request.$stop_price(Decimal::from(45))
        };)?
        match iceberg.time_in_force {
            Some(value) => request.$time_in_force(value).build().err(),
            None => request.build().err(),
        }
    }};
}

/// An order to buy one BTC, without its type.
macro_rules! single {
    ($order:ident) => {
        $order::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .quantity(Decimal::ONE)
            .new_client_order_id(id("new"))
    };
}

/// An OCO without the types of its two orders.
macro_rules! oco {
    ($list:ident, $side:literal) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .side($side)
            .quantity(Decimal::ONE)
            .above_client_order_id(id("above"))
            .below_client_order_id(id("below"))
    };
}

/// A list whose working order is no iceberg, without the orders that follow it.
macro_rules! triggering {
    ($list:ident, $working_side:literal) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .working_type("LIMIT_MAKER")
            .working_side($working_side)
            .working_client_order_id(id("working"))
            .working_price(Decimal::from(50))
            .working_quantity(Decimal::ONE)
    };
}

macro_rules! then_one {
    ($list:ident) => {
        triggering!($list, "BUY")
            .pending_type("MARKET")
            .pending_side("SELL")
            .pending_client_order_id(id("pending"))
    };
}

/// The pair has no types yet.
macro_rules! then_pair {
    ($list:ident, $working_side:literal, $side:literal) => {
        triggering!($list, $working_side)
            .pending_side($side)
            .pending_above_client_order_id(id("above"))
            .pending_below_client_order_id(id("below"))
    };
}

/// The result of placing the iceberg through one transport's every request and leg that
/// takes a `LIMIT_MAKER`.
macro_rules! placements {
    ($name:ident, $requests:ident, $new:ident, $oco:ident, $oto:ident, $otoco:ident,
        $opo:ident, $opoco:ident) => {
        fn $name(iceberg: Iceberg) -> [(&'static str, Option<Error>); 14] {
            use spot::$requests::{
                OrderCancelReplace, OrderTest, $new, $oco, $opo, $opoco, $oto, $otoco,
            };
            macro_rules! single_order {
                ($request:expr) => {
                    refusal!($request, iceberg, "LIMIT": type_value time_in_force price iceberg_qty)
                };
            }
            macro_rules! working {
                ($request:expr) => {
                    refusal!($request, iceberg, "LIMIT":
                        working_type working_time_in_force working_price working_iceberg_qty)
                };
            }
            macro_rules! pending {
                ($request:expr) => {
                    refusal!($request, iceberg, "LIMIT":
                        pending_type pending_time_in_force pending_price pending_iceberg_qty)
                };
            }
            macro_rules! pending_above {
                ($request:expr) => {
                    refusal!($request, iceberg, "TAKE_PROFIT_LIMIT":
                        pending_above_type pending_above_time_in_force
                        pending_above_price pending_above_iceberg_qty pending_above_stop_price)
                };
            }
            macro_rules! stop_loss_below {
                ($request:expr) => {
                    $request
                        .pending_below_type("STOP_LOSS")
                        .pending_below_stop_price(Decimal::from(40))
                };
            }
            macro_rules! profit_above {
                ($request:expr) => {
                    $request
                        .pending_above_type("TAKE_PROFIT")
                        .pending_above_stop_price(Decimal::from(60))
                };
            }
            let oto = || then_one!($oto).pending_quantity(Decimal::ONE);
            let sells = || {
                let list = then_pair!($otoco, "BUY", "SELL").pending_quantity(Decimal::ONE);
                stop_loss_below!(list)
            };
            let buys = then_pair!($otoco, "SELL", "BUY")
                .pending_quantity(Decimal::ONE)
                .pending_above_type("STOP_LOSS")
                .pending_above_stop_price(Decimal::from(60));
            let opoco = || stop_loss_below!(then_pair!($opoco, "BUY", "SELL"));
            let oco_sells = oco!($oco, "SELL")
                .below_type("STOP_LOSS")
                .below_stop_price(Decimal::from(40));
            let oco_buys = oco!($oco, "BUY")
                .above_type("STOP_LOSS")
                .above_stop_price(Decimal::from(60));
            let replacement = single!(OrderCancelReplace)
                .cancel_replace_mode("STOP_ON_FAILURE")
                .cancel_order_id(7)
                .cancel_new_client_order_id(id("cancel"));
            [
                ("new order", single_order!(single!($new))),
                ("order test", single_order!(single!(OrderTest))),
                ("cancel-replace", single_order!(replacement)),
                (
                    "OCO above",
                    refusal!(oco_sells, iceberg, "TAKE_PROFIT_LIMIT":
                        above_type above_time_in_force above_price above_iceberg_qty
                        above_stop_price),
                ),
                (
                    "OCO below",
                    refusal!(oco_buys, iceberg, "TAKE_PROFIT_LIMIT":
                        below_type below_time_in_force below_price below_iceberg_qty
                        below_stop_price),
                ),
                ("OTO working", working!(oto())),
                ("OTO pending", pending!(oto())),
                ("OTOCO working", working!(profit_above!(sells()))),
                ("OTOCO above", pending_above!(sells())),
                (
                    "OTOCO below",
                    refusal!(buys, iceberg, "TAKE_PROFIT_LIMIT":
                        pending_below_type pending_below_time_in_force
                        pending_below_price pending_below_iceberg_qty pending_below_stop_price),
                ),
                ("OPO working", working!(then_one!($opo))),
                ("OPO pending", pending!(then_one!($opo))),
                ("OPOCO working", working!(profit_above!(opoco()))),
                ("OPOCO above", pending_above!(opoco())),
            ]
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

/// Every request and leg of both transports gives this answer.
fn assert_answer(iceberg: Iceberg, refusal: Option<&str>) {
    for (transport, results) in [("REST", rest(iceberg)), ("WebSocket", socket(iceberg))] {
        for (place, error) in results {
            let matched = match (&error, refusal) {
                (None, None) => true,
                (Some(Error::Validation(found)), Some(expected)) => *found == expected,
                _ => false,
            };
            assert!(
                matched,
                "{transport} {place} {iceberg:?}: {error:?}, not {refusal:?}"
            );
        }
    }
}

#[test]
fn a_limit_maker_iceberg_needs_no_time_in_force_in_any_request_or_leg() {
    assert_answer(
        Iceberg {
            maker: true,
            time_in_force: None,
        },
        None,
    );
}

#[test]
fn an_iceberg_that_names_a_time_in_force_names_gtc() {
    for maker in [true, false] {
        for (time_in_force, refusal) in [
            ("GTC", None),
            ("IOC", Some("iceberg requires GTC")),
            ("FOK", Some("iceberg requires GTC")),
        ] {
            let time_in_force = Some(time_in_force);
            assert_answer(
                Iceberg {
                    maker,
                    time_in_force,
                },
                refusal,
            );
        }
    }
}

/// The time in force of a `LIMIT_MAKER` leg says nothing of the stop-loss beside it. That is
/// the leg error -1160 explains: <https://developers.binance.com/en/docs/products/spot/errors>.
#[test]
fn the_stop_loss_leg_beside_a_limit_maker_iceberg_still_has_to_be_gtc() {
    macro_rules! answer {
        ($list:ty, $time_in_force:expr) => {
            <$list>::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .list_client_order_id(id("list"))
                .side("SELL")
                .quantity(Decimal::ONE)
                .above_type("LIMIT_MAKER")
                .above_price(Decimal::from(60))
                .above_iceberg_qty(Decimal::new(1, 1))
                .above_client_order_id(id("above"))
                .below_type("STOP_LOSS_LIMIT")
                .below_price(Decimal::from(39))
                .below_stop_price(Decimal::from(40))
                .below_time_in_force($time_in_force)
                .below_iceberg_qty(Decimal::new(2, 1))
                .below_client_order_id(id("below"))
                .build()
                .err()
        };
    }
    for (time_in_force, accepted) in [("GTC", true), ("IOC", false), ("FOK", false)] {
        for error in [
            answer!(spot::rest_requests::OrderListOco, time_in_force),
            answer!(spot::ws_requests::OrderListPlaceOco, time_in_force),
        ] {
            let matched = match error {
                None => accepted,
                Some(Error::Validation("iceberg requires GTC")) => !accepted,
                Some(_) => false,
            };
            assert!(matched, "{time_in_force}: {error:?}");
        }
    }
}

/// The deprecated OCO has no time in force for its `LIMIT_MAKER` leg, although that leg can
/// be an iceberg. Its stop-loss leg can be one only with `GTC`:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place>.
#[test]
fn the_deprecated_oco_asks_gtc_only_of_its_stop_loss_iceberg() {
    macro_rules! answers {
        ($list:ty) => {{
            let list = <$list>::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .list_client_order_id(id("list"))
                .side("SELL")
                .quantity(Decimal::ONE)
                .price(Decimal::from(60))
                .limit_client_order_id(id("limit"))
                .stop_price(Decimal::from(40))
                .stop_client_order_id(id("stop"));
            let stop = list.clone().stop_iceberg_qty(Decimal::new(2, 1));
            let timed = |time_in_force| {
                stop.clone()
                    .stop_limit_price(Decimal::from(39))
                    .stop_limit_time_in_force(time_in_force)
                    .build()
                    .err()
            };
            [
                (
                    list.limit_iceberg_qty(Decimal::new(1, 1)).build().err(),
                    true,
                ),
                (timed("GTC"), true),
                (timed("IOC"), false),
                (timed("FOK"), false),
            ]
        }};
    }
    for (error, accepted) in [
        answers!(spot::rest_requests::OrderOco),
        answers!(spot::ws_requests::OrderListPlace),
    ]
    .into_iter()
    .flatten()
    {
        let matched = match error {
            None => accepted,
            Some(Error::Validation("iceberg requires GTC")) => !accepted,
            Some(_) => false,
        };
        assert!(matched, "{error:?}");
    }
}
