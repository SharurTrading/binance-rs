// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{Decimal, Error};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
pub(super) fn text<'a>(p: &'a BTreeMap<String, Value>, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str)
}
pub(super) fn required(p: &BTreeMap<String, Value>, keys: &[&str]) -> Result<(), Error> {
    if keys.iter().any(|k| !p.contains_key(*k)) {
        return Err(Error::Validation("required Margin parameter"));
    }
    Ok(())
}
fn validate_magnitudes(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    crate::core::validate_parameters(p, &[], &[], &[])?;
    for (k, v) in p {
        if v.as_str().is_some_and(str::is_empty) {
            return Err(Error::Validation("empty Margin parameter"));
        }
        if matches!(
            k.as_str(),
            "amount"
                | "quantity"
                | "quoteOrderQty"
                | "price"
                | "stopPrice"
                | "stopLimitPrice"
                | "icebergQty"
                | "limitIcebergQty"
                | "stopIcebergQty"
                | "workingPrice"
                | "workingQuantity"
                | "workingIcebergQty"
                | "pendingPrice"
                | "pendingStopPrice"
                | "pendingQuantity"
                | "pendingIcebergQty"
                | "pendingAbovePrice"
                | "pendingAboveStopPrice"
                | "pendingAboveIcebergQty"
                | "pendingBelowPrice"
                | "pendingBelowStopPrice"
                | "pendingBelowIcebergQty"
                | "pendingTrailingDelta"
                | "pendingAboveTrailingDelta"
                | "pendingBelowTrailingDelta"
        ) {
            let amount = super::wire::parse_decimal(v)
                .map_err(|_| Error::Validation("Margin financial parameter"))?;
            if k != "price" && !k.ends_with("Price") && amount <= Decimal::ZERO {
                return Err(Error::Validation("positive Margin magnitude"));
            }
        }
        if matches!(
            k.as_str(),
            "limit" | "size" | "current" | "tier" | "trailingDelta"
        ) && v.as_i64().is_none_or(|n| n <= 0)
        {
            return Err(Error::Validation("positive Margin integer"));
        }
        if matches!(k.as_str(), "startTime" | "endTime" | "vipLevel")
            && v.as_i64().is_none_or(|n| n < 0)
        {
            return Err(Error::Validation("nonnegative Margin integer"));
        }
    }
    Ok(())
}

fn validate_range(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    if let (Some(s), Some(e)) = (
        p.get("startTime").and_then(Value::as_i64),
        p.get("endTime").and_then(Value::as_i64),
    ) {
        let duration = e
            .checked_sub(s)
            .ok_or(Error::Validation("Margin time range"))?;
        let max = match op {
            "queryCrossIsolatedMarginCapitalFlow" | "queryCrossIsolatedMarginCapitalFlowV2" => {
                Some(604_800_000)
            }
            "queryMarginAccountsAllOrders" | "queryMarginAccountsTradeList" => Some(86_399_999),
            "getCrossMarginTransferHistory" | "getInterestHistory" => Some(2_592_000_000),
            // "1 months"; the longest month has 31 days.
            "queryMarginInterestRateHistory" => Some(2_678_400_000),
            // The records of one asset may span 30 days, those of every asset 7. `txId` takes
            // precedence over the times, so beside it they select nothing:
            // https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/borrow-repay#query-borrow-repay-records-in-margin-account
            "queryBorrowRepayRecordsInMarginAccount" if !p.contains_key("txId") => {
                Some(if p.contains_key("asset") {
                    2_592_000_000
                } else {
                    604_800_000
                })
            }
            "queryLiquidationLoanRepayHistory" => Some(7_776_000_000),
            _ => None,
        };
        if duration < 0 || max.is_some_and(|m| duration > m) {
            return Err(Error::Validation("Margin time range"));
        }
    }
    Ok(())
}

