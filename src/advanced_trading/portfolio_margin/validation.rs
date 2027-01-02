// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::orders;
use crate::{
    Error,
    advanced_trading::validation::{Parameters, common, either, forbidden, range, text, together},
};
use serde_json::Value;
pub(crate) fn validate(op: &str, p: &Parameters) -> Result<(), Error> {
    common(p)?;
    if matches!(op, "newCmOrder" | "newUmOrder")
        && text(p, "newClientOrderId").is_some_and(|id| id.len() > 32)
    {
        return Err(Error::Validation(
            "Portfolio Margin UM/CM client order ID exceeds 32 characters",
        ));
    }
    if matches!(op, "newUmOrder" | "newCmOrder" | "newMarginOrder") {
        orders::standard(op, p)?;
    }
    if matches!(
        op,
        "cancelCmOrder"
            | "modifyCmOrder"
            | "queryCmOrder"
            | "queryCurrentCmOpenOrder"
            | "queryCmModifyOrderHistory"
            | "cancelUmOrder"
            | "modifyUmOrder"
            | "queryUmOrder"
            | "queryCurrentUmOpenOrder"
            | "queryUmModifyOrderHistory"
            | "cancelMarginAccountOrder"
            | "queryMarginAccountOrder"
    ) {
        either(p, "orderId", "origClientOrderId")?;
    }
    if matches!(
        op,
        "newCmConditionalOrder" | "newCmAlgoOrder" | "newUmAlgoOrder"
    ) {
        orders::conditional(op, p)?;
    }
    if matches!(
        op,
        "cancelCmConditionalOrder"
            | "queryCmConditionalOrderHistory"
            | "queryCurrentCmOpenConditionalOrder"
    ) {
        either(p, "strategyId", "newClientStrategyId")?;
    }
    if matches!(
        op,
        "cancelCmAlgoOrder"
            | "queryCurrentCmOpenAlgoOrder"
            | "cancelUmAlgoOrder"
            | "queryCurrentUmOpenAlgoOrder"
    ) {
        either(p, "algoId", "clientAlgoId")?;
    }
    if op == "cancelMarginAccountOcoOrders" {
        either(p, "orderListId", "listClientOrderId")?;
    }
    // Its page describes the second as `listClientOrderId`, but names it `origClientOrderId`:
    // https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-margin-accounts-oco
    if op == "queryMarginAccountsOco" {
        either(p, "orderListId", "origClientOrderId")?;
    }
    if matches!(op, "queryMarginLoanRecord" | "queryMarginRepayRecord") {
        either(p, "txId", "startTime")?;
    }
    if op == "marginAccountNewOco" {
        orders::oco(p)?;
    }
    if op == "fundCollectionByAsset" {
        if text(p, "asset") == Some("BNB") {
            return Err(Error::Validation(
                "Portfolio Margin BNB uses its dedicated transfer endpoint",
            ));
        }
        together(p, "amount", "futureType")?;
    }
    if matches!(op, "modifyUmOrder" | "modifyCmOrder") {
        either(p, "price", "priceMatch")?;
        if p.contains_key("priceMatch") {
            forbidden(p, &["price"])?;
        }
    }
    if let Some(value) = p.get("callbackRate") {
        let rate = super::wire::parse_decimal(value)
            .map_err(|_| Error::Validation("Portfolio Margin callback rate"))?;
        let maximum = if op == "newCmConditionalOrder" { 5 } else { 20 };
        if rate < crate::Decimal::new(1, 1) || rate > crate::Decimal::from(maximum) {
            return Err(Error::Validation(
                "Portfolio Margin native callback rate range",
            ));
        }
    }
    trade_history(op, p)
}
fn trade_history(op: &str, p: &Parameters) -> Result<(), Error> {
    if matches!(op, "cmAccountTradeList" | "queryAllCmOrders") {
        either(p, "symbol", "pair")?;
        if p.contains_key("symbol") && p.contains_key("pair") {
            return Err(Error::Validation(
                "Portfolio Margin symbol conflicts with pair",
            ));
        }
    }
    // Only the Chinese note says so:
    // https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-cm-position-information
    if op == "queryCmPositionInformation" && p.contains_key("marginAsset") {
        forbidden(p, &["pair"])?;
    }
    if op == "cmAccountTradeList" {
        if p.contains_key("pair") {
            forbidden(p, &["fromId", "orderId"])?;
        }
        range(p, 86_400_000, false)?;
    }
    if matches!(op, "cmAccountTradeList" | "umAccountTradeList") && p.contains_key("fromId") {
        forbidden(p, &["startTime", "endTime"])?;
    }
    let interval = match op {
        "getCmIncomeHistory" => Some((200, false)),
        "getMarginBorrowLoanInterestHistory"
        | "queryMarginLoanRecord"
        | "queryMarginRepayRecord"
        | "queryPortfolioMarginNegativeBalanceInterestHistory" => Some((30, false)),
        "queryAllCmConditionalOrders"
        | "queryAllUmOrders"
        | "queryCmAlgoOrderHistory"
        | "queryUmAlgoOrderHistory" => Some((7, true)),
        "umAccountTradeList" => Some((7, false)),
        "marginAccountTradeList" => Some((1, true)),
        // "1 year"; the longest has 366 days.
        "getDownloadIdForCmFuturesOrderHistory"
        | "getDownloadIdForCmFuturesTradeHistory"
        | "getDownloadIdForCmFuturesTransactionHistory"
        | "getDownloadIdForUmFuturesOrderHistory"
        | "getDownloadIdForUmFuturesTradeHistory"
        | "getDownloadIdForUmFuturesTransactionHistory" => Some((366, false)),
        // "3 months"; the longest three have 92 days.
        "queryUserNegativeBalanceAutoExchangeRecord" => Some((92, false)),
        _ => None,
    };
    if let Some((days, strict)) = interval {
        range(p, days * 86_400_000, strict)?;
    }
    Ok(())
}
pub(crate) fn validate_time(p: &Parameters, now: u64) -> Result<(), Error> {
    if text(p, "timeInForce") == Some("GTD") {
        let date = p
            .get("goodTillDate")
            .and_then(Value::as_i64)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(Error::Validation("Portfolio Margin GTD timestamp"))?;
        let minimum = now
            .checked_add(600_000)
            .ok_or(Error::Validation("Portfolio Margin GTD overflow"))?;
        if date / 1000 <= minimum / 1000 || date >= 253_402_300_799_000 {
            return Err(Error::Validation("Portfolio Margin GTD timing"));
        }
    }
    Ok(())
}

/// Whether an answer refuses an operation that is itself a repayment.
pub(crate) fn definitive_repayment(status: u16, value: &serde_json::Value) -> bool {
    // General Info marks these 503 replies as failures.
    crate::core::error::documented_503_failure(status, value)
        || (status == 503 && value.get("code").and_then(Value::as_i64) == Some(-1008))
        || crate::core::error::documented_refusal(status, value, &super::error_codes::DEFINITIVE)
}

/// Whether an answer refuses any other operation. A repayment code does not: the operation
/// can be done already, with only the repayment that follows it refused.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    definitive_repayment(status, value)
        && !crate::core::error::documented_refusal(status, value, &super::error_codes::REPAYMENT)
}

pub(crate) fn response_failed(_op: &str, value: &serde_json::Value) -> bool {
    value.get("success") == Some(&serde_json::Value::Bool(false))
        || value
            .get("code")
            .is_some_and(|code| code.as_i64() != Some(200) && code.as_str() != Some("200"))
}
