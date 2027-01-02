// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A FIX `NewOrderList <E>` holds only the orders and sides the venue documents:
//! <https://developers.binance.com/en/docs/products/spot/fix-api>, "Supported Order List
//! Types". That table puts the order below before the order above.
#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
use binance_client::{
    Error, Symbol,
    spot::fix::{
        ClientId, CompId, Fields, Header, Precision, Request, RequestKind, Role, Timestamp, Value,
    },
};

const OCO: &str = "1";
const TRIGGERS: &str = "2";
const BUY: &str = "1";
const SELL: &str = "2";

const LIMIT: &[(&str, &str)] = &[("OrdType", "2"), ("TimeInForce", "1")];
const LIMIT_MAKER: &[(&str, &str)] = &[("OrdType", "2"), ("ExecInst", "6")];
const PEGGED_LIMIT_MAKER: &[(&str, &str)] = &[
    ("OrdType", "P"),
    ("ExecInst", "6"),
    ("PegPriceType", "5"),
    ("PegMoveType", "1"),
];
const MARKET: &[(&str, &str)] = &[("OrdType", "1")];
const STOP: &[(&str, &str)] = &[("OrdType", "3")];
const STOP_LIMIT: &[(&str, &str)] = &[("OrdType", "4"), ("TimeInForce", "1")];
const PEGGED_STOP_LIMIT: &[(&str, &str)] = &[
    ("OrdType", "P"),
    ("TimeInForce", "1"),
    ("PegPriceType", "5"),
    ("PegMoveType", "1"),
];

fn code(value: &str) -> Value {
    Value::Code(value.into())
}

/// An order on this side without its quantity or its trigger.
fn unsized_order(side: &str, terms: &[(&str, &str)]) -> Fields {
    let mut order = Fields::new(Role::OrderEntry)
        .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
        .unwrap()
        .with("Side", code(side))
        .unwrap();
    for (name, value) in terms {
        order = order.with(name, code(value)).unwrap();
    }
    if matches!(terms[0].1, "2" | "4") {
        order = order
            .with("Price", Value::Price("30".parse().unwrap()))
            .unwrap();
    }
    order
}

fn sized(order: Fields) -> Fields {
    order
        .with("OrderQty", Value::Quantity("0.125".parse().unwrap()))
        .unwrap()
}

fn plain(side: &str, terms: &[(&str, &str)]) -> Fields {
    sized(unsized_order(side, terms))
}

/// The same order with `ExecInst (18)` `6`.
fn post_only(order: &Fields) -> Fields {
    order.clone().with("ExecInst", code("6")).unwrap()
}

/// The order waits for the last price to go `U`p or `D`own to its trigger price.
fn waiting(order: Fields, direction: &str) -> Fields {
    [
        ("TriggerType", code("4")),
        ("TriggerAction", code("1")),
        ("TriggerPriceType", code("2")),
        ("TriggerPriceDirection", code(direction)),
        ("TriggerPrice", Value::Price("29".parse().unwrap())),
    ]
    .into_iter()
    .fold(order, |order, (name, value)| {
        order.with(name, value).unwrap()
    })
}

fn triggered(side: &str, terms: &[(&str, &str)], direction: &str) -> Fields {
    waiting(plain(side, terms), direction)
}

/// The order trails the last price and states no trigger price.
fn trailing(side: &str, terms: &[(&str, &str)], direction: Option<&str>) -> Fields {
    let order = [
        ("TriggerType", code("4")),
        ("TriggerAction", code("1")),
        ("TriggerPriceType", code("2")),
        ("TriggerTrailingDeltaBips", Value::Integer(100)),
    ]
    .into_iter()
    .fold(plain(side, terms), |order, (name, value)| {
        order.with(name, value).unwrap()
    });
    match direction {
        Some(direction) => order
            .with("TriggerPriceDirection", code(direction))
            .unwrap(),
        None => order,
    }
}

