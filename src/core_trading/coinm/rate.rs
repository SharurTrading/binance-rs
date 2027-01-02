// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

// COIN-M operation costs are product policy; the shared core only admits/observes budgets.
use crate::{
    Error,
    core::{Cost, rate::DownloadQuota},
};
use std::collections::BTreeMap;

pub(crate) fn cost(
    op: crate::core::Operation,
    p: &BTreeMap<String, serde_json::Value>,
) -> Result<Cost, Error> {
    let mut c = Cost {
        weight: weight(op, p)?,
        exit: crate::core::rate::reserve::ExitEligibility::from_flag(
            matches!(
                op.name,
                "cancelOrder"
                    | "cancelAlgoOrder"
                    | "cancelAllOpenOrders"
                    | "cancelAllAlgoOpenOrders"
                    | "cancelMultipleOrders"
            ) || crate::core::rate::reserve::futures_reducing_placement(op.name, p),
        ),
        ..Cost::default()
    };
    // A conditional placement takes one slot on each order limit, as a plain order does:
    // the REST page states it and a Demo probe of 2026-10-03 observed it. The WebSocket API
    // page states only its IP weight of 0, so that transport is charged the same slots.
    if matches!(op.name, "newOrder" | "newAlgoOrder" | "modifyOrder") {
        c.orders10 = 1;
        c.orders60 = 1;
    }
    if matches!(op.name, "placeMultipleOrders" | "modifyMultipleOrders") {
        c.orders10 = 5;
        c.orders60 = 1;
    }

    c.download = match op.name {
        "getDownloadIdForFuturesOrderHistory" => Some(DownloadQuota::CoinmOrders),
        "getDownloadIdForFuturesTradeHistory" => Some(DownloadQuota::CoinmTrades),
        "getDownloadIdForFuturesTransactionHistory" => Some(DownloadQuota::FuturesTransactions),
        _ => None,
    };
    if op.path.starts_with("/dapi/") {
        // Whether these count against the USDⓈ-M WebSocket API limit, as USDⓈ-M's
        // REST order requests do, is unstated; they are charged there too.
        if matches!(
            op.name,
            "newOrder"
                | "newAlgoOrder"
                | "modifyOrder"
                | "cancelOrder"
                | "cancelAlgoOrder"
                | "placeMultipleOrders"
                | "modifyMultipleOrders"
                | "cancelMultipleOrders"
        ) {
            c.ws_weight = c.weight;
        }
    } else if !op.path.starts_with("/futures/") {
        c.ws_weight = c.weight;
        c.weight = 0;
    }
    Ok(c)
}

fn weight(
    op: crate::core::Operation,
    p: &BTreeMap<String, serde_json::Value>,
) -> Result<u64, Error> {
    let symbol = p.contains_key("symbol");
    let limit = p
        .get("limit")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(500);
    Ok(match op.name {
        "currentAllOpenOrders" | "ticker24hrPriceChangeStatistics" | "openAlgoOrders" => {
            // openAlgoOrders: 1 symbol-scoped, 40 unscoped (demo probe
            // 2026-10-03, issue #11); the others are catalog weights.
            if symbol { 1 } else { 40 }
        }
        "symbolOrderBookTicker" => {
            if symbol {
                2
            } else {
                5
            }
        }
        "symbolPriceTicker" | "notionalBracketForSymbol" => {
            if symbol {
                1
            } else {
                2
            }
        }
        "usersForceOrders" => {
            if symbol {
                20
            } else {
                50
            }
        }
        "orderBook" => match limit {
            5 | 10 | 20 | 50 => 2,
            100 => 5,
            500 => 10,
            1000 => 20,
            _ => return Err(Error::Validation("depth limit")),
        },
        "continuousContractKlineCandlestickData"
        | "indexPriceKlineCandlestickData"
        | "klineCandlestickData"
        | "markPriceKlineCandlestickData"
        | "premiumIndexKlineData" => match limit {
            1..=99 => 1,
            100..=499 => 2,
            500..=1000 => 5,
            1001..=1500 => 10,
            _ => return Err(Error::Validation("kline limit")),
        },
        "newOrder" => 0,
        "accountTradeList" | "allOrders" | "placeMultipleOrders" | "modifyMultipleOrders" => 5,
        _ => op.weight,
    })
}

/// Hands an exchange information reply's `rateLimits` to the client's IP pool.
pub(crate) fn adopt_stated_limits(
    client: &crate::core::HttpClient,
    response: crate::Response<super::rest_models::ExchangeInformationResponse>,
) -> Result<crate::Response<super::rest_models::ExchangeInformationResponse>, Error> {
    let adoption =
        client.adopt_stated_limits(response.data.rate_limits.iter().flatten().map(stated));
    crate::core::http::with_stated_limit_evidence(response, adoption)
}

