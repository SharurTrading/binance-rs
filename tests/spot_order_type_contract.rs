// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The type of a Spot order decides which fields it has. Only a limit type has a price and
//! can be an iceberg, and only a stop-loss or take-profit type waits for a trigger. REST and
//! the WebSocket API refuse any other field in every request and list leg before sending.
//!
//! "Spot order types" in `docs/spot-coinm-coverage.md` lists the pages behind each rule.
#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
use binance_client::{Decimal, Error, Symbol, spot};

const KINDS: [&str; 7] = [
    "LIMIT",
    "LIMIT_MAKER",
    "MARKET",
    "STOP_LOSS",
    "STOP_LOSS_LIMIT",
    "TAKE_PROFIT",
    "TAKE_PROFIT_LIMIT",
];

/// What an order states beside its type and quantity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Gtc,
    Price,
    StopPrice,
    TrailingDelta,
    Iceberg,
}

#[derive(Clone, Debug)]
struct Order {
    kind: &'static str,
    fields: Vec<Field>,
}

impl Order {
    /// An order with the fields its type requires and no other.
    fn plain(kind: &'static str) -> Self {
        let fields = match kind {
            "LIMIT" => vec![Field::Gtc, Field::Price],
            "LIMIT_MAKER" => vec![Field::Price],
            "MARKET" => vec![],
            "STOP_LOSS" | "TAKE_PROFIT" => vec![Field::StopPrice],
            _ => vec![Field::Gtc, Field::Price, Field::StopPrice],
        };
        Self { kind, fields }
    }
    fn with(mut self, fields: &[Field]) -> Self {
        self.fields.extend(fields);
        self
    }
    fn has(&self, field: Field) -> bool {
        self.fields.contains(&field)
    }
    fn executes_at_market(&self) -> bool {
        matches!(self.kind, "MARKET" | "STOP_LOSS" | "TAKE_PROFIT")
    }
    fn waits(&self) -> bool {
        !matches!(self.kind, "LIMIT" | "LIMIT_MAKER" | "MARKET")
    }
    fn is_stop_loss(&self) -> bool {
        matches!(self.kind, "STOP_LOSS" | "STOP_LOSS_LIMIT")
    }
    /// The side of a pair that takes this order above, and the side that takes it below.
    fn sides(&self) -> (&'static str, &'static str) {
        if self.is_stop_loss() {
            ("BUY", "SELL")
        } else {
            ("SELL", "BUY")
        }
    }
    /// The type of the order beside it in a pair.
    fn partner(&self) -> &'static str {
        if self.is_stop_loss() {
            "TAKE_PROFIT"
        } else {
            "STOP_LOSS"
        }
    }
}

fn id(text: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(text).unwrap()
}