fn list(contingency: &str, opo: bool, orders: &[Fields]) -> Result<Request, Error> {
    let orders = orders.iter().enumerate().map(|(index, order)| {
        let id = ClientId::new(format!("order-{index}")).unwrap();
        order.clone().with("ClOrdID", Value::ClientId(id)).unwrap()
    });
    Request::builder(Role::OrderEntry, RequestKind::NewOrderList)
        .field("ClListID", Value::ClientId(ClientId::new("list").unwrap()))?
        .field("ContingencyType", code(contingency))?
        .field("OPO", Value::Boolean(opo))?
        .field("NoOrders", Value::Group(orders.collect()))?
        .build()
}

/// Every list that can hold this pair: an OCO, an OTOCO behind a working order on either
/// side, and an OPOCO when the pair sells.
fn lists_of_pair(side: &str, below: &Fields, above: &Fields) -> Vec<Result<Request, Error>> {
    let (below, above) = (below.clone(), above.clone());
    let mut lists = vec![list(OCO, false, &[below.clone(), above.clone()])];
    for working in [plain(BUY, LIMIT), plain(SELL, LIMIT_MAKER)] {
        lists.push(list(
            TRIGGERS,
            false,
            &[working, below.clone(), above.clone()],
        ));
    }
    if side == SELL {
        let unsized_leg = |leg: &Fields| without(leg, "OrderQty");
        lists.push(list(
            TRIGGERS,
            true,
            &[plain(BUY, LIMIT), unsized_leg(&below), unsized_leg(&above)],
        ));
    }
    lists
}

fn without(order: &Fields, missing: &str) -> Fields {
    order
        .fields()
        .iter()
        .filter(|field| field.name.as_deref() != Some(missing))
        .fold(Fields::new(Role::OrderEntry), |order, field| {
            order
                .with(field.name.as_deref().unwrap(), field.value.clone())
                .unwrap()
        })
}

/// The refusal of an order without a field that its type needs, with the tag of that field.
const NO_QUANTITY: &str = "FIX order type needs OrderQty 38";
const NO_PRICE: &str = "missing conditional FIX field 44";
const NO_TIME_IN_FORCE: &str = "missing conditional FIX field 59";

fn assert_refused(answer: &Result<Request, Error>, reason: &str) {
    let found = match answer {
        Err(Error::Validation(found)) => Some((*found).to_owned()),
        Err(Error::FixField { tag, reason }) => Some(format!("{reason} {tag}")),
        _ => None,
    };
    assert_eq!(found.as_deref(), Some(reason), "{answer:?}");
}

/// The change log entry of 2024-12-09 names `NewOrderList <E>` among the requests that take
/// each of the six pairs: <https://github.com/binance/binance-spot-api-docs/blob/master/CHANGELOG.md#2024-12-09>.
/// Direction `U` is a stop-loss when it buys and a take-profit when it sells. An order that
/// trails without a direction is a take-profit in the "Supported Order Types" table.
#[test]
fn every_documented_pair_is_accepted_with_its_stop_loss_on_the_documented_side() {
    for (side, stop, profit) in [(BUY, "U", "D"), (SELL, "D", "U")] {
        let stop_losses = [
            triggered(side, STOP, stop),
            triggered(side, STOP_LIMIT, stop),
            triggered(side, PEGGED_STOP_LIMIT, stop),
            trailing(side, STOP, Some(stop)),
        ];
        let profits = [
            plain(side, LIMIT_MAKER),
            plain(side, PEGGED_LIMIT_MAKER),
            triggered(side, STOP, profit),
            triggered(side, STOP_LIMIT, profit),
            triggered(side, PEGGED_STOP_LIMIT, profit),
            trailing(side, STOP, None),
        ];
        for stop_loss in &stop_losses {
            for take_profit in &profits {
                let (documented, exchanged, refusal) = if side == BUY {
                    (
                        lists_of_pair(side, take_profit, stop_loss),
                        lists_of_pair(side, stop_loss, take_profit),
                        "the stop-loss leg of a buy pair must be above",
                    )
                } else {
                    (
                        lists_of_pair(side, stop_loss, take_profit),
                        lists_of_pair(side, take_profit, stop_loss),
                        "the stop-loss leg of a sell pair must be below",
                    )
                };
                for answer in documented {
                    assert!(answer.is_ok(), "{answer:?}");
                }
                for answer in exchanged {
                    assert_refused(&answer, refusal);
                }
            }
        }
    }
}

