// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

// USD-M operation costs are product policy; the shared core only admits/observes budgets.
use crate::{
    Error,
    core::{
        Cost,
        rate::{DownloadQuota, FundingQuota},
    },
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
    if matches!(
        op.name,
        "newOrder" | "testOrder" | "newAlgoOrder" | "modifyOrder"
    ) {
        c.orders10 = 1;
        c.orders60 = 1;
    }
    if matches!(op.name, "placeMultipleOrders" | "modifyMultipleOrders") {
        c.orders10 = 5;
        c.orders60 = 1;
    }
    c.funding = match op.name {
        "getFundingRateHistory"
            if p.get("limit")
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|limit| limit > 200) =>
        {
            Some(FundingQuota::LargeHistory)
        }
        "getFundingRateHistory" | "getFundingRateInfo" => Some(FundingQuota::Shared),
        _ => None,
    };
    c.history = op.path.starts_with("/futures/data/");
    c.quote = op.name == "sendQuoteRequest";
    c.download = match op.name {
        "getDownloadIdForFuturesOrderHistory" => Some(DownloadQuota::Orders),
        "getDownloadIdForFuturesTradeHistory" => Some(DownloadQuota::Trades),
        "getDownloadIdForFuturesTransactionHistory" => Some(DownloadQuota::FuturesTransactions),
        _ => None,
    };
    if op.path.starts_with("/fapi/") {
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
        "futuresTradingQuantitativeRulesIndicators" | "markPrice" | "assetIndex" => {
            if symbol {
                1
            } else {
                10
            }
        }
        "currentAllOpenOrders" | "currentAllAlgoOpenOrders" | "ticker24hrPriceChangeStatistics" => {
            if symbol {
                1
            } else {
                40
            }
        }
        "symbolOrderBookTicker" => {
            if symbol {
                2
            } else {
                5
            }
        }
        "symbolPriceTicker" | "symbolPriceTickerV2" => {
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
        "rpiOrderBook" => {
            if p.get("limit").is_none_or(|v| v.as_i64() == Some(1000)) {
                20
            } else {
                return Err(Error::Validation("RPI depth limit"));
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
        "sendQuoteRequest" => 50,
        // The catalog omits testOrder weights, so its cost is pinned from an
        // authorized demo probe (issue #4, 2026-10-03): the response carries
        // x-mbx-order-count-10s/1m (one slot each per call, enforced above)
        // and the venue charges no IP weight (weight sentinel -1; surrounding
        // reads show no counter movement). Same budget as newOrder.
        "testOrder"
        | "newOrder"
        | "newAlgoOrder"
        | "modifyOrder"
        | "getFundingRateHistory"
        | "getFundingRateInfo" => 0,
        "placeMultipleOrders" | "modifyMultipleOrders" => 5,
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
    use crate::core::{Request, parameters};
    use crate::core_trading::usdm::rest_requests::RpiOrderBook;
    #[test]
    fn rpi_depth_has_only_the_documented_1000_level_request() {
        let request = RpiOrderBook::new().symbol(crate::Symbol::new("BTCUSDT").unwrap());
        assert_eq!(
            cost(RpiOrderBook::OP, &parameters(&request).unwrap())
                .unwrap()
                .weight,
            20
        );
        assert!(cost(RpiOrderBook::OP, &parameters(&request.limit(500)).unwrap()).is_err());
    }
    #[test]
    fn a_large_funding_history_read_has_its_own_smaller_quota() {
        use crate::core::{BudgetLimits, Budgets};
        use crate::core_trading::usdm::rest_requests::{GetFundingRateHistory, GetFundingRateInfo};
        let history = |limit: Option<i64>| {
            let request = GetFundingRateHistory::new();
            let request = match limit {
                Some(limit) => request.limit(limit),
                None => request,
            };
            cost(GetFundingRateHistory::OP, &parameters(&request).unwrap()).unwrap()
        };
        let info = cost(GetFundingRateInfo::OP, &BTreeMap::new()).unwrap();
        let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
        for _ in 0..50 {
            budgets.admit(history(Some(201)), 1000).unwrap();
            budgets.admit(history(Some(1000)), 1000).unwrap();
        }
        assert!(matches!(
            budgets.admit(history(Some(201)), 1000),
            Err(Error::Admission { .. })
        ));
        // Smaller reads, and the default of 100 rows, share the other quota with fundingInfo.
        for _ in 0..125 {
            for cost in [info, history(None), history(Some(1)), history(Some(200))] {
                budgets.admit(cost, 1000).unwrap();
            }
        }
        for cost in [info, history(None), history(Some(200))] {
            assert!(matches!(
                budgets.admit(cost, 1000),
                Err(Error::Admission { .. })
            ));
        }
        budgets.admit(history(Some(1000)), 300_000).unwrap();
    }
    #[test]
    fn test_order_charges_the_verified_zero_weight_and_both_order_slots() {
        // Verified by the authorized demo probe of 2026-10-03 (issue #4): no
        // IP weight, one slot on each documented order limit.
        let cost = cost(
            crate::core_trading::usdm::rest_requests::TestOrder::OP,
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(cost.weight, 0);
        assert_eq!(cost.orders10, 1);
        assert_eq!(cost.orders60, 1);
    }

    #[test]
    fn native_pure_cancellations_are_eligible_without_placing_orders() {
        use crate::core::Request;
        let empty = std::collections::BTreeMap::new();
        for op in [
            crate::usdm::rest_requests::CancelOrder::OP,
            crate::usdm::rest_requests::CancelAlgoOrder::OP,
            crate::usdm::rest_requests::CancelAllOpenOrders::OP,
            crate::usdm::rest_requests::CancelAllAlgoOpenOrders::OP,
            crate::usdm::rest_requests::CancelMultipleOrders::OP,
            crate::usdm::ws_requests::CancelOrder::OP,
            crate::usdm::ws_requests::CancelAlgoOrder::OP,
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
            crate::usdm::rest_requests::NewOrder::OP,
            crate::usdm::rest_requests::NewAlgoOrder::OP,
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
        let op = crate::usdm::rest_requests::PlaceMultipleOrders::OP;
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
            !super::cost(crate::usdm::rest_requests::ModifyOrder::OP, &reduce)
                .unwrap()
                .exit
                .is_eligible()
        );
        assert!(
            !super::cost(
                crate::usdm::rest_requests::AutoCancelAllOpenOrders::OP,
                &BTreeMap::new()
            )
            .unwrap()
            .exit
            .is_eligible()
        );
    }
}
