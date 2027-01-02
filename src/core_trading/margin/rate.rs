// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{Cost, Operation, rate::RollingLimit, sapi::SapiCost},
};
use serde_json::Value;
use std::collections::BTreeMap;
pub(crate) fn cost(op: Operation, p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    // The pinned weight is the one without these parameters.
    let weight = match op.name {
        "queryCrossMarginFeeData" if p.contains_key("coin") => 1,
        "queryIsolatedMarginFeeData" if p.contains_key("symbol") => 1,
        "queryMarginAccountsOpenOrders" if !p.contains_key("symbol") => {
            return Err(Error::Configuration(
                "Margin trading-symbol count authority required",
            ));
        }
        "marginAccountNewOrder"
        | "marginAccountNewOco"
        | "marginAccountNewOto"
        | "marginAccountNewOtoco"
            if p.get("sideEffectType")
                .and_then(Value::as_str)
                .is_some_and(|s| matches!(s, "MARGIN_BUY" | "AUTO_BORROW_REPAY")) =>
        {
            1500
        }
        _ => op.weight,
    };
    Ok(Cost {
        exit: crate::core::rate::reserve::ExitEligibility::from_flag(matches!(
            op.name,
            "marginAccountCancelOrder"
                | "marginAccountCancelOco"
                | "marginAccountCancelAllOpenOrdersOnASymbol"
        )),
        sapi: Some(SapiCost::new(&op, weight)?),
        orders10: match op.name {
            "marginAccountNewOrder" => 1,
            "marginAccountNewOco" | "marginAccountNewOto" => 2,
            "marginAccountNewOtoco" => 3,
            _ => 0,
        },
        // One exchange in six hours, which the page's Chinese note calls a request limit:
        // https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#small-liability-exchange
        rolling: (op.name == "smallLiabilityExchange").then_some(RollingLimit {
            endpoint: op.path,
            window_millis: 21_600_000,
            requests: 1,
        }),
        ..Cost::default()
    })
}

/// Parse native account order authority completely before shared state is changed.
pub(crate) fn order_windows(
    response: &super::rest_models::QueryCurrentMarginOrderCountUsageResponse,
) -> Result<Vec<(u64, u64, u64)>, Error> {
    if response.is_empty() {
        return Err(Error::Validation("missing Margin order quota evidence"));
    }
    let mut windows = std::collections::BTreeMap::new();
    for item in response {
        if item.rate_limit_type != "ORDERS" {
            return Err(Error::Validation("unknown Margin quota type"));
        }
        let interval = match item.interval.as_str() {
            "SECOND" => 1000_u64,
            "MINUTE" => 60_000,
            "HOUR" => 3_600_000,
            "DAY" => 86_400_000,
            _ => return Err(Error::Validation("unknown Margin quota interval")),
        };
        let multiplier = u64::try_from(item.interval_num)
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Error::Validation("Margin quota interval"))?;
        let window = interval
            .checked_mul(multiplier)
            .ok_or(Error::Validation("Margin quota interval overflow"))?;
        let count =
            u64::try_from(item.count).map_err(|_| Error::Validation("Margin order count"))?;
        let limit = u64::try_from(item.limit)
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Error::Validation("Margin order limit"))?;
        if windows.insert(window, (count, limit)).is_some() {
            return Err(Error::Validation("duplicate Margin quota interval"));
        }
    }
    Ok(windows
        .into_iter()
        .map(|(window, (count, limit))| (window, count, limit))
        .collect())
}

/// The endpoint counts an all-symbol query as N requests, each carrying its 10 IP weight.
/// Local authority never becomes a wire parameter; expiry is checked by HTTP twice.
pub(crate) fn open_orders_cost(
    op: Operation,
    parameters: &BTreeMap<String, Value>,
    authority: Option<super::TradingSymbolCount>,
) -> Result<Cost, Error> {
    if parameters.contains_key("symbol") {
        return cost(op, parameters);
    }
    let authority = authority.ok_or(Error::Configuration(
        "Margin trading-symbol count authority required",
    ))?;
    Ok(Cost {
        authority_expiry: Some(authority.expires_at_millis()),
        sapi: Some(SapiCost::new(&op, authority.weight())?),
        ..Cost::default()
    })
}