#[test]
fn a_pair_of_anything_but_one_stop_loss_and_one_profit_is_refused() {
    for (side, stop, profit) in [(BUY, "U", "D"), (SELL, "D", "U")] {
        let stop_loss = triggered(side, STOP, stop);
        let take_profit = triggered(side, STOP, profit);
        for (below, above, reason) in [
            (
                &stop_loss,
                &triggered(side, STOP_LIMIT, stop),
                "a pair needs a LIMIT_MAKER or take-profit leg",
            ),
            (
                &take_profit,
                &plain(side, LIMIT_MAKER),
                "a pair needs a stop-loss leg",
            ),
            (
                &stop_loss,
                &plain(side, LIMIT),
                "a FIX pair takes LIMIT_MAKER, stop-loss and take-profit orders",
            ),
            (
                &plain(side, MARKET),
                &stop_loss,
                "a FIX pair takes LIMIT_MAKER, stop-loss and take-profit orders",
            ),
            (
                &stop_loss,
                // Without its trigger this is a pegged limit order.
                &plain(side, PEGGED_STOP_LIMIT),
                "a FIX pair takes LIMIT_MAKER, stop-loss and take-profit orders",
            ),
        ] {
            for answer in lists_of_pair(side, below, above) {
                assert_refused(&answer, reason);
            }
        }
    }
    for answer in lists_of_pair(BUY, &triggered(SELL, STOP, "D"), &triggered(BUY, STOP, "U")) {
        assert_refused(&answer, "the orders of a FIX pair are on the same side");
    }
}

/// An OTO takes any pending order on either side. The sides of an OPO are fixed.
#[test]
fn an_opo_buys_first_and_then_sells() {
    for (working, pending) in [(BUY, BUY), (BUY, SELL), (SELL, BUY), (SELL, SELL)] {
        let oto = list(
            TRIGGERS,
            false,
            &[plain(working, LIMIT), plain(pending, MARKET)],
        );
        assert!(oto.is_ok(), "{oto:?}");
        let opo = list(
            TRIGGERS,
            true,
            &[plain(working, LIMIT), unsized_order(pending, MARKET)],
        );
        match (working, pending) {
            (BUY, SELL) => assert!(opo.is_ok(), "{opo:?}"),
            (BUY, _) => {
                assert_refused(&opo, "the pending side of an OPO or OPOCO must be SELL");
            }
            _ => assert_refused(&opo, "the working side of an OPO or OPOCO must be BUY"),
        }
    }
    let buys_twice = [
        plain(BUY, LIMIT),
        unsized_order(BUY, LIMIT_MAKER),
        waiting(unsized_order(BUY, STOP), "U"),
    ];
    assert_refused(
        &list(TRIGGERS, true, &buys_twice),
        "the pending side of an OPO or OPOCO must be SELL",
    );
    let pair = [
        waiting(unsized_order(SELL, STOP), "D"),
        unsized_order(SELL, LIMIT_MAKER),
    ];
    assert_refused(
        &list(OCO, true, &pair),
        "a FIX OPO list has ContingencyType 2",
    );
}