fn stated(
    item: &super::rest_models::ExchangeInformationResponseRateLimitsItem,
) -> crate::core::StatedLimit<'_> {
    crate::core::StatedLimit {
        kind: item
            .rate_limit_type
            .as_ref()
            .map(super::enums::RateLimitType::as_str),
        interval: item
            .interval
            .as_ref()
            .map(super::enums::RateLimitInterval::as_str),
        interval_num: item.interval_num,
        limit: item.limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BudgetLimits, Budgets, core::Request};
    #[test]
    fn probe_verified_algo_and_funding_costs_charge_exact_budgets() {
        // Weights and order slots observed on demo-dapi 2026-10-03 (issue #11):
        // an algo placement charges no IP weight but one slot on each order
        // limit; its reads and cancel charge 1 symbol-scoped / 40 unscoped and
        // 1 respectively; fundingInfo is free.
        use super::super::rest_requests::{
            CancelAlgoOrder, FundingInfo, NewAlgoOrder, OpenAlgoOrders,
        };
        use crate::core::parameters;
        use crate::{ClientOrderId, Decimal, Symbol};
        let algo = NewAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(Symbol::new("BTCUSD_PERP").unwrap())
            .side("SELL")
            .type_value("STOP_MARKET")
            .trigger_price(Decimal::from(10_000))
            .client_algo_id(ClientOrderId::new("probe/1").unwrap());
        let charge = cost(NewAlgoOrder::OP, &parameters(&algo).unwrap()).unwrap();
        assert_eq!(charge.weight, 0);
        assert_eq!(charge.orders10, 1);
        assert_eq!(charge.orders60, 1);
        let scoped = OpenAlgoOrders::new().symbol(Symbol::new("BTCUSD_PERP").unwrap());
        assert_eq!(
            cost(OpenAlgoOrders::OP, &parameters(&scoped).unwrap())
                .unwrap()
                .weight,
            1
        );
        assert_eq!(
            cost(OpenAlgoOrders::OP, &BTreeMap::new()).unwrap().weight,
            40
        );
        assert_eq!(
            cost(CancelAlgoOrder::OP, &BTreeMap::new()).unwrap().weight,
            1
        );
        assert_eq!(cost(FundingInfo::OP, &BTreeMap::new()).unwrap().weight, 0);
    }
    #[test]
    fn an_order_amendment_charges_order_slots_and_no_weight_on_either_transport() {
        for op in [
            crate::coinm::rest_requests::ModifyOrder::OP,
            crate::coinm::ws_requests::ModifyOrder::OP,
        ] {
            let charge = cost(op, &BTreeMap::new()).unwrap();
            assert_eq!((charge.weight, charge.ws_weight), (0, 0), "{}", op.path);
            assert_eq!((charge.orders10, charge.orders60), (1, 1), "{}", op.path);
        }
    }
    #[test]
    fn each_coinm_download_kind_admits_its_documented_calendar_month_quota() {
        use super::super::rest_requests::{
            GetDownloadIdForFuturesOrderHistory, GetDownloadIdForFuturesTradeHistory,
            GetDownloadIdForFuturesTransactionHistory,
        };
        for (op, quota) in [
            (GetDownloadIdForFuturesOrderHistory::OP, 8),
            (GetDownloadIdForFuturesTradeHistory::OP, 8),
            (GetDownloadIdForFuturesTransactionHistory::OP, 100),
        ] {
            let b = Budgets::new(BudgetLimits::coinm()).unwrap();
            let c = cost(op, &BTreeMap::new()).unwrap();
            for minute in 0..quota {
                b.admit(c, minute * 60_000).unwrap();
            }
            assert!(matches!(
                b.admit(c, quota * 60_000),
                Err(Error::Admission { .. })
            ));
            b.admit(c, 2_678_400_000).unwrap();
        }
    }

    #[test]
    fn native_pure_cancellations_are_eligible_without_placing_orders() {
        use crate::core::Request;
        let empty = std::collections::BTreeMap::new();
        for op in [
            crate::coinm::rest_requests::CancelOrder::OP,
            crate::coinm::rest_requests::CancelAlgoOrder::OP,
            crate::coinm::rest_requests::CancelAllOpenOrders::OP,
            crate::coinm::rest_requests::CancelAllAlgoOpenOrders::OP,
            crate::coinm::rest_requests::CancelMultipleOrders::OP,
            crate::coinm::ws_requests::CancelOrder::OP,
            crate::coinm::ws_requests::CancelAlgoOrder::OP,
        ] {
            let cost = super::cost(op, &empty).unwrap();
            assert!(cost.exit.is_eligible(), "{}", op.name);
            assert_eq!(cost.orders10, 0, "{}", op.name);
            assert_eq!(cost.orders60, 0, "{}", op.name);
        }
    }

    #[test]
    fn creation_uses_reserve_only_with_explicit_reducing_flags() {
        use crate::core::Request;
        use serde_json::json;
        use std::collections::BTreeMap;
        for op in [
            crate::coinm::rest_requests::NewOrder::OP,
            crate::coinm::rest_requests::NewAlgoOrder::OP,
            crate::coinm::ws_requests::NewAlgoOrder::OP,
        ] {
            assert!(
                !super::cost(op, &BTreeMap::new())
                    .unwrap()
                    .exit
                    .is_eligible()
            );
            for field in ["reduceOnly", "closePosition"] {
                let p = BTreeMap::from([(field.into(), json!("true"))]);
                assert!(super::cost(op, &p).unwrap().exit.is_eligible());
            }
        }
        let op = crate::coinm::rest_requests::PlaceMultipleOrders::OP;
        let reducing = BTreeMap::from([(
            "batchOrders".into(),
            json!([{"reduceOnly":true},{"reduceOnly":"true"}]),
        )]);
        assert!(super::cost(op, &reducing).unwrap().exit.is_eligible());
        let mixed = BTreeMap::from([(
            "batchOrders".into(),
            json!([{"reduceOnly":true},{"reduceOnly":false}]),
        )]);
        assert!(!super::cost(op, &mixed).unwrap().exit.is_eligible());
        let reduce = BTreeMap::from([("reduceOnly".into(), json!("true"))]);
        assert!(
            !super::cost(crate::coinm::rest_requests::ModifyOrder::OP, &reduce)
                .unwrap()
                .exit
                .is_eligible()
        );
        assert!(
            !super::cost(
                crate::coinm::rest_requests::AutoCancelAllOpenOrders::OP,
                &BTreeMap::new()
            )
            .unwrap()
            .exit
            .is_eligible()
        );
    }
}