#[cfg(test)]
mod tests {
    /// A minute admits 12,000 by IP and 180,000 by account for one endpoint. Only a weight that
    /// counts by account leaves a second account its own allowance.
    #[test]
    fn weights_that_depend_on_the_parameters_are_charged_in_full() {
        use crate::core::{Budgets, Request};
        use crate::margin::rest_requests as rest;
        use serde_json::Value;
        use std::collections::BTreeMap;
        let with =
            |name: &str, value: &str| BTreeMap::from([(name.to_owned(), Value::from(value))]);
        let none = BTreeMap::new;
        let all = rest::QueryCrossMarginFeeData::OP;
        let isolated = rest::QueryIsolatedMarginFeeData::OP;
        let (order, oco) = (
            rest::MarginAccountNewOrder::OP,
            rest::MarginAccountNewOco::OP,
        );
        let (oto, otoco) = (
            rest::MarginAccountNewOto::OP,
            rest::MarginAccountNewOtoco::OP,
        );
        for (op, parameters, by_account, admitted) in [
            (all, none(), false, 12_000 / 5),
            (all, with("coin", "BTC"), false, 12_000),
            (isolated, none(), false, 12_000 / 10),
            (isolated, with("symbol", "BTCUSDT"), false, 12_000),
            (order, none(), true, 180_000 / 6),
            (order, with("sideEffectType", "MARGIN_BUY"), true, 120),
            (
                order,
                with("sideEffectType", "AUTO_BORROW_REPAY"),
                true,
                120,
            ),
            (
                order,
                with("sideEffectType", "AUTO_REPAY"),
                true,
                180_000 / 6,
            ),
            (oco, with("sideEffectType", "MARGIN_BUY"), true, 120),
            (oto, with("sideEffectType", "MARGIN_BUY"), true, 120),
            (otoco, with("sideEffectType", "MARGIN_BUY"), true, 120),
        ] {
            let budgets = Budgets::sapi().unwrap();
            let mut cost = super::cost(op, &parameters).unwrap();
            // Only the weight is measured here, not the order quota beside it.
            cost.orders10 = 0;
            for _ in 0..admitted {
                budgets.admit(cost, 0).unwrap();
            }
            assert!(
                budgets.admit(cost, 0).is_err(),
                "{} {parameters:?}",
                op.name
            );
            let other = budgets.for_account().admit(cost, 0);
            assert_eq!(other.is_ok(), by_account, "{} {parameters:?}", op.name);
        }
    }

    #[test]
    fn native_pure_cancellations_are_eligible_without_placing_orders() {
        use crate::core::Request;
        let empty = std::collections::BTreeMap::new();
        for op in [
            crate::margin::rest_requests::MarginAccountCancelOrder::OP,
            crate::margin::rest_requests::MarginAccountCancelOco::OP,
            crate::margin::rest_requests::MarginAccountCancelAllOpenOrdersOnASymbol::OP,
        ] {
            let cost = super::cost(op, &empty).unwrap();
            assert!(cost.exit.is_eligible(), "{}", op.name);
            assert_eq!(cost.orders10, 0, "{}", op.name);
            assert_eq!(cost.orders60, 0, "{}", op.name);
        }
    }

    #[test]
    fn repay_flags_do_not_make_margin_placements_eligible() {
        use crate::core::Request;
        let p = std::collections::BTreeMap::from([(
            "sideEffectType".into(),
            serde_json::json!("AUTO_REPAY"),
        )]);
        assert!(
            !super::cost(crate::margin::rest_requests::MarginAccountNewOrder::OP, &p)
                .unwrap()
                .exit
                .is_eligible()
        );
    }
}