#[test]
fn the_working_order_of_a_list_is_a_limit_order() {
    for working in [
        plain(BUY, MARKET),
        triggered(BUY, STOP, "U"),
        triggered(BUY, STOP_LIMIT, "D"),
        triggered(BUY, PEGGED_STOP_LIMIT, "U"),
    ] {
        assert_refused(
            &list(TRIGGERS, false, &[working, plain(SELL, MARKET)]),
            "the working order of a FIX list is LIMIT or LIMIT_MAKER",
        );
    }
    let pegged = list(
        TRIGGERS,
        false,
        &[plain(BUY, PEGGED_LIMIT_MAKER), plain(SELL, MARKET)],
    );
    assert!(pegged.is_ok(), "{pegged:?}");
}

/// "The pending order(s) are placed into the Matching Engine without quantity; the quantity
/// will be based on the received quantity from the working order once it fully fills.":
/// <https://developers.binance.com/en/docs/products/spot/faqs/opo>, which covers FIX.
#[test]
fn only_the_pending_orders_of_an_opo_leave_out_their_quantity() {
    const UNSIZED: &str = "FIX base quantity xor quote spend required";
    const SIZED: &str = "the pending orders of a FIX OPO list state no quantity";
    let opo = list(
        TRIGGERS,
        true,
        &[plain(BUY, LIMIT), unsized_order(SELL, MARKET)],
    )
    .unwrap();
    let header = Header::request(
        CompId::new("CLIENT").unwrap(),
        2,
        Timestamp::from_micros(1_790_471_000_123_456).unwrap(),
    )
    .unwrap();
    let text = opo.encode(&header).unwrap();
    let text = String::from_utf8(text.to_vec()).unwrap();
    assert_eq!(text.matches("\x0138=").count(), 1, "{text}");
    let instrument = Fields::new(Role::MarketData)
        .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
        .unwrap()
        .with("MinPriceIncrement", Value::Price("0.01".parse().unwrap()))
        .unwrap()
        .with("MinQtyIncrement", Value::Quantity("0.001".parse().unwrap()))
        .unwrap();
    let precision = [Precision::from_instrument(&instrument).unwrap()];
    let binary = opo.encode_sbe(&header, &precision).unwrap();
    let binary = binance_client::spot::fix::decode_sbe(Role::OrderEntry, &binary).unwrap();
    let Some(Value::Group(orders)) = binary.field("NoOrders") else {
        unreachable!("the list was built with its orders")
    };
    assert_eq!(
        orders[0].get("OrderQty"),
        Some(&Value::Quantity("0.125".parse().unwrap()))
    );
    assert_eq!(orders[1].get("OrderQty"), None);

    let spend = unsized_order(SELL, MARKET)
        .with("CashOrderQty", Value::Amount("10".parse().unwrap()))
        .unwrap();
    for (flag, orders, reason) in [
        (true, [plain(BUY, LIMIT), plain(SELL, MARKET)], SIZED),
        (true, [plain(BUY, LIMIT), spend], SIZED),
        (
            true,
            [unsized_order(BUY, LIMIT), unsized_order(SELL, MARKET)],
            NO_QUANTITY,
        ),
        (
            false,
            [plain(BUY, LIMIT), unsized_order(SELL, MARKET)],
            UNSIZED,
        ),
    ] {
        assert_refused(&list(TRIGGERS, flag, &orders), reason);
    }
}