/// What building the request refuses once the named setters state the order. A request
/// without trigger setters gets no order that has a trigger.
macro_rules! refusal {
    ($request:expr, $order:expr, $kind:ident $time_in_force:ident $price:ident $iceberg:ident
        $([$stop:ident $trailing:ident])?) => {{
        let order: &Order = $order;
        let mut request = $request.$kind(order.kind);
        if order.has(Field::Gtc) {
            request = request.$time_in_force("GTC");
        }
        if order.has(Field::Price) {
            request = request.$price(Decimal::from(50));
        }
        if order.has(Field::Iceberg) {
            request = request.$iceberg(Decimal::new(1, 1));
        }
        $(if order.has(Field::StopPrice) {
            request = request.$stop(Decimal::from(40));
        }
        if order.has(Field::TrailingDelta) {
            request = request.$trailing(100.into());
        })?
        request.build().err()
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

/// An OCO whose two orders have no type yet.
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

/// A list whose working order has no type yet, without the orders that follow it.
macro_rules! triggering {
    ($list:ident, $working_side:expr) => {
        $list::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .list_client_order_id(id("list"))
            .working_side($working_side)
            .working_client_order_id(id("working"))
            .working_quantity(Decimal::ONE)
    };
}

/// A `LIMIT_MAKER` that buys, and then a sale that has no type yet.
macro_rules! then_one {
    ($list:ident) => {
        triggering!($list, "BUY")
            .working_type("LIMIT_MAKER")
            .working_price(Decimal::from(50))
            .pending_side("SELL")
            .pending_client_order_id(id("pending"))
    };
}

/// A `LIMIT_MAKER`, and then a pair on this side whose two orders have no type yet.
macro_rules! then_pair {
    ($list:ident, $side:expr) => {
        triggering!($list, if $side == "BUY" { "SELL" } else { "BUY" })
            .working_type("LIMIT_MAKER")
            .working_price(Decimal::from(50))
            .pending_side($side)
            .pending_above_client_order_id(id("above"))
            .pending_below_client_order_id(id("below"))
    };
}

/// The result of placing the order as each leg of a pair that takes its type, through one
/// transport.
macro_rules! pair_legs {
    ($name:ident, $requests:ident, $oco:ident, $otoco:ident, $opoco:ident) => {
        fn $name(order: &Order) -> [(&'static str, Option<Error>); 5] {
            use spot::$requests::{$oco, $opoco, $otoco};
            macro_rules! pending_above {
                ($request:expr) => {{
                    let request = $request
                        .pending_below_type(order.partner())
                        .pending_below_stop_price(Decimal::from(30));
                    refusal!(request, order,
                        pending_above_type pending_above_time_in_force
                        pending_above_price pending_above_iceberg_qty
                        [pending_above_stop_price pending_above_trailing_delta])
                }};
            }
            macro_rules! pending_below {
                ($request:expr) => {{
                    let request = $request
                        .pending_above_type(order.partner())
                        .pending_above_stop_price(Decimal::from(60));
                    refusal!(request, order,
                        pending_below_type pending_below_time_in_force
                        pending_below_price pending_below_iceberg_qty
                        [pending_below_stop_price pending_below_trailing_delta])
                }};
            }
            let (above, below) = order.sides();
            let oco_above = oco!($oco, above)
                .below_type(order.partner())
                .below_stop_price(Decimal::from(30));
            let oco_below = oco!($oco, below)
                .above_type(order.partner())
                .above_stop_price(Decimal::from(60));
            let otoco = |side| then_pair!($otoco, side).pending_quantity(Decimal::ONE);
            let opoco = then_pair!($opoco, "SELL");
            [
                (
                    "OCO above",
                    refusal!(oco_above, order,
                        above_type above_time_in_force above_price above_iceberg_qty
                        [above_stop_price above_trailing_delta]),
                ),
                (
                    "OCO below",
                    refusal!(oco_below, order,
                        below_type below_time_in_force below_price below_iceberg_qty
                        [below_stop_price below_trailing_delta]),
                ),
                ("OTOCO above", pending_above!(otoco(above))),
                ("OTOCO below", pending_below!(otoco(below))),
                if order.is_stop_loss() {
                    ("OPOCO below", pending_below!(opoco))
                } else {
                    ("OPOCO above", pending_above!(opoco))
                },
            ]
        }
    };
}
pair_legs!(
    rest_pair_legs,
    rest_requests,
    OrderListOco,
    OrderListOtoco,
    OrderListOpoco
);
pair_legs!(
    socket_pair_legs,
    ws_requests,
    OrderListPlaceOco,
    OrderListPlaceOtoco,
    OrderListPlaceOpoco
);

/// The result of placing the order through one transport's every request and leg that takes
/// its type. `$pair_legs` answers for the legs of a pair.
macro_rules! placements {
    ($name:ident, $pair_legs:ident, $requests:ident, $new:ident, $sor:ident, $oto:ident,
        $opo:ident) => {
        fn $name(order: &Order) -> Vec<(&'static str, Option<Error>)> {
            use spot::$requests::{
                OrderCancelReplace, OrderTest, SorOrderTest, $new, $opo, $oto, $sor,
            };
            macro_rules! single_order {
                ($request:expr) => {
                    refusal!($request, order, type_value time_in_force price iceberg_qty
                        [stop_price trailing_delta])
                };
            }
            macro_rules! routed {
                ($request:expr) => {
                    refusal!($request, order, type_value time_in_force price iceberg_qty)
                };
            }
            macro_rules! pending {
                ($request:expr) => {
                    refusal!($request, order,
                        pending_type pending_time_in_force pending_price pending_iceberg_qty
                        [pending_stop_price pending_trailing_delta])
                };
            }
            let replacement = single!(OrderCancelReplace)
                .cancel_replace_mode("STOP_ON_FAILURE")
                .cancel_order_id(7)
                .cancel_new_client_order_id(id("cancel"));
            let mut results = vec![
                ("new order", single_order!(single!($new))),
                ("order test", single_order!(single!(OrderTest))),
                ("cancel-replace", single_order!(replacement)),
                (
                    "OTO pending",
                    pending!(then_one!($oto).pending_quantity(Decimal::ONE)),
                ),
                ("OPO pending", pending!(then_one!($opo))),
            ];
            let trigger = order.has(Field::StopPrice) || order.has(Field::TrailingDelta);
            if matches!(order.kind, "LIMIT" | "MARKET") && !trigger {
                results.extend([
                    ("SOR", routed!(single!($sor))),
                    ("SOR test", routed!(single!(SorOrderTest))),
                ]);
            }
            if matches!(order.kind, "LIMIT" | "LIMIT_MAKER") && !trigger {
                let list = triggering!($oto, "BUY")
                    .pending_type("MARKET")
                    .pending_side("SELL")
                    .pending_client_order_id(id("pending"))
                    .pending_quantity(Decimal::ONE);
                results.push((
                    "OTO working",
                    refusal!(list, order,
                        working_type working_time_in_force working_price working_iceberg_qty),
                ));
            }
            if !matches!(order.kind, "LIMIT" | "MARKET") {
                results.extend($pair_legs(order));
            }
            results
        }
    };
}
placements!(
    rest,
    rest_pair_legs,
    rest_requests,
    NewOrder,
    SorOrder,
    OrderListOto,
    OrderListOpo
);
placements!(
    socket,
    socket_pair_legs,
    ws_requests,
    OrderPlace,
    SorOrderPlace,
    OrderListPlaceOto,
    OrderListPlaceOpo
);

/// Every request and leg of both transports gives this answer.
fn assert_answer(order: &Order, refusal: Option<&str>) {
    for (transport, results) in [("REST", rest(order)), ("WebSocket", socket(order))] {
        for (place, error) in results {
            let matched = match (&error, refusal) {
                (None, None) => true,
                (Some(Error::Validation(found)), Some(expected)) => *found == expected,
                _ => false,
            };
            assert!(
                matched,
                "{transport} {place} {order:?}: {error:?}, not {refusal:?}"
            );
        }
    }
}

/// Only the SOR page says which types may state a time in force that they do not require, so
/// elsewhere that stays the venue's answer.
#[test]
fn an_order_with_the_fields_of_its_type_is_accepted_and_may_say_gtc() {
    for kind in KINDS {
        assert_answer(&Order::plain(kind), None);
        if kind != "MARKET" {
            assert_answer(&Order::plain(kind).with(&[Field::Gtc]), None);
        }
    }
    let timed = Order::plain("MARKET").with(&[Field::Gtc]);
    for (place, error) in rest(&timed).into_iter().chain(socket(&timed)) {
        if place.starts_with("SOR") {
            assert!(
                matches!(
                    error,
                    Some(Error::Validation("SOR time in force needs a LIMIT order"))
                ),
                "{place}: {error:?}"
            );
        } else {
            assert!(error.is_none(), "{place}: {error:?}");
        }
    }
}

/// Without a limit type the order executes at any price, so its price would not protect it.
#[test]
fn only_a_limit_type_has_a_price() {
    for (kind, refusal) in [
        ("MARKET", "MARKET price/peg"),
        ("STOP_LOSS", "STOP_LOSS and TAKE_PROFIT have no price"),
        ("TAKE_PROFIT", "STOP_LOSS and TAKE_PROFIT have no price"),
    ] {
        let priced = Order::plain(kind).with(&[Field::Price]);
        assert_answer(&priced, Some(refusal));
    }
}

/// An order of any other type does not wait, so its trigger would not hold it back.
#[test]
fn only_a_stop_loss_or_take_profit_type_has_a_trigger() {
    const REFUSAL: &str = "a trigger needs a stop-loss or take-profit type";
    for kind in KINDS {
        let refusal = (!Order::plain(kind).waits()).then_some(REFUSAL);
        for trigger in [
            &[Field::StopPrice][..],
            &[Field::TrailingDelta],
            &[Field::StopPrice, Field::TrailingDelta],
        ] {
            assert_answer(&Order::plain(kind).with(trigger), refusal);
        }
    }
}

/// An iceberg shows a part of its quantity on the book, and an order that executes at market
/// never rests there. Saying `GTC` does not change that, although the tables of the order lists
/// leave the type open: "Where the pages leave the iceberg type open" in
/// `docs/spot-coinm-coverage.md`.
#[test]
fn only_a_limit_type_is_an_iceberg() {
    const REFUSAL: &str = "an order that executes at market cannot be an iceberg";
    for kind in KINDS {
        let refusal = Order::plain(kind).executes_at_market().then_some(REFUSAL);
        for fields in [&[Field::Iceberg][..], &[Field::Iceberg, Field::Gtc]] {
            assert_answer(&Order::plain(kind).with(fields), refusal);
        }
    }
}

/// The stop-loss order of the deprecated OCO is a `STOP_LOSS_LIMIT` only with
/// `stopLimitPrice`, and `stopIcebergQty` is for that type:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-oco>.
#[test]
fn the_stop_loss_order_of_the_deprecated_oco_is_an_iceberg_only_with_a_limit_price() {
    macro_rules! answers {
        ($list:ty) => {{
            let iceberg = <$list>::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .list_client_order_id(id("list"))
                .side("SELL")
                .quantity(Decimal::ONE)
                .price(Decimal::from(60))
                .limit_client_order_id(id("limit"))
                .stop_price(Decimal::from(40))
                .stop_client_order_id(id("stop"))
                .stop_iceberg_qty(Decimal::new(2, 1));
            let timed = iceberg.clone().stop_limit_time_in_force("GTC");
            let limited = timed.clone().stop_limit_price(Decimal::from(39));
            [
                (iceberg.build().err(), false),
                (timed.build().err(), false),
                (limited.build().err(), true),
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
            Some(Error::Validation("an order that executes at market cannot be an iceberg")) => {
                !accepted
            }
            Some(_) => false,
        };
        assert!(matched, "{error:?}");
    }
}