fn validate_scope_and_lists(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    // The hourly rate is read for assets; its `isIsolated` comes with no symbol parameter.
    if op != "getFutureHourlyInterestRate"
        && (text(p, "isIsolated") == Some("TRUE")
            || p.get("isIsolated") == Some(&Value::Bool(true)))
        && !p.contains_key("symbol")
    {
        return Err(Error::Validation("isolated Margin symbol required"));
    }
    // https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#create-special-key
    if text(p, "ip").is_some_and(|addresses| addresses.split(',').count() > 30) {
        return Err(Error::Validation("Margin special key IP list limit"));
    }
    for (key, max) in [("symbols", 5), ("assets", 20), ("assetNames", 10)] {
        if let Some(v) = text(p, key) {
            let members = v.split(',').collect::<Vec<_>>();
            let mut seen = BTreeSet::new();
            if members.len() > max {
                return Err(Error::Validation("Margin list limit"));
            }
            for v in members {
                if v.trim() != v || !seen.insert(v) {
                    return Err(Error::Validation("Margin identity list"));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn validate(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    validate_magnitudes(p)?;
    validate_range(op, p)?;
    validate_scope_and_lists(op, p)?;
    match op {
        "marginAccountNewOrder" => super::orders::order(p, "", "quantity", true)?,
        "marginAccountNewOco" => super::order_lists::validate_oco(p)?,
        "marginAccountNewOto" => super::order_lists::validate_oto(p)?,
        "marginAccountNewOtoco" => super::order_lists::validate_otoco(p)?,
        "queryMarginAccountsOrder" | "marginAccountCancelOrder"
            if !p.contains_key("orderId") && !p.contains_key("origClientOrderId") =>
        {
            return Err(Error::Validation("Margin order identity required"));
        }
        "queryMarginAccountsOco"
            if !p.contains_key("orderListId") && !p.contains_key("origClientOrderId") =>
        {
            return Err(Error::Validation("Margin OCO identity required"));
        }
        "marginAccountCancelOco"
            if !p.contains_key("orderListId") && !p.contains_key("listClientOrderId") =>
        {
            return Err(Error::Validation("Margin OCO identity required"));
        }
        "queryMarginAccountsAllOco"
            if p.contains_key("fromId")
                && (p.contains_key("startTime") || p.contains_key("endTime")) =>
        {
            return Err(Error::Validation("Margin OCO ID/time conflict"));
        }
        "queryPreventedMatches"
            if p.contains_key("orderId") == p.contains_key("preventedMatchId")
                || (p.contains_key("fromPreventedMatchId") && !p.contains_key("orderId")) =>
        {
            return Err(Error::Validation("Margin prevented match selection"));
        }
        "deleteSpecialKey" if p.contains_key("apiKey") == p.contains_key("apiName") => {
            return Err(Error::Validation("Margin special key selection"));
        }
        "adjustCrossMarginMaxLeverage"
            if !p
                .get("maxLeverage")
                .and_then(Value::as_i64)
                .is_some_and(|n| matches!(n, 3 | 5 | 10)) =>
        {
            return Err(Error::Validation("Margin maximum leverage"));
        }
        "marginManualLiquidation"
            if text(p, "type") == Some("ISOLATED") && !p.contains_key("symbol") =>
        {
            return Err(Error::Validation("isolated liquidation symbol required"));
        }
        _ => (),
    }
    Ok(())
}
pub(crate) fn validate_time(p: &BTreeMap<String, Value>, _now: u64) -> Result<(), Error> {
    crate::core::validate_parameters(p, &[], &[], &[])
}
/// Whether an answer refuses an operation that is itself a repayment.
pub(crate) fn definitive_repayment(status: u16, value: &Value) -> bool {
    use super::error_codes::{DEFINITIVE, DOCUMENTED_ELSEWHERE};
    use crate::core::error::documented_refusal;
    documented_refusal(status, value, &DEFINITIVE)
        || documented_refusal(status, value, &DOCUMENTED_ELSEWHERE)
}

/// Whether an answer refuses any other operation. A repayment code does not: the operation
/// can be done already, with only the repayment that follows it refused.
pub(crate) fn definitive(status: u16, value: &Value) -> bool {
    definitive_repayment(status, value)
        && !crate::core::error::documented_refusal(status, value, &super::error_codes::REPAYMENT)
}

pub(crate) fn future_open_order_lists(p: &BTreeMap<String, Value>, now: u64) -> Result<(), Error> {
    if now < 1_791_936_000_000 {
        return Err(Error::Validation(
            "Margin open OTO/OTOCO endpoint effective 2026-10-14 UTC",
        ));
    }
    validate_time(p, now)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_backend_timeout_or_venue_failure_is_never_a_refusal() {
        let reply = json!({"code": -3045});
        assert!(super::definitive(400, &reply));
        for status in [408, 500, 503] {
            assert!(!super::definitive(status, &reply), "{status}");
        }
    }
}