/// Every order of every list has to be complete by itself, whatever its place. Each list
/// below is accepted until one of its orders loses one field.
#[test]
fn a_list_is_refused_when_any_one_of_its_orders_lacks_a_field() {
    let buy = plain(BUY, LIMIT);
    let sell = plain(SELL, LIMIT);
    let below = triggered(SELL, STOP_LIMIT, "D");
    let above = triggered(SELL, STOP_LIMIT, "U");
    let unsized_leg = |order: &Fields| without(order, "OrderQty");
    for (name, contingency, opo, orders) in [
        ("OCO", OCO, false, vec![below.clone(), above.clone()]),
        ("OTO", TRIGGERS, false, vec![buy.clone(), sell.clone()]),
        (
            "OTOCO",
            TRIGGERS,
            false,
            vec![buy.clone(), below.clone(), above.clone()],
        ),
        ("OPO", TRIGGERS, true, vec![buy.clone(), unsized_leg(&sell)]),
        (
            "OPOCO",
            TRIGGERS,
            true,
            vec![buy.clone(), unsized_leg(&below), unsized_leg(&above)],
        ),
    ] {
        let complete = list(contingency, opo, &orders);
        assert!(complete.is_ok(), "{name}: {complete:?}");
        for (position, order) in orders.iter().enumerate() {
            for (field, reason) in [
                ("OrderQty", NO_QUANTITY),
                ("Price", NO_PRICE),
                ("TimeInForce", NO_TIME_IN_FORCE),
                (
                    "TriggerPrice",
                    "FIX trigger price or trailing delta required",
                ),
                ("TriggerType", "missing conditional FIX field 1100"),
                ("TriggerAction", "missing conditional FIX field 1101"),
                ("TriggerPriceType", "missing conditional FIX field 1107"),
                (
                    "TriggerPriceDirection",
                    "missing conditional FIX field 1109",
                ),
            ] {
                if order.get(field).is_none() {
                    continue;
                }
                let mut orders = orders.clone();
                orders[position] = without(order, field);
                assert_refused(&list(contingency, opo, &orders), reason);
            }
        }
    }
}

/// The order alone, as a replacement, as the pending order of an OTO and of an OPO, and as
/// the working order of an OTO.
fn placed_outside_a_pair(order: &Fields) -> [Result<Request, Error>; 5] {
    let request = |kind, ids: &[(&str, &str)]| {
        let fields = order.fields().iter().fold(
            Request::builder(Role::OrderEntry, kind),
            |request, field| {
                let name = field.name.as_deref().unwrap();
                request.field(name, field.value.clone()).unwrap()
            },
        );
        ids.iter().fold(fields, |request, (name, id)| {
            request
                .field(name, Value::ClientId(ClientId::new(*id).unwrap()))
                .unwrap()
        })
    };
    [
        request(RequestKind::NewOrderSingle, &[("ClOrdID", "new")]).build(),
        request(
            RequestKind::CancelReplace,
            &[
                ("ClOrdID", "new"),
                ("CancelClOrdID", "cancel"),
                ("OrigClOrdID", "old"),
            ],
        )
        .field("OrderCancelRequestAndNewOrderSingleMode", code("1"))
        .unwrap()
        .build(),
        list(TRIGGERS, false, &[plain(BUY, LIMIT), order.clone()]),
        list(
            TRIGGERS,
            true,
            &[plain(BUY, LIMIT), without(order, "OrderQty")],
        ),
        list(TRIGGERS, false, &[order.clone(), plain(BUY, MARKET)]),
    ]
}

/// Every order message gives this answer about an order that sells, alone and in a list.
fn assert_everywhere(order: &Fields, refusal: Option<&str>) {
    let stop_loss = triggered(SELL, STOP, "D");
    let answers = placed_outside_a_pair(order)
        .into_iter()
        .chain(lists_of_pair(SELL, &stop_loss, order));
    for answer in answers {
        match refusal {
            None => assert!(answer.is_ok(), "{order:?}: {answer:?}"),
            Some(reason) => assert_refused(&answer, reason),
        }
    }
}

/// The same order with a tenth of its quantity on show.
fn iceberg(order: &Fields) -> Fields {
    order
        .clone()
        .with("MaxFloor", Value::Quantity("0.0125".parse().unwrap()))
        .unwrap()
}

