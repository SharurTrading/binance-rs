// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Futures request ranges follow what each market's own pages document.
#![allow(clippy::unwrap_used, reason = "synthetic request assertions")]

use binance_client::{ClientOrderId, Decimal, Error, Symbol, coinm, usdm};

fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}
fn id() -> ClientOrderId {
    ClientOrderId::new("bounds-caller").unwrap()
}
fn rate(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

#[test]
fn usdm_algo_trailing_stop_trails_by_a_tenth_to_twenty_percent() {
    let rest = |callback: &str| {
        usdm::rest_requests::NewAlgoOrder::new()
            .symbol(symbol())
            .side("SELL")
            .algo_type("CONDITIONAL")
            .type_value("TRAILING_STOP_MARKET")
            .quantity(Decimal::ONE)
            .client_algo_id(id())
            .callback_rate(rate(callback))
            .build()
    };
    let socket = |callback: &str| {
        usdm::ws_requests::NewAlgoOrder::new()
            .symbol(symbol())
            .side("SELL")
            .algo_type("CONDITIONAL")
            .type_value("TRAILING_STOP_MARKET")
            .quantity(Decimal::ONE)
            .client_algo_id(id())
            .callback_rate(rate(callback))
            .build()
    };
    for accepted in ["0.1", "10.1", "20"] {
        assert!(rest(accepted).is_ok(), "{accepted}");
        assert!(socket(accepted).is_ok(), "{accepted}");
    }
    for refused in ["0.09", "20.1"] {
        assert!(rest(refused).is_err(), "{refused}");
        assert!(socket(refused).is_err(), "{refused}");
    }
}

#[test]
fn other_trailing_orders_keep_their_own_documented_ceilings() {
    let validation_only = |callback: &str| {
        usdm::rest_requests::TestOrder::new()
            .symbol(symbol())
            .side("SELL")
            .type_value("TRAILING_STOP_MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(id())
            .callback_rate(rate(callback))
            .build()
    };
    assert!(validation_only("5").is_ok());
    assert!(validation_only("5.1").is_err());
    // The COIN-M catalog still documents 10 for the regular order, on both transports.
    macro_rules! regular {
        ($requests:ident, $callback:expr) => {
            coinm::$requests::NewOrder::new()
                .symbol(Symbol::new("BTCUSD_PERP").unwrap())
                .side("SELL")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .new_client_order_id(id())
                .callback_rate(rate($callback))
                .build()
        };
    }
    assert!(regular!(rest_requests, "10").is_ok());
    assert!(regular!(rest_requests, "10.1").is_err());
    assert!(regular!(ws_requests, "10").is_ok());
    assert!(regular!(ws_requests, "10.1").is_err());
}

/// The [COIN-M catalog](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order)
/// states the same range as the USDⓈ-M one.
#[test]
fn coinm_algo_trailing_stop_trails_by_a_tenth_to_twenty_percent() {
    let algo = |callback: &str| {
        coinm::rest_requests::NewAlgoOrder::new()
            .symbol(Symbol::new("BTCUSD_PERP").unwrap())
            .side("SELL")
            .algo_type("CONDITIONAL")
            .type_value("TRAILING_STOP_MARKET")
            .quantity(Decimal::ONE)
            .client_algo_id(id())
            .callback_rate(rate(callback))
            .build()
    };
    for accepted in ["0.1", "10.1", "20"] {
        assert!(algo(accepted).is_ok(), "{accepted}");
    }
    for refused in ["0.09", "20.1"] {
        assert!(algo(refused).is_err(), "{refused}");
    }
}

#[test]
fn usdm_leverage_has_a_floor_and_no_fixed_ceiling() {
    let leverage = |value: i64| {
        usdm::rest_requests::ChangeInitialLeverage::new()
            .symbol(symbol())
            .leverage(value)
            .build()
    };
    assert!(leverage(1).is_ok());
    assert!(leverage(150).is_ok());
    assert!(leverage(0).is_err());
}

#[test]
fn usdm_continuous_klines_accept_the_one_second_interval() {
    let klines = |interval: &str| {
        usdm::rest_requests::ContinuousContractKlineCandlestickData::new()
            .pair(symbol())
            .contract_type("PERPETUAL")
            .interval(interval)
            .build()
    };
    assert!(klines("1s").is_ok());
    assert!(klines("1m").is_ok());
    assert!(klines("2s").is_err());
}

/// A batch member meets the rules of a single order, and two members cannot share an ID.
macro_rules! batch_contract {
    ($name:ident, $product:ident) => {
        #[test]
        fn $name() {
            use $product::{
                rest_models::PlaceMultipleOrdersBatchOrdersInputItem as Member,
                rest_requests::PlaceMultipleOrders,
            };
            let member = || {
                Member::new()
                    .symbol(symbol())
                    .side("BUY")
                    .type_value("LIMIT")
                    .time_in_force("GTC")
                    .quantity(Decimal::ONE)
                    .price(Decimal::from(100))
                    .new_client_order_id(id())
            };
            let batch = |members| PlaceMultipleOrders::new().batch_orders(members).build();
            assert!(batch(vec![member()]).is_ok());
            for (members, message) in [
                (Vec::new(), "documented five-order batch maximum"),
                (vec![member(), member()], "duplicate batch client ID"),
                (
                    vec![member().quantity(Decimal::ZERO)],
                    "positive financial magnitude",
                ),
                (vec![member().side("LONG")], "request enum"),
                (
                    vec![member().type_value("STOP")],
                    "conditional execution uses the algo endpoint",
                ),
                (vec![Member::new()], "conditional required parameter"),
            ] {
                let error = batch(members).err();
                assert!(
                    matches!(error, Some(Error::Validation(found)) if found == message),
                    "{message}: {error:?}"
                );
            }
        }
    };
}
batch_contract!(usdm_batch_members_are_refused_as_single_orders_are, usdm);
batch_contract!(coinm_batch_members_are_refused_as_single_orders_are, coinm);

#[test]
fn usdm_algo_orders_take_post_only_and_good_till_date_on_both_transports() {
    macro_rules! stop {
        ($requests:ident) => {
            usdm::$requests::NewAlgoOrder::new()
                .symbol(symbol())
                .side("SELL")
                .algo_type("CONDITIONAL")
                .type_value("STOP")
                .quantity(Decimal::ONE)
                .price(Decimal::ONE)
                .trigger_price(Decimal::ONE)
                .client_algo_id(id())
        };
    }
    for accepted in ["GTC", "IOC", "FOK", "GTX"] {
        let rest = stop!(rest_requests).time_in_force(accepted).build();
        let socket = stop!(ws_requests).time_in_force(accepted).build();
        assert!(rest.is_ok(), "{accepted}");
        assert!(socket.is_ok(), "{accepted}");
    }
    // A good-till-date order needs its date.
    let dated = || stop!(ws_requests).time_in_force("GTD");
    assert!(dated().build().is_err());
    assert!(dated().good_till_date(1_800_000_000_000).build().is_ok());
    assert!(stop!(ws_requests).time_in_force("DAY").build().is_err());
}

/// Binance documents at most ten orders in each list of a batch cancellation.
macro_rules! cancellation_contract {
    ($name:ident, $product:ident) => {
        #[test]
        fn $name() {
            let cancel = || $product::rest_requests::CancelMultipleOrders::new().symbol(symbol());
            let ids = |count: i64| cancel().order_id_list((1..=count).collect()).build();
            let client_ids = |count: i64| {
                let names = (1..=count)
                    .map(|n| ClientOrderId::new(format!("caller-{n}")).unwrap())
                    .collect();
                cancel().orig_client_order_id_list(names).build()
            };
            assert!(ids(10).is_ok());
            assert!(client_ids(10).is_ok());
            for refused in [0, 11] {
                assert!(ids(refused).is_err(), "{refused}");
                assert!(client_ids(refused).is_err(), "{refused}");
            }
            assert!(cancel().build().is_err());
        }
    };
}
cancellation_contract!(usdm_batch_cancellation_takes_at_most_ten_orders, usdm);
cancellation_contract!(coinm_batch_cancellation_takes_at_most_ten_orders, coinm);
