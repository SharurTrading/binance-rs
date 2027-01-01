// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Advanced Spot mutations retain both-leg evidence and caller identities.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::WeightPools;
use binance_client::{Credentials, Decimal, Error, Outcome, Symbol, spot};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

fn config() -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}
fn replace() -> spot::rest_requests::OrderCancelReplace {
    spot::rest_requests::OrderCancelReplace::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .time_in_force("GTC")
        .quantity(Decimal::ONE)
        .price(Decimal::from(10))
        .cancel_replace_mode("ALLOW_FAILURE")
        .cancel_orig_client_order_id(spot::ClientOrderId::new("old").unwrap())
        .cancel_new_client_order_id(spot::ClientOrderId::new("cancel").unwrap())
        .new_client_order_id(spot::ClientOrderId::new("new").unwrap())
}

#[tokio::test]
async fn cancel_replace_409_retains_success_and_rejection_without_retry() {
    let f = HttpFixture::new(409, "X-MBX-USED-WEIGHT-1M: 9\r\n", r#"{"code":-2021,"data":{"cancelResult":"SUCCESS","newOrderResult":"FAILURE","cancelResponse":{"orderId":11,"clientOrderId":"cancel","origClientOrderId":"old"},"newOrderResponse":{"code":-2010,"msg":"synthetic refusal"}}}"#, None, false).await;
    let c = spot::RestClient::new(config().rest_url(&f.url).unwrap()).unwrap();
    let Error::Venue(e) = c
        .order_cancel_replace(&replace(), deadline())
        .await
        .unwrap_err()
    else {
        panic!("venue evidence")
    };
    assert_eq!(e.outcome, Outcome::Partial);
    let partial = e.partial.unwrap();
    assert_eq!(partial.legs["cancel"].order_id, Some(11));
    assert_eq!(
        partial.legs["cancel"].client_order_id.as_deref(),
        Some("cancel")
    );
    assert_eq!(partial.legs["newOrder"].code, Some(-2010));
    assert_eq!(e.client_order_ids["cancelOrigClientOrderId"], "old");
    assert_eq!(e.rates.counters["x-mbx-used-weight-1m"], 9);
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn truncated_replace_is_unknown_and_never_retried() {
    let f = HttpFixture::new(409, "Retry-After: 2\r\n", "{", Some(100), false).await;
    let c = spot::RestClient::new(config().rest_url(&f.url).unwrap()).unwrap();
    let e = c
        .order_cancel_replace(&replace(), deadline())
        .await
        .unwrap_err();
    assert_eq!(e.outcome(), Some(Outcome::Unknown));
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[test]
fn list_ids_and_leg_ids_must_all_be_caller_supplied() {
    let b = spot::rest_requests::OrderListOco::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("SELL")
        .quantity(Decimal::ONE)
        .above_type("LIMIT_MAKER")
        .above_price(Decimal::from(20))
        .below_type("STOP_LOSS")
        .below_stop_price(Decimal::from(10));
    assert!(b.clone().build().is_err());
    assert!(
        b.list_client_order_id(spot::ClientOrderId::new("list").unwrap())
            .above_client_order_id(spot::ClientOrderId::new("above").unwrap())
            .below_client_order_id(spot::ClientOrderId::new("below").unwrap())
            .build()
            .is_ok()
    );
    assert!(replace().build().is_ok());
}

#[tokio::test]
async fn explicit_microseconds_preserve_wire_and_metadata_units() {
    let mut f = HttpFixture::new(200, "", r#"{"serverTime":1700000001000123}"#, None, false).await;
    let c = spot::RestClient::new(
        config()
            .time_unit(binance_client::TimeUnit::Microseconds)
            .rest_url(&f.url)
            .unwrap(),
    )
    .unwrap();
    let r = c
        .time(&spot::rest_requests::Time::new(), deadline())
        .await
        .unwrap();
    assert_eq!(r.meta.time_unit, binance_client::TimeUnit::Microseconds);
    assert_eq!(r.data.server_time, Some(1_700_000_001_000_123));
    assert!(
        f.requests
            .recv()
            .await
            .unwrap()
            .to_ascii_lowercase()
            .contains("x-mbx-time-unit: microsecond")
    );
    f.finish().await;
}

#[tokio::test]
async fn malformed_financial_evidence_cannot_prove_an_accepted_leg() {
    let f=HttpFixture::new(409,"",r#"{"code":-2021,"data":{"cancelResult":"SUCCESS","newOrderResult":"FAILURE","cancelResponse":{"orderId":11,"clientOrderId":"cancel","price":"not-a-price"},"newOrderResponse":{"code":-2010}}}"#,None,false).await;
    let c = spot::RestClient::new(config().rest_url(&f.url).unwrap()).unwrap();
    let e = c
        .order_cancel_replace(&replace(), deadline())
        .await
        .unwrap_err();
    assert_eq!(e.outcome(), Some(Outcome::Unknown));
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn future_leg_codes_never_imply_definitive_rejection() {
    let f=HttpFixture::new(409,"",r#"{"code":-2021,"data":{"cancelResult":"SUCCESS","newOrderResult":"FAILURE","cancelResponse":{"orderId":11,"clientOrderId":"cancel"},"newOrderResponse":{"code":-999999,"msg":"do-not-log-this-body"}}}"#,None,false).await;
    let c = spot::RestClient::new(config().rest_url(&f.url).unwrap()).unwrap();
    let e = c
        .order_cancel_replace(&replace(), deadline())
        .await
        .unwrap_err();
    assert_eq!(e.outcome(), Some(Outcome::Unknown));
    assert!(!format!("{e:?}").contains("do-not-log-this-body"));
    let Error::Venue(e) = e else {
        panic!("venue evidence")
    };
    assert_eq!(e.partial.unwrap().legs["newOrder"].code, Some(-999_999));
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn both_failed_and_not_attempted_legs_remain_distinct() {
    let f=HttpFixture::new(400,"",r#"{"code":-2022,"data":{"cancelResult":"FAILURE","newOrderResult":"NOT_ATTEMPTED","cancelResponse":{"code":-2011},"newOrderResponse":null}}"#,None,false).await;
    let c = spot::RestClient::new(config().rest_url(&f.url).unwrap()).unwrap();
    let Error::Venue(e) = c
        .order_cancel_replace(&replace(), deadline())
        .await
        .unwrap_err()
    else {
        panic!("venue evidence")
    };
    assert_eq!(e.outcome, Outcome::Rejected);
    let p = e.partial.unwrap();
    assert_eq!(p.legs["cancel"].outcome, Outcome::Rejected);
    assert_eq!(p.legs["newOrder"].outcome, Outcome::NotSent);
    f.finish().await;
}

#[tokio::test]
async fn oco_reserves_two_order_slots_shared_by_client_clones() {
    let f=HttpFixture::new(200,"",r#"{"orderListId":1,"orders":[{"orderId":2,"clientOrderId":"above"},{"orderId":3,"clientOrderId":"below"}]}"#,None,false).await;
    let budgets =
        binance_client::Budgets::new(binance_client::BudgetLimits::spot().orders(2, u64::MAX))
            .unwrap();
    let c = spot::RestClient::new(config().budgets(budgets).rest_url(&f.url).unwrap()).unwrap();
    let r = spot::rest_requests::OrderListOco::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("SELL")
        .quantity(Decimal::ONE)
        .above_type("LIMIT_MAKER")
        .above_price(Decimal::from(20))
        .below_type("STOP_LOSS")
        .below_stop_price(Decimal::from(10))
        .list_client_order_id(spot::ClientOrderId::new("list").unwrap())
        .above_client_order_id(spot::ClientOrderId::new("above").unwrap())
        .below_client_order_id(spot::ClientOrderId::new("below").unwrap());
    c.order_list_oco(&r, deadline()).await.unwrap();
    assert!(matches!(
        c.clone().order_list_oco(&r, deadline()).await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[test]
fn fractional_oco_icebergs_preserve_both_leg_amounts_on_rest_and_websocket() {
    let above = Decimal::new(125, 5);
    let below = Decimal::new(75, 5);
    let rest = spot::rest_requests::OrderListOco::new()
        .above_iceberg_qty(above)
        .below_iceberg_qty(below);
    let socket = spot::ws_requests::OrderListPlaceOco::new()
        .above_iceberg_qty(above)
        .below_iceberg_qty(below);
    for payload in [
        serde_json::to_value(rest).unwrap(),
        serde_json::to_value(socket).unwrap(),
    ] {
        assert_eq!(payload["aboveIcebergQty"], "0.00125");
        assert_eq!(payload["belowIcebergQty"], "0.00075");
    }
}

fn id(value: &str) -> spot::ClientOrderId {
    spot::ClientOrderId::new(value).unwrap()
}

/// A buy pair whose stop sits above the last price; the test supplies the leg below.
fn buy_oco() -> spot::rest_requests::OrderListOco {
    spot::rest_requests::OrderListOco::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .quantity(Decimal::ONE)
        .above_type("STOP_LOSS")
        .above_stop_price(Decimal::new(11_000, 2))
        .below_price(Decimal::new(9_000, 2))
        .list_client_order_id(id("list"))
        .above_client_order_id(id("above"))
        .below_client_order_id(id("below"))
}

/// A sell order that, once filled, places a buy pair; the test supplies the leg below.
fn sell_then_buy_otoco() -> spot::rest_requests::OrderListOtoco {
    spot::rest_requests::OrderListOtoco::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .working_type("LIMIT")
        .working_side("SELL")
        .working_price(Decimal::from(100))
        .working_quantity(Decimal::ONE)
        .working_time_in_force("GTC")
        .pending_side("BUY")
        .pending_quantity(Decimal::ONE)
        .pending_above_type("STOP_LOSS")
        .pending_above_stop_price(Decimal::new(11_000, 2))
        .pending_below_price(Decimal::new(9_000, 2))
        .list_client_order_id(id("list"))
        .working_client_order_id(id("working"))
        .pending_above_client_order_id(id("above"))
        .pending_below_client_order_id(id("below"))
}

/// A buy order that, once filled, places a sell order of the given type.
fn buy_then_sell_oto(pending_type: &str) -> spot::rest_requests::OrderListOto {
    spot::rest_requests::OrderListOto::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .working_type("LIMIT_MAKER")
        .working_side("BUY")
        .working_price(Decimal::from(100))
        .working_quantity(Decimal::ONE)
        .pending_type(pending_type)
        .pending_side("SELL")
        .pending_quantity(Decimal::ONE)
        .list_client_order_id(id("list"))
        .working_client_order_id(id("working"))
        .pending_client_order_id(id("pending"))
}

fn sent_parameters(wire: &str) -> std::collections::BTreeMap<String, String> {
    let target = wire.split_whitespace().nth(1).unwrap();
    let url = url::Url::parse(&format!("http://fixture{target}")).unwrap();
    let body = wire
        .split_once("\r\n\r\n")
        .map_or("", |(_, body)| body)
        .as_bytes();
    url.query_pairs()
        .chain(url::form_urlencoded::parse(body))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

#[tokio::test]
async fn buy_oco_sends_a_limit_maker_leg_below_its_stop() {
    let body = r#"{"orderListId":1,"orders":[{"orderId":2,"clientOrderId":"above"},{"orderId":3,"clientOrderId":"below"}]}"#;
    let mut fixture = HttpFixture::new(200, "", body, None, false).await;
    let client = spot::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    client
        .order_list_oco(&buy_oco().below_type("LIMIT_MAKER"), deadline())
        .await
        .unwrap();
    let wire = fixture.requests.recv().await.unwrap();
    assert!(wire.starts_with("POST /api/v3/orderList/oco"), "{wire}");
    let sent = sent_parameters(&wire);
    assert_eq!(sent["side"], "BUY");
    assert_eq!(sent["aboveType"], "STOP_LOSS");
    assert_eq!(sent["aboveStopPrice"], "110.00");
    assert_eq!(sent["belowType"], "LIMIT_MAKER");
    assert_eq!(sent["belowPrice"], "90.00");
    fixture.finish().await;
}

#[tokio::test]
async fn otoco_sends_a_pending_limit_maker_leg_below_its_stop_and_takes_three_order_slots() {
    let body = r#"{"orderListId":1,"orders":[{"orderId":2,"clientOrderId":"working"},{"orderId":3,"clientOrderId":"above"},{"orderId":4,"clientOrderId":"below"}]}"#;
    let mut fixture = HttpFixture::new(200, "", body, None, false).await;
    let budgets =
        binance_client::Budgets::new(binance_client::BudgetLimits::spot().orders(3, u64::MAX))
            .unwrap();
    let client =
        spot::RestClient::new(config().budgets(budgets).rest_url(&fixture.url).unwrap()).unwrap();
    client
        .order_list_otoco(
            &sell_then_buy_otoco().pending_below_type("LIMIT_MAKER"),
            deadline(),
        )
        .await
        .unwrap();
    // Three slots were all the budget held, so even one more order is refused unsent.
    let refused = client
        .order_cancel_replace(&replace(), deadline())
        .await
        .unwrap_err();
    assert!(matches!(refused, Error::Admission { .. }), "{refused:?}");
    assert_eq!(fixture.connections_accepted(), 1);
    let wire = fixture.requests.recv().await.unwrap();
    assert!(wire.starts_with("POST /api/v3/orderList/otoco"), "{wire}");
    let sent = sent_parameters(&wire);
    assert_eq!(sent["pendingSide"], "BUY");
    assert_eq!(sent["pendingAboveType"], "STOP_LOSS");
    assert_eq!(sent["pendingAboveStopPrice"], "110.00");
    assert_eq!(sent["pendingBelowType"], "LIMIT_MAKER");
    assert_eq!(sent["pendingBelowPrice"], "90.00");
    fixture.finish().await;
}

/// An OCO of the given side and leg types, with every field a leg might need.
macro_rules! oco {
    ($request:ty, $side:expr, $above:expr, $below:expr) => {
        <$request>::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side($side)
            .quantity(Decimal::ONE)
            .above_type($above)
            .above_price(Decimal::from(110))
            .above_stop_price(Decimal::from(110))
            .above_time_in_force("GTC")
            .below_type($below)
            .below_price(Decimal::from(90))
            .below_stop_price(Decimal::from(90))
            .below_time_in_force("GTC")
            .list_client_order_id(id("list"))
            .above_client_order_id(id("above"))
            .below_client_order_id(id("below"))
            .build()
            .err()
    };
}

/// A list whose filled working order places a pair of the given side and leg types.
macro_rules! triggered_pair {
    ($request:ty, $working_side:expr, $pending_side:expr, $above:expr, $below:expr) => {
        <$request>::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .working_type("LIMIT_MAKER")
            .working_side($working_side)
            .working_price(Decimal::from(100))
            .working_quantity(Decimal::ONE)
            .pending_side($pending_side)
            .pending_above_type($above)
            .pending_above_price(Decimal::from(110))
            .pending_above_stop_price(Decimal::from(110))
            .pending_above_time_in_force("GTC")
            .pending_below_type($below)
            .pending_below_price(Decimal::from(90))
            .pending_below_stop_price(Decimal::from(90))
            .pending_below_time_in_force("GTC")
            .list_client_order_id(id("list"))
            .working_client_order_id(id("working"))
            .pending_above_client_order_id(id("above"))
            .pending_below_client_order_id(id("below"))
    };
}

/// What building the pair refuses, for OCO and then OTOCO after each working side, over
/// REST and then WebSocket.
fn pair_refusals(side: &str, above: &str, below: &str) -> [Option<Error>; 6] {
    use spot::{rest_requests as rest, ws_requests as socket};
    macro_rules! otoco {
        ($request:ty, $working:expr) => {
            triggered_pair!($request, $working, side, above, below)
                .pending_quantity(Decimal::ONE)
                .build()
                .err()
        };
    }
    [
        oco!(rest::OrderListOco, side, above, below),
        oco!(socket::OrderListPlaceOco, side, above, below),
        otoco!(rest::OrderListOtoco, "BUY"),
        otoco!(rest::OrderListOtoco, "SELL"),
        otoco!(socket::OrderListPlaceOtoco, "BUY"),
        otoco!(socket::OrderListPlaceOtoco, "SELL"),
    ]
}

/// What building the OPOCO refuses, over REST and then WebSocket.
fn opoco_refusals(working: &str, pending: &str, above: &str, below: &str) -> [Option<Error>; 2] {
    use spot::{rest_requests as rest, ws_requests as socket};
    [
        triggered_pair!(rest::OrderListOpoco, working, pending, above, below)
            .build()
            .err(),
        triggered_pair!(socket::OrderListPlaceOpoco, working, pending, above, below)
            .build()
            .err(),
    ]
}

const STOP_LOSSES: [&str; 2] = ["STOP_LOSS", "STOP_LOSS_LIMIT"];
const PROFITS: [&str; 3] = ["LIMIT_MAKER", "TAKE_PROFIT", "TAKE_PROFIT_LIMIT"];

fn assert_answers(
    answers: impl IntoIterator<Item = Option<Error>>,
    refusal: Option<&str>,
    case: &str,
) {
    for (index, error) in answers.into_iter().enumerate() {
        let matched = match (&error, refusal) {
            (None, None) => true,
            (Some(Error::Validation(found)), Some(expected)) => *found == expected,
            _ => false,
        };
        assert!(
            matched,
            "{case} request {index}: {error:?}, not {refusal:?}"
        );
    }
}

/// "One of the orders must be a `LIMIT_MAKER/TAKE_PROFIT/TAKE_PROFIT_LIMIT` order and the
/// other must be `STOP_LOSS` or `STOP_LOSS_LIMIT` order":
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-list-oco>.
/// Errors -1165, -1166 and -1196 to -1199 say which one goes above:
/// <https://developers.binance.com/en/docs/products/spot/errors>.
#[test]
fn a_pair_holds_its_stop_loss_above_when_it_buys_and_below_when_it_sells() {
    for stop_loss in STOP_LOSSES {
        for profit in PROFITS {
            let case = format!("{stop_loss} with {profit}");
            assert_answers(pair_refusals("BUY", stop_loss, profit), None, &case);
            assert_answers(pair_refusals("SELL", profit, stop_loss), None, &case);
            assert_answers(
                pair_refusals("BUY", profit, stop_loss),
                Some("the stop-loss leg of a buy pair must be above"),
                &case,
            );
            assert_answers(
                pair_refusals("SELL", stop_loss, profit),
                Some("the stop-loss leg of a sell pair must be below"),
                &case,
            );
        }
    }
}

/// Two legs of one kind leave one of them on the wrong side of the price, and two
/// `LIMIT_MAKER` legs are error -1168.
#[test]
fn a_pair_of_two_stop_losses_or_of_none_is_refused_on_either_side() {
    for side in ["BUY", "SELL"] {
        for (kinds, refusal) in [
            (
                &STOP_LOSSES[..],
                "a pair needs a LIMIT_MAKER or take-profit leg",
            ),
            (&PROFITS[..], "a pair needs a stop-loss leg"),
        ] {
            for above in kinds {
                for below in kinds {
                    let case = format!("{side} {above} above {below}");
                    assert_answers(pair_refusals(side, above, below), Some(refusal), &case);
                }
            }
        }
    }
}

#[test]
fn an_unknown_type_below_is_refused_by_every_pair() {
    for unknown in ["LIMIT", "MARKET", "LIMIT_TAKER"] {
        assert_answers(
            pair_refusals("BUY", "STOP_LOSS", unknown),
            Some("request enum"),
            unknown,
        );
    }
}

/// An OPOCO pair only sells, so its stop-loss is always below and a `LIMIT_MAKER` never:
/// <https://developers.binance.com/en/docs/products/spot/faqs/opo>.
#[test]
fn an_opoco_pair_takes_its_profit_above_and_its_stop_loss_below() {
    for above in [&STOP_LOSSES[..], &PROFITS[..]].concat() {
        for below in [&STOP_LOSSES[..], &PROFITS[..]].concat() {
            let refusal = if below == "LIMIT_MAKER" {
                Some("request enum")
            } else {
                match (STOP_LOSSES.contains(&above), STOP_LOSSES.contains(&below)) {
                    (false, true) => None,
                    (true, false) => Some("the stop-loss leg of a sell pair must be below"),
                    (true, true) => Some("a pair needs a LIMIT_MAKER or take-profit leg"),
                    (false, false) => Some("a pair needs a stop-loss leg"),
                }
            };
            let case = format!("{above} above {below}");
            assert_answers(opoco_refusals("BUY", "SELL", above, below), refusal, &case);
        }
    }
}

/// "Only working orders on the `BUY` side and pending order(s) on the `SELL` side are
/// accepted": <https://developers.binance.com/en/docs/products/spot/faqs/opo>. Errors -1222
/// and -1223 say the same. An OTO takes either side for each of its orders.
#[test]
fn an_order_that_pays_for_the_next_buys_and_the_next_one_sells() {
    use spot::{rest_requests as rest, ws_requests as socket};
    macro_rules! one_pending {
        ($request:ty, $working:expr, $pending:expr) => {
            <$request>::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .working_type("LIMIT_MAKER")
                .working_side($working)
                .working_price(Decimal::from(100))
                .working_quantity(Decimal::ONE)
                .pending_type("MARKET")
                .pending_side($pending)
                .list_client_order_id(id("list"))
                .working_client_order_id(id("working"))
                .pending_client_order_id(id("pending"))
        };
    }
    for (working, pending, refusal) in [
        ("BUY", "SELL", None),
        (
            "BUY",
            "BUY",
            Some("the pending side of an OPO or OPOCO must be SELL"),
        ),
        (
            "SELL",
            "SELL",
            Some("the working side of an OPO or OPOCO must be BUY"),
        ),
        (
            "SELL",
            "BUY",
            Some("the working side of an OPO or OPOCO must be BUY"),
        ),
    ] {
        let case = format!("{working} then {pending}");
        let opo = [
            one_pending!(rest::OrderListOpo, working, pending)
                .build()
                .err(),
            one_pending!(socket::OrderListPlaceOpo, working, pending)
                .build()
                .err(),
        ];
        assert_answers(opo, refusal, &case);
        // The pair itself is right for its side, so only the sides can be refused.
        let (above, below) = if pending == "BUY" {
            ("STOP_LOSS", "TAKE_PROFIT")
        } else {
            ("TAKE_PROFIT", "STOP_LOSS")
        };
        assert_answers(
            opoco_refusals(working, pending, above, below),
            refusal,
            &case,
        );
        let oto = [
            one_pending!(rest::OrderListOto, working, pending)
                .pending_quantity(Decimal::ONE)
                .build()
                .err(),
            one_pending!(socket::OrderListPlaceOto, working, pending)
                .pending_quantity(Decimal::ONE)
                .build()
                .err(),
        ];
        assert_answers(oto, None, &case);
    }
}

#[test]
fn limit_maker_legs_of_triggered_lists_take_an_iceberg_without_a_time_in_force() {
    let visible = Decimal::new(1, 1);
    let limit_maker = buy_then_sell_oto("LIMIT_MAKER").pending_price(Decimal::from(120));
    assert!(
        limit_maker
            .clone()
            .working_iceberg_qty(visible)
            .pending_iceberg_qty(visible)
            .build()
            .is_ok()
    );
    assert!(
        sell_then_buy_otoco()
            .pending_below_type("LIMIT_MAKER")
            .pending_below_iceberg_qty(visible)
            .build()
            .is_ok()
    );
    for time_in_force in ["IOC", "FOK"] {
        assert!(matches!(
            buy_then_sell_oto("LIMIT")
                .pending_price(Decimal::from(120))
                .pending_time_in_force(time_in_force)
                .pending_iceberg_qty(visible)
                .build(),
            Err(Error::Validation("iceberg requires GTC"))
        ));
    }
    // A stated time in force still has to be GTC, on a LIMIT_MAKER leg too.
    for (time_in_force, accepted) in [("GTC", true), ("IOC", false), ("FOK", false)] {
        let error = limit_maker
            .clone()
            .pending_time_in_force(time_in_force)
            .pending_iceberg_qty(visible)
            .build()
            .err();
        if accepted {
            assert!(error.is_none(), "{time_in_force}: {error:?}");
        } else {
            assert!(
                matches!(error, Some(Error::Validation("iceberg requires GTC"))),
                "{time_in_force}: {error:?}"
            );
        }
    }
    // The OCO page allows a display quantity only beside a GTC leg.
    let oco = buy_oco()
        .below_type("LIMIT_MAKER")
        .below_iceberg_qty(visible);
    assert!(matches!(
        oco.clone().build(),
        Err(Error::Validation("iceberg requires GTC"))
    ));
    assert!(oco.below_time_in_force("GTC").build().is_ok());
}

#[test]
fn each_list_leg_is_checked_by_the_rules_of_the_single_order_it_places() {
    let oto = |pending_type: &str| {
        buy_then_sell_oto(pending_type)
            .working_type("LIMIT")
            .working_time_in_force("GTC")
    };
    assert!(oto("MARKET").build().is_ok());
    for (refused, message) in [
        (
            oto("MARKET")
                .working_time_in_force("IOC")
                .working_iceberg_qty(Decimal::ONE),
            "iceberg requires GTC",
        ),
        (
            oto("MARKET").pending_price(Decimal::from(120)),
            "MARKET price/peg",
        ),
        (oto("LIMIT_MAKER"), "Spot limit price required"),
        (
            oto("LIMIT").pending_price(Decimal::from(120)),
            "required Spot parameter",
        ),
        (oto("STOP_LOSS"), "Spot stop trigger required"),
        (
            oto("LIMIT_MAKER")
                .pending_price(Decimal::from(120))
                .pending_peg_offset_value(1),
            "peg offset pair",
        ),
    ] {
        let error = refused.build().err();
        assert!(
            matches!(error, Some(Error::Validation(found)) if found == message),
            "{message}: {error:?}"
        );
    }
    for (refused, message) in [
        (
            buy_oco().below_type("TAKE_PROFIT"),
            "Spot stop trigger required",
        ),
        (
            buy_oco()
                .below_type("TAKE_PROFIT_LIMIT")
                .below_stop_price(Decimal::from(90)),
            "required Spot parameter",
        ),
    ] {
        let error = refused.build().err();
        assert!(
            matches!(error, Some(Error::Validation(found)) if found == message),
            "{message}: {error:?}"
        );
    }
}

#[test]
fn pending_legs_accept_a_positive_trailing_delta_as_their_only_trigger() {
    let trailing = |delta: Decimal| {
        buy_then_sell_oto("STOP_LOSS")
            .pending_trailing_delta(delta)
            .build()
    };
    let request = trailing(Decimal::from(100)).unwrap();
    assert_eq!(
        serde_json::to_value(request).unwrap()["pendingTrailingDelta"],
        "100"
    );
    for refused in [Decimal::ZERO, Decimal::from(-100)] {
        assert!(matches!(
            trailing(refused),
            Err(Error::Validation("positive trailing delta"))
        ));
    }
}

#[test]
fn websocket_cancel_replace_accepts_a_positive_decimal_trailing_delta() {
    let trailing = |delta: Decimal| {
        spot::ws_requests::OrderCancelReplace::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("SELL")
            .type_value("STOP_LOSS")
            .quantity(Decimal::ONE)
            .trailing_delta(delta)
            .cancel_replace_mode("STOP_ON_FAILURE")
            .cancel_orig_client_order_id(id("old"))
            .cancel_new_client_order_id(id("cancel"))
            .new_client_order_id(id("new"))
            .build()
    };
    let request = trailing(Decimal::from(100)).unwrap();
    assert_eq!(
        serde_json::to_value(request).unwrap()["trailingDelta"],
        "100"
    );
    assert!(matches!(
        trailing(Decimal::ZERO),
        Err(Error::Validation("positive trailing delta"))
    ));
}