/// An order with `MaxFloor (111)` is an iceberg, and error -1160 asks GTC of it:
/// <https://developers.binance.com/en/docs/products/spot/errors>.
#[test]
fn an_iceberg_that_names_a_time_in_force_names_gtc_alone_and_in_a_list() {
    let stop_loss = triggered(SELL, STOP, "D");
    for (terms, in_a_pair) in [(LIMIT_MAKER, true), (LIMIT, false)] {
        for (time_in_force, accepted) in [("1", true), ("3", false), ("4", false)] {
            let order = iceberg(&without(&plain(SELL, terms), "TimeInForce"))
                .with("TimeInForce", code(time_in_force))
                .unwrap();
            let mut answers = Vec::from(placed_outside_a_pair(&order));
            if in_a_pair {
                answers.extend(lists_of_pair(SELL, &stop_loss, &order));
            }
            for answer in answers {
                if accepted {
                    assert!(answer.is_ok(), "{order:?}: {answer:?}");
                } else {
                    assert_refused(&answer, "FIX iceberg requires GTC");
                }
            }
        }
    }
}

/// With `ExecInst (18)` `6` a limit order is a `LIMIT_MAKER`, which is GTC without
/// `TimeInForce (59)`. Every other limit or stop-limit order has to state the field.
#[test]
fn only_a_limit_maker_iceberg_leaves_its_time_in_force_out() {
    const MISSING: Option<&str> = Some(NO_TIME_IN_FORCE);
    for (order, refusal) in [
        (plain(SELL, LIMIT_MAKER), None),
        (plain(SELL, PEGGED_LIMIT_MAKER), None),
        (plain(SELL, LIMIT), MISSING),
        (triggered(SELL, STOP_LIMIT, "U"), MISSING),
        (post_only(&triggered(SELL, STOP_LIMIT, "U")), MISSING),
        // Its trigger makes a pegged order a stop-limit order, whatever else it says.
        (triggered(SELL, PEGGED_LIMIT_MAKER, "U"), MISSING),
    ] {
        assert_everywhere(&iceberg(&without(&order, "TimeInForce")), refusal);
    }
}

/// The order types other APIs call `MARKET`, `STOP_LOSS` and `TAKE_PROFIT`.
fn orders_at_market() -> [Fields; 4] {
    [
        plain(SELL, MARKET),
        triggered(SELL, STOP, "D"),
        triggered(SELL, STOP, "U"),
        trailing(SELL, STOP, None),
    ]
}

/// The FIX page lists `ExecInst (18)` `6` only with `OrdType (40)` `2`, as a `LIMIT_MAKER`, and
/// `P` is the pegged form of it. Were the instruction dropped, the order could take:
/// <https://developers.binance.com/en/docs/products/spot/fix-api>.
#[test]
fn only_a_limit_order_without_a_trigger_is_post_only() {
    const REFUSAL: &str = "FIX ExecInst 6 needs a limit order without a trigger";
    for maker in [LIMIT_MAKER, PEGGED_LIMIT_MAKER] {
        assert_everywhere(&plain(SELL, maker), None);
    }
    let stop_limits = [
        triggered(SELL, STOP_LIMIT, "D"),
        triggered(SELL, STOP_LIMIT, "U"),
        trailing(SELL, STOP_LIMIT, None),
        triggered(SELL, PEGGED_STOP_LIMIT, "D"),
        triggered(SELL, PEGGED_STOP_LIMIT, "U"),
        trailing(SELL, PEGGED_STOP_LIMIT, None),
    ];
    for order in orders_at_market().iter().chain(&stop_limits) {
        assert_everywhere(&post_only(order), Some(REFUSAL));
    }
}

/// `MaxFloor (111)` is the quantity on show on the book, where an order that executes at market
/// never rests: <https://developers.binance.com/en/docs/products/spot/fix-api>.
#[test]
fn a_fix_order_that_executes_at_market_is_no_iceberg_whatever_its_time_in_force() {
    for order in orders_at_market() {
        let gtc = order.clone().with("TimeInForce", code("1")).unwrap();
        for order in [order, gtc] {
            assert_everywhere(
                &iceberg(&order),
                Some("an order that executes at market cannot be an iceberg"),
            );
        }
    }
    for terms in [STOP_LIMIT, PEGGED_STOP_LIMIT] {
        let order = iceberg(&triggered(SELL, terms, "U"));
        // Only a limit order can be the working order of a list, the last of the five.
        let outside_a_pair = placed_outside_a_pair(&order).into_iter().take(4);
        let in_a_pair = lists_of_pair(SELL, &triggered(SELL, STOP, "D"), &order);
        for answer in outside_a_pair.chain(in_a_pair) {
            assert!(answer.is_ok(), "{order:?}: {answer:?}");
        }
    }
}

