// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The documented conditional amounts of order replies, and the bracket amounts that the
//! catalog calls integers, are exact fields, so a malformed one is refused and a fraction is
//! kept. `response_shapes_contract.rs` and `stream_shapes_contract.rs` check the same for
//! every number an official example states.
//!
//! Sources (checked 2027-01-02):
//! - Conditional fields of Spot order replies, order lists included:
//!   <https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#conditional-fields-in-order-responses>
//! - Prevented matches: <https://github.com/binance/binance-spot-api-docs/blob/master/faqs/stp_faq.md>
//! - SBE templates 302, 311, 315 and 317:
//!   <https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_6.xml>
//! - Portfolio Margin cancellation:
//!   <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade>
//! - Leverage brackets:
//!   <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/account#notional-and-leverage-brackets>,
//!   <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams/market#contract-info-stream>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]

use binance_client::{
    Decimal,
    advanced_trading::portfolio_margin::rest_models::{
        self as portfolio_margin, CancelMarginAccountAllOpenOrdersOnASymbolResponseItem as Member,
    },
    coinm::{rest_models as coinm_rest, stream_models as coinm},
    spot::{rest_models as rest, sbe, wire::BatchResult, ws_models as ws},
    usdm::{rest_models as usdm, stream_models as usdm_streams},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn decimal(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

/// An order report with the conditional fields at the values the table shows.
fn report() -> Value {
    json!({
        "symbol": "BTCUSDT",
        "orderId": 28,
        "orderListId": -1,
        "clientOrderId": "6gCrw2kRUAF9CvJDGP16IP",
        "transactTime": 1_507_725_176_595_i64,
        "price": "23400.00000000",
        "origQty": "10.00000000",
        "executedQty": "0.00000000",
        "origQuoteOrderQty": "0.000000",
        "cummulativeQuoteQty": "0.00000000",
        "status": "NEW",
        "timeInForce": "GTC",
        "type": "STOP_LOSS_LIMIT",
        "side": "SELL",
        "selfTradePreventionMode": "NONE",
        "icebergQty": "0.00000000",
        "preventedMatchId": 0,
        "preventedQuantity": "1.200000",
        "stopPrice": "23500.00000000",
        "strategyId": 37_463_720,
        "strategyType": 1_000_000,
        "trailingDelta": 10,
        "trailingTime": -1,
        "usedSor": true,
        "workingFloor": "SOR",
        "pegPriceType": "PRIMARY_PEG",
        "pegOffsetType": "PRICE_LEVEL",
        "pegOffsetValue": 5,
        "peggedPrice": "87523.83710000",
        "expiryReason": "INSUFFICIENT_LIQUIDITY"
    })
}

/// The same report as a cancellation states it.
fn cancelled() -> Value {
    let mut body = report();
    body["origClientOrderId"] = json!("E6APeyTJvkMvLMYMqu1KQ4");
    body
}

fn fill() -> Value {
    json!({
        "matchType": "ONE_PARTY_TRADE_REPORT",
        "price": "28000.00000000",
        "qty": "0.50000000",
        "commission": "0.00010000",
        "commissionAsset": "BNB",
        "tradeId": -1,
        "allocId": 0
    })
}

fn prevented_match() -> Value {
    json!({
        "preventedMatchId": 2,
        "makerSymbol": "BTCUSDT",
        "makerOrderId": 4,
        "price": "1.000000",
        "takerPreventedQuantity": "3.000000",
        "makerPreventedQuantity": "8.100000"
    })
}

fn list_of(report: &Value) -> Value {
    json!({
        "orderListId": 1,
        "contingencyType": "OCO",
        "listStatusType": "EXEC_STARTED",
        "listOrderStatus": "EXECUTING",
        "listClientOrderId": "lH1YDkuQKWiXVXHPSKYEIp",
        "transactionTime": 1_710_485_608_839_i64,
        "symbol": "BTCUSDT",
        "orders": [
            {"symbol": "BTCUSDT", "orderId": 28, "clientOrderId": "6gCrw2kRUAF9CvJDGP16IP"}
        ],
        "orderReports": [report]
    })
}

fn same(body: &Value) -> Value {
    body.clone()
}

fn rows_of(body: &Value) -> Value {
    json!([body])
}

fn decodes<T: DeserializeOwned>(body: Value) -> bool {
    serde_json::from_value::<T>(body).is_ok()
}

/// A reply model and the body of that reply that carries one order report.
type Reply = (&'static str, fn(&Value) -> Value, fn(Value) -> bool);

fn placements() -> [Reply; 16] {
    [
        ("newOrder", same, decodes::<rest::NewOrderResponse>),
        ("sorOrder", same, decodes::<rest::SorOrderResponse>),
        ("orderOco", list_of, decodes::<rest::OrderOcoResponse>),
        (
            "orderListOco",
            list_of,
            decodes::<rest::OrderListOcoResponse>,
        ),
        (
            "orderListOto",
            list_of,
            decodes::<rest::OrderListOtoResponse>,
        ),
        (
            "orderListOtoco",
            list_of,
            decodes::<rest::OrderListOtocoResponse>,
        ),
        (
            "orderListOpo",
            list_of,
            decodes::<rest::OrderListOpoResponse>,
        ),
        (
            "orderListOpoco",
            list_of,
            decodes::<rest::OrderListOpocoResponse>,
        ),
        ("order.place", same, decodes::<ws::OrderPlaceResponse>),
        (
            "sor.order.place",
            rows_of,
            decodes::<ws::SorOrderPlaceResponse>,
        ),
        (
            "orderList.place",
            list_of,
            decodes::<ws::OrderListPlaceResponse>,
        ),
        (
            "orderList.place.oco",
            list_of,
            decodes::<ws::OrderListPlaceOcoResponse>,
        ),
        (
            "orderList.place.oto",
            list_of,
            decodes::<ws::OrderListPlaceOtoResponse>,
        ),
        (
            "orderList.place.otoco",
            list_of,
            decodes::<ws::OrderListPlaceOtocoResponse>,
        ),
        (
            "orderList.place.opo",
            list_of,
            decodes::<ws::OrderListPlaceOpoResponse>,
        ),
        (
            "orderList.place.opoco",
            list_of,
            decodes::<ws::OrderListPlaceOpocoResponse>,
        ),
    ]
}

#[test]
fn a_malformed_conditional_amount_is_refused_in_every_spot_placement_reply() {
    let mut delivered = Vec::new();
    for (operation, body, decodes) in placements() {
        assert!(decodes(body(&report())), "{operation}");
        for name in [
            "stopPrice",
            "icebergQty",
            "preventedQuantity",
            "peggedPrice",
        ] {
            let mut malformed = report();
            malformed[name] = json!("garbage");
            if decodes(body(&malformed)) {
                delivered.push(format!("{operation} {name}"));
            }
        }
    }
    assert!(delivered.is_empty(), "{delivered:?}");
}

#[test]
fn a_malformed_fill_or_prevented_match_is_refused_in_every_spot_placement_reply() {
    let mut delivered = Vec::new();
    for (operation, body, decodes) in placements() {
        for (group, row, amounts) in [
            ("fills", fill(), ["price", "qty", "commission"]),
            (
                "preventedMatches",
                prevented_match(),
                ["price", "takerPreventedQuantity", "makerPreventedQuantity"],
            ),
        ] {
            let mut full = report();
            full[group] = json!([row]);
            assert!(decodes(body(&full)), "{operation} {group}");
            for name in amounts {
                full[group] = json!([row]);
                full[group][0][name] = json!("garbage");
                if decodes(body(&full)) {
                    delivered.push(format!("{operation} {group} {name}"));
                }
            }
        }
    }
    assert!(delivered.is_empty(), "{delivered:?}");
}

/// A member that cannot be read stays in its place as unreadable evidence.
#[test]
fn a_malformed_conditional_amount_makes_a_cancelled_member_unreadable() {
    for name in [
        "stopPrice",
        "icebergQty",
        "preventedQuantity",
        "peggedPrice",
    ] {
        let mut malformed = cancelled();
        malformed[name] = json!("garbage");
        for member in [malformed.clone(), list_of(&malformed)] {
            let body = json!([cancelled(), member]);
            let reply: rest::DeleteOpenOrdersResponse =
                serde_json::from_value(body.clone()).unwrap();
            assert!(
                matches!(
                    reply.as_slice(),
                    [BatchResult::Success(_), BatchResult::Unknown(_)]
                ),
                "openOrders {name}"
            );
            let reply: ws::OpenOrdersCancelAllResponse = serde_json::from_value(body).unwrap();
            assert!(
                matches!(
                    reply.as_slice(),
                    [BatchResult::Success(_), BatchResult::Unknown(_)]
                ),
                "openOrders.cancelAll {name}"
            );
        }
    }
}

#[test]
fn a_malformed_prevented_quantity_or_related_order_is_refused() {
    let query = |quantity: &str| {
        json!([{
            "symbol": "BTCUSDT", "preventedMatchId": 8, "takerOrderId": 12, "makerOrderId": 10,
            "tradeGroupId": 1, "selfTradePreventionMode": "EXPIRE_BOTH", "price": "50.00000000",
            "takerPreventedQuantity": quantity, "makerPreventedQuantity": "10.00000000",
            "transactTime": 1_663_190_634_060_i64
        }])
    };
    assert!(!decodes::<rest::MyPreventedMatchesResponse>(query(
        "garbage"
    )));
    assert!(!decodes::<ws::MyPreventedMatchesResponse>(query("garbage")));
    let rest: rest::MyPreventedMatchesResponse =
        serde_json::from_value(query("1.00000000")).unwrap();
    let ws: ws::MyPreventedMatchesResponse = serde_json::from_value(query("1.00000000")).unwrap();
    assert_eq!(rest[0].taker_prevented_quantity, Some(Decimal::ONE));
    assert_eq!(ws[0].taker_prevented_quantity, Some(Decimal::ONE));

    let amend = json!({"relatedOrders": [{"orderId": 9, "price": "garbage"}]});
    assert!(!decodes::<rest::OrderAmendKeepPriorityResponse>(
        amend.clone()
    ));
    assert!(!decodes::<ws::OrderAmendKeepPriorityResponse>(amend));
}

/// The typed values, and nothing left in `extra`.
macro_rules! assert_conditional {
    ($order:expr) => {{
        let order = $order;
        assert_eq!(order.stop_price, Some(decimal("23500")));
        assert_eq!(order.iceberg_qty, Some(Decimal::ZERO));
        assert_eq!(order.prevented_quantity, Some(decimal("1.2")));
        assert_eq!(order.pegged_price, Some(decimal("87523.8371")));
        assert_eq!(order.prevented_match_id, Some(0));
        assert_eq!(order.strategy_id, Some(37_463_720));
        assert_eq!(order.strategy_type, Some(1_000_000));
        assert_eq!(order.trailing_delta, Some(10));
        assert_eq!(order.trailing_time, Some(-1));
        assert_eq!(order.used_sor, Some(true));
        assert_eq!(order.peg_price_type.as_deref(), Some("PRIMARY_PEG"));
        assert_eq!(order.peg_offset_type.as_deref(), Some("PRICE_LEVEL"));
        assert_eq!(order.peg_offset_value, Some(5));
        assert_eq!(*order.extra.as_value(), json!({}));
    }};
}

fn read<T: DeserializeOwned>(body: Value) -> T {
    serde_json::from_value(body).unwrap()
}

#[test]
fn rest_and_websocket_replies_type_the_same_conditional_fields() {
    assert_conditional!(read::<rest::NewOrderResponse>(report()));
    assert_conditional!(read::<ws::OrderPlaceResponse>(report()));
    assert_conditional!(read::<rest::SorOrderResponse>(report()));
    let ws::SorOrderPlaceResponse::Multiple(rows) = read(rows_of(&report())) else {
        panic!("an array is the documented SOR reply");
    };
    assert_conditional!(&rows[0]);

    let list = list_of(&report());
    let oco: rest::OrderListOcoResponse = read(list.clone());
    assert_conditional!(&oco.order_reports.unwrap()[0]);
    let legacy: rest::OrderOcoResponse = read(list.clone());
    assert_conditional!(&legacy.order_reports.unwrap()[0]);
    let oco: ws::OrderListPlaceOcoResponse = read(list);
    assert_conditional!(&oco.order_reports.unwrap()[0]);

    let members = json!([cancelled(), list_of(&cancelled())]);
    let rest: rest::DeleteOpenOrdersResponse = read(members.clone());
    let [
        BatchResult::Success(rest::DeleteOpenOrdersResponseItem::Order(order)),
        BatchResult::Success(rest::DeleteOpenOrdersResponseItem::OrderList(list)),
    ] = rest.as_slice()
    else {
        panic!("one order and one order list");
    };
    assert_conditional!(order);
    assert_conditional!(&list.order_reports[0]);
    let ws: ws::OpenOrdersCancelAllResponse = read(members);
    let [
        BatchResult::Success(ws::OpenOrdersCancelAllResponseItem::Order(order)),
        BatchResult::Success(ws::OpenOrdersCancelAllResponseItem::OrderList(list)),
    ] = ws.as_slice()
    else {
        panic!("one order and one order list");
    };
    assert_conditional!(order);
    assert_conditional!(&list.order_reports[0]);
}

#[test]
fn portfolio_margin_replies_type_iceberg_and_attached_order_amounts() {
    let list = |quantity: &str| {
        let mut body = cancelled();
        body["icebergQty"] = json!(quantity);
        json!([list_of(&body)])
    };
    let refused: Vec<Member> = read(list("garbage"));
    assert!(matches!(refused.as_slice(), [Member::Unknown(_)]));
    let reply: Vec<Member> = read(list("0.017083"));
    let [Member::OrderList(list)] = reply.as_slice() else {
        panic!("an order list");
    };
    assert_eq!(list.order_reports[0].iceberg_qty, Some(decimal("0.017083")));

    let algo = json!({
        "clientAlgoId": "6B2I9XVcJpCjqPAJ4YoFX7", "symbol": "BNBUSDT", "icebergQuantity": null,
        "tpTriggerPrice": "760.000", "tpPrice": "761.000", "slTriggerPrice": "740.000",
        "slPrice": "739.000", "tpOrderType": "", "actualOrderId": "", "actualPrice": "0.00000"
    });
    let order: portfolio_margin::QueryCurrentUmOpenAlgoOrderResponse = read(algo.clone());
    let open: portfolio_margin::QueryAllCurrentUmOpenAlgoOrdersResponse = read(json!([algo]));
    let past: portfolio_margin::QueryUmAlgoOrderHistoryResponse = read(json!([algo]));
    macro_rules! assert_attached {
        ($order:expr) => {{
            let order = $order;
            assert_eq!(order.iceberg_quantity, None);
            assert_eq!(order.tp_trigger_price, Some(decimal("760")));
            assert_eq!(order.tp_price, Some(decimal("761")));
            assert_eq!(order.sl_trigger_price, Some(decimal("740")));
            assert_eq!(order.sl_price, Some(decimal("739")));
            assert_eq!(order.actual_price, Some(Decimal::ZERO));
            assert_eq!(*order.extra.as_value(), json!({}));
        }};
    }
    assert_attached!(&order);
    assert_attached!(&open[0]);
    assert_attached!(&past[0]);
    for name in [
        "icebergQuantity",
        "tpTriggerPrice",
        "tpPrice",
        "slTriggerPrice",
        "slPrice",
    ] {
        let mut malformed = algo.clone();
        malformed[name] = json!("garbage");
        let rows = json!([malformed]);
        assert!(
            !decodes::<portfolio_margin::QueryCurrentUmOpenAlgoOrderResponse>(malformed)
                && !decodes::<portfolio_margin::QueryAllCurrentUmOpenAlgoOrdersResponse>(
                    rows.clone()
                )
                && !decodes::<portfolio_margin::QueryUmAlgoOrderHistoryResponse>(rows),
            "{name}"
        );
    }
    let placed = json!({
        "algoId": 1, "clientAlgoId": "a", "symbol": "BNBUSDT", "icebergQuantity": "garbage"
    });
    assert!(!decodes::<portfolio_margin::NewUmAlgoOrderResponse>(placed));
}

/// No Portfolio Margin page prints the text "null" for the reserved `icebergQuantity`. The
/// [USDⓈ-M catalog](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#new-algo-order)
/// prints it for the same field of the same order, so it costs no reply here either.
#[test]
fn a_printed_null_iceberg_quantity_costs_no_portfolio_margin_algo_reply() {
    let order = |iceberg: Value| {
        json!({
            "algoId": 1, "clientAlgoId": "a", "algoType": "CONDITIONAL", "orderType": "STOP",
            "symbol": "BNBUSDT", "side": "SELL", "algoStatus": "NEW", "icebergQuantity": iceberg,
        })
    };
    let amounts = |iceberg: Value| -> [Option<Decimal>; 4] {
        fn read<T: DeserializeOwned>(reply: Value) -> T {
            serde_json::from_value(reply).unwrap()
        }
        let (one, rows) = (order(iceberg.clone()), json!([order(iceberg)]));
        [
            read::<portfolio_margin::NewUmAlgoOrderResponse>(one.clone()).iceberg_quantity,
            read::<portfolio_margin::QueryCurrentUmOpenAlgoOrderResponse>(one).iceberg_quantity,
            read::<portfolio_margin::QueryAllCurrentUmOpenAlgoOrdersResponse>(rows.clone())[0]
                .iceberg_quantity,
            read::<portfolio_margin::QueryUmAlgoOrderHistoryResponse>(rows)[0].iceberg_quantity,
        ]
    };
    assert_eq!(amounts(json!("null")), [None; 4]);
    assert_eq!(amounts(Value::Null), [None; 4]);
    assert_eq!(amounts(json!("0.005")), [Some(decimal("0.005")); 4]);
}

/// The catalog page shows `preventedMatchId` as the text "null" and declares text. The earlier page
/// shows a null, and every page that shows an id shows an integer, so both forms are read.
#[test]
fn an_order_that_self_trade_prevention_expired_is_read_on_portfolio_margin() {
    fn ids<T: DeserializeOwned>(
        row: impl Fn(Value) -> Value,
        read: impl Fn(T) -> (Option<i64>, Option<Decimal>),
    ) {
        let order = |id: Value| {
            serde_json::from_value::<T>(row(json!({
                "clientOrderId": "ZwfQzuDIGpceVhKW5DvCmO", "orderId": 213_205_622,
                "symbol": "BNBBTC", "side": "SELL", "type": "LIMIT", "timeInForce": "GTC",
                "price": "0.00493630", "origQty": "0.30000000", "executedQty": "0.00000000",
                "status": "EXPIRED_IN_MATCH", "selfTradePreventionMode": "EXPIRE_TAKER",
                "preventedMatchId": id, "preventedQuantity": "0.30000000",
            })))
            .map(&read)
        };
        let quantity = Some(decimal("0.3"));
        assert_eq!(order(json!(3)).unwrap(), (Some(3), quantity));
        assert_eq!(order(json!("3")).unwrap(), (Some(3), quantity));
        assert_eq!(order(Value::Null).unwrap(), (None, quantity));
        // The pages print this text as the example of an order that prevented no match.
        assert_eq!(order(json!("null")).unwrap(), (None, quantity));
        for malformed in [json!("garbage"), json!(""), json!(1.5), json!(true)] {
            assert!(order(malformed.clone()).is_err(), "{malformed}");
        }
    }
    ids::<portfolio_margin::QueryMarginAccountOrderResponse>(
        |order| order,
        |order| (order.prevented_match_id, order.prevented_quantity),
    );
    ids::<portfolio_margin::QueryCurrentMarginOpenOrderResponse>(
        |order| json!([order]),
        |orders| (orders[0].prevented_match_id, orders[0].prevented_quantity),
    );
    ids::<portfolio_margin::QueryAllMarginAccountOrdersResponse>(
        |order| json!([order]),
        |orders| (orders[0].prevented_match_id, orders[0].prevented_quantity),
    );
}

/// The corpus frame of a template with every optional field and group present.
fn populated<T: DeserializeOwned>(template: u64) -> T {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let case = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| {
            case["protocol"] == "api"
                && case["template_id"] == template
                && case["mode"] == "populated"
        })
        .unwrap();
    let text = case["hex"].as_str().unwrap().as_bytes();
    let bytes: Vec<u8> = text
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    sbe::decode_api(&bytes).unwrap()
}

#[test]
fn sbe_replies_type_fills_prevented_matches_test_rates_and_related_orders() {
    let cent = Some(decimal("0.01"));
    macro_rules! assert_groups {
        ($report:expr) => {{
            let report = $report;
            let fill = &report.fills.as_ref().unwrap()[0];
            assert_eq!([fill.price, fill.qty, fill.commission], [cent; 3]);
            let prevented = &report.prevented_matches.as_ref().unwrap()[0];
            assert_eq!(
                [
                    prevented.price,
                    prevented.taker_prevented_quantity,
                    prevented.maker_prevented_quantity
                ],
                [cent; 3]
            );
        }};
    }
    assert_groups!(&populated::<rest::SorOrderResponse>(302));
    let ws::SorOrderPlaceResponse::Single(order) = populated(302) else {
        panic!("template 302 is one order");
    };
    assert_groups!(&order);
    let list: rest::OrderListOcoResponse = populated(311);
    assert_groups!(&list.order_reports.unwrap()[0]);
    let list: ws::OrderListPlaceOcoResponse = populated(311);
    assert_groups!(&list.order_reports.unwrap()[0]);

    macro_rules! assert_rates {
        ($reply:expr) => {{
            let reply = $reply;
            let standard = reply.standard_commission_for_order.unwrap();
            let special = reply.special_commission_for_order.unwrap();
            let tax = reply.tax_commission_for_order.unwrap();
            assert_eq!(
                [
                    standard.maker,
                    standard.taker,
                    special.maker,
                    special.taker,
                    tax.maker,
                    tax.taker,
                    reply.discount.unwrap().discount
                ],
                [cent; 7]
            );
        }};
    }
    assert_rates!(populated::<rest::SorOrderTestResponse>(315));
    assert_rates!(populated::<ws::SorOrderTestResponse>(315));

    macro_rules! assert_related {
        ($reply:expr) => {{
            let related = &$reply.related_orders.unwrap()[0];
            assert_eq!(related.order_id, 1);
            assert_eq!(
                [
                    related.price,
                    related.qty,
                    related.executed_qty,
                    related.prevented_qty,
                    related.cumulative_quote_qty,
                    related.stop_price,
                    related.iceberg_qty,
                    related.pegged_price,
                    related.quote_notional_limit
                ],
                [cent; 9]
            );
            assert_eq!(*related.extra.as_value(), json!({}));
        }};
    }
    assert_related!(populated::<rest::OrderAmendKeepPriorityResponse>(317));
    assert_related!(populated::<ws::OrderAmendKeepPriorityResponse>(317));
}

/// The catalog calls `cum` a number in the reply for all symbols and an integer in the one
/// for a single symbol. It describes `cf` of the contract information event in the same
/// words as `cum`, and calls that event's three amounts integers too.
#[test]
fn a_bracket_amount_may_be_a_fraction_in_every_form() {
    let brackets = |cum: Value| {
        json!({
            "symbol": "ETHUSDT",
            "notionalCoef": 1.5,
            "brackets": [{
                "bracket": 1, "initialLeverage": 75, "notionalCap": 10_000, "notionalFloor": 0,
                "maintMarginRatio": 0.0065, "cum": cum
            }]
        })
    };
    for (cum, exact) in [
        (json!(0), "0"),
        (json!(0.0), "0"),
        (json!(1300.5), "1300.5"),
    ] {
        let one: usdm::NotionalAndLeverageBracketsResponse = read(brackets(cum.clone()));
        let usdm::NotionalAndLeverageBracketsResponse::Variant2(one) = one else {
            panic!("an object is the reply for one symbol");
        };
        let all: usdm::NotionalAndLeverageBracketsResponse = read(json!([brackets(cum)]));
        let usdm::NotionalAndLeverageBracketsResponse::Variant1(all) = all else {
            panic!("an array is the reply for all symbols");
        };
        let cum = Some(decimal(exact));
        assert_eq!(one.brackets.unwrap()[0].cum, cum);
        assert_eq!(all[0].brackets.as_ref().unwrap()[0].cum, cum);
    }

    let event = json!({
        "e": "contractInfo", "E": 1_669_356_423_908_i64, "s": "BTCUSD_PERP", "ps": "BTCUSD",
        "ct": "PERPETUAL", "dt": 4_133_404_800_000_i64, "ot": 1_666_594_800_000_i64,
        "cs": "TRADING",
        "bks": [{"bs": 1, "bnf": 0.5, "bnc": 50.25, "mmr": 0.0065, "cf": 0.075, "mi": 51, "ma": 75}]
    });
    let coinm: coinm::ContractInfoStreamEvent = read(event.clone());
    let usdm: usdm_streams::ContractInfoStreamEvent = read(event);
    let amounts = ["0.5", "50.25", "0.075"].map(|text| Some(decimal(text)));
    let bracket = &coinm.bks.unwrap()[0];
    assert_eq!([bracket.bnf, bracket.bnc, bracket.cf], amounts);
    let bracket = &usdm.bks.unwrap()[0];
    assert_eq!([bracket.bnf, bracket.bnc, bracket.cf], amounts);
}

/// The documented example of one operation, as the official page states it.
fn documented(product: &str, transport: &str, operation: &str) -> Vec<Value> {
    let corpus: Value =
        serde_json::from_str(include_str!("fixtures/response-shapes.json")).unwrap();
    let cases = corpus["cases"].as_array().unwrap().iter();
    let replies: Vec<Value> = cases
        .filter(|case| {
            case["product"] == product
                && case["transport"] == transport
                && case["operation"] == operation
        })
        .map(|case| case["response"].clone())
        .collect();
    assert!(!replies.is_empty(), "{product} {transport} {operation}");
    replies
}

/// Every session list of the trading schedule is a field of its own, `TW_EQUITY` included.
#[test]
fn the_documented_trading_schedule_leaves_no_market_untyped() {
    for reply in documented("usdm", "rest", "tradingSchedule") {
        let states_taiwan = reply["marketSchedules"].get("TW_EQUITY").is_some();
        let schedule: usdm::TradingScheduleResponse = read(reply);
        let markets = schedule.market_schedules.unwrap();
        assert_eq!(markets.extra.as_value(), &json!({}));
        assert_eq!(markets.upper_tw_equity.is_some(), states_taiwan);
    }
}

#[test]
fn documented_ratios_multipliers_balances_and_amendments_are_exact() {
    for reply in documented("usdm", "rest", "longShortRatio") {
        let ratios: usdm::LongShortRatioResponse = read(reply);
        assert_eq!(ratios[0].long_account, Some(decimal("0.6622")));
        assert_eq!(ratios[0].short_account, Some(decimal("0.3378")));
    }
    for reply in documented("usdm", "rest", "getOrderModifyHistory") {
        let history: usdm::GetOrderModifyHistoryResponse = read(reply);
        let amendment = history[0].amendment.as_ref().unwrap();
        let price = amendment.price.as_ref().unwrap();
        assert_eq!(price.before, Some(decimal("30004")));
        assert_eq!(price.after, Some(decimal("30003.2")));
        let quantity = amendment.orig_qty.as_ref().unwrap();
        assert_eq!([quantity.before, quantity.after], [Some(Decimal::ONE); 2]);
    }
    for reply in documented("coinm", "rest", "futuresAccountBalance") {
        let stated = decimal(reply[0]["withdrawAvailable"].as_str().unwrap());
        let balances: coinm_rest::FuturesAccountBalanceResponse = read(reply);
        assert_eq!(balances[0].withdraw_available, stated);
    }
    macro_rules! assert_spot {
        ($models:ident, $transport:literal) => {{
            let mut ranges = 0;
            for reply in documented("spot", $transport, "executionRules") {
                let rules: $models::ExecutionRulesResponse = read(reply);
                for symbol in rules.symbol_rules.unwrap() {
                    for rule in symbol.rules.unwrap() {
                        if rule.bid_limit_mult_up.is_some() {
                            ranges += 1;
                            assert_eq!(
                                [
                                    rule.bid_limit_mult_up,
                                    rule.bid_limit_mult_down,
                                    rule.ask_limit_mult_up,
                                    rule.ask_limit_mult_down
                                ],
                                ["1.0001", "0.9999", "1.0001", "0.9999"]
                                    .map(|text| Some(decimal(text)))
                            );
                        }
                    }
                }
            }
            assert!(ranges > 0);
        }};
    }
    assert_spot!(rest, "rest");
    assert_spot!(ws, "ws");
}