/// "Supported Order Types" gives the trigger fields to the stop types, and `Price (44)` to the
/// limit types: <https://developers.binance.com/en/docs/products/spot/fix-api>.
#[test]
fn a_fix_order_states_only_the_price_and_trigger_of_its_type() {
    for order in orders_at_market() {
        let priced = order
            .with("Price", Value::Price("30".parse().unwrap()))
            .unwrap();
        assert_everywhere(&priced, Some("FIX market and stop orders have no price"));
    }
    for terms in [MARKET, LIMIT, LIMIT_MAKER] {
        for (name, value) in [
            ("TriggerType", code("4")),
            ("TriggerAction", code("1")),
            ("TriggerPriceType", code("2")),
            ("TriggerPriceDirection", code("U")),
            ("TriggerPrice", Value::Price("29".parse().unwrap())),
            ("TriggerTrailingDeltaBips", Value::Integer(100)),
        ] {
            let order = plain(SELL, terms).with(name, value).unwrap();
            assert_everywhere(&order, Some("FIX trigger needs a stop order type"));
        }
        assert_everywhere(
            &triggered(SELL, terms, "U"),
            Some("FIX trigger needs a stop order type"),
        );
    }
}

/// The FIX page does not say which types may state a time in force that they do not require, nor
/// which take `SOR (25032)`, so the venue answers that.
#[test]
fn what_no_fix_page_rules_out_is_sent_as_given() {
    let alone = |order: Fields| {
        let [answer, ..] = placed_outside_a_pair(&order);
        assert!(answer.is_ok(), "{order:?}: {answer:?}");
    };
    for order in orders_at_market() {
        for time_in_force in ["1", "3", "4"] {
            alone(
                order
                    .clone()
                    .with("TimeInForce", code(time_in_force))
                    .unwrap(),
            );
        }
    }
    let others = [
        plain(SELL, LIMIT),
        plain(SELL, LIMIT_MAKER),
        triggered(SELL, STOP_LIMIT, "D"),
    ];
    for order in orders_at_market().into_iter().chain(others) {
        alone(order.with("SOR", Value::Boolean(true)).unwrap());
    }
}

#[test]
fn a_list_has_the_documented_number_of_orders_and_points_only_at_them() {
    let working = plain(BUY, LIMIT);
    let pending = plain(SELL, MARKET);
    for (contingency, orders) in [
        (OCO, vec![working.clone(); 3]),
        (TRIGGERS, vec![working.clone()]),
        (TRIGGERS, vec![working.clone(); 4]),
    ] {
        assert_refused(
            &list(contingency, false, &orders),
            "documented FIX list size",
        );
    }
    let released_by = |index| {
        let instruction = Fields::new(Role::OrderEntry)
            .with("ListTriggerType", code("3"))
            .unwrap()
            .with("ListTriggerTriggerIndex", Value::Integer(index))
            .unwrap()
            .with("ListTriggerAction", code("1"))
            .unwrap();
        let pending = pending
            .clone()
            .with(
                "NoListTriggeringInstructions",
                Value::Group(vec![instruction]),
            )
            .unwrap();
        list(TRIGGERS, false, &[working.clone(), pending])
    };
    assert!(released_by(0).is_ok());
    for index in [1, 2] {
        assert_refused(
            &released_by(index),
            "FIX list trigger references another leg",
        );
    }
}
