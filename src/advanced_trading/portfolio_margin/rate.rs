// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{
        Cost, Operation,
        rate::{
            DownloadQuota,
            reserve::{ExitEligibility, futures_reducing_placement},
        },
    },
};
use serde_json::Value;
use std::collections::BTreeMap;
pub(crate) fn cost(op: Operation, p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    let (single, all) = match op.name {
        "portfolioMarginUmTradingQuantitativeRulesIndicators" => (1, 10),
        "cmAccountTradeList" | "queryAllCmOrders" => (20, 40),
        "queryAllCmConditionalOrders"
        | "queryAllCurrentCmOpenConditionalOrders"
        | "queryAllCurrentCmOpenAlgoOrders"
        | "queryAllCurrentCmOpenOrders"
        | "queryAllCurrentUmOpenOrders"
        | "queryAllCurrentUmOpenAlgoOrders" => (1, 40),
        "queryUsersCmForceOrders" | "queryUsersUmForceOrders" => (20, 50),
        _ => (op.weight, op.weight),
    };
    let weight = if p.contains_key("symbol") {
        single
    } else {
        all
    };
    if weight == 0 {
        return Err(Error::Configuration("missing native endpoint weight"));
    }
    Ok(Cost {
        weight,
        exit: ExitEligibility::from_flag(exits(op.name, p)),
        rolling: match op.name {
            "bnbTransfer" => Some(crate::core::rate::RollingLimit {
                endpoint: op.path,
                window_millis: 600_000,
                requests: 10,
            }),
            "fundAutoCollection" => Some(crate::core::rate::RollingLimit {
                endpoint: op.path,
                window_millis: 3_600_000,
                requests: 500,
            }),
            _ => None,
        },
        orders60: match op.name {
            "newCmOrder"
            | "newUmOrder"
            | "newMarginOrder"
            | "newCmConditionalOrder"
            | "newCmAlgoOrder"
            | "newUmAlgoOrder"
            | "modifyCmOrder"
            | "modifyUmOrder" => 1,
            "marginAccountNewOco" => 2,
            _ => 0,
        },
        // Each job kind states its own monthly limit. Only the Futures products
        // document a transaction-history quota shared by both markets.
        download: match op.name {
            "getDownloadIdForUmFuturesOrderHistory" => Some(DownloadQuota::Orders),
            "getDownloadIdForUmFuturesTradeHistory" => Some(DownloadQuota::Trades),
            "getDownloadIdForUmFuturesTransactionHistory" => {
                Some(DownloadQuota::PortfolioUmTransactions)
            }
            "getDownloadIdForCmFuturesOrderHistory" => Some(DownloadQuota::PortfolioCmOrders),
            "getDownloadIdForCmFuturesTradeHistory" => Some(DownloadQuota::PortfolioCmTrades),
            "getDownloadIdForCmFuturesTransactionHistory" => {
                Some(DownloadQuota::PortfolioCmTransactions)
            }
            _ => None,
        },
        ..Cost::default()
    })
}

/// Whether a request only cancels orders or places one that can only reduce a Futures position.
///
/// The page names the Futures orders that reduce exposure:
/// <https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info>.
/// A Margin order states no such condition, whatever it repays.
fn exits(operation: &str, p: &BTreeMap<String, Value>) -> bool {
    match operation {
        "cancelUmOrder"
        | "cancelAllUmOpenOrders"
        | "cancelUmAlgoOrder"
        | "cancelAllUmAlgoOpenOrders"
        | "cancelCmOrder"
        | "cancelAllCmOpenOrders"
        | "cancelCmAlgoOrder"
        | "cancelAllCmAlgoOpenOrders"
        | "cancelCmConditionalOrder"
        | "cancelAllCmOpenConditionalOrders"
        | "cancelMarginAccountOrder"
        | "cancelMarginAccountOcoOrders"
        | "cancelMarginAccountAllOpenOrdersOnASymbol" => true,
        "newUmOrder" | "newCmOrder" | "newCmConditionalOrder" => {
            futures_reducing_placement("newOrder", p)
        }
        "newUmAlgoOrder" | "newCmAlgoOrder" => futures_reducing_placement("newAlgoOrder", p),
        _ => false,
    }
}

pub(crate) fn open_orders_cost(
    op: Operation,
    p: &BTreeMap<String, Value>,
    authority: Option<super::TradingSymbolCount>,
) -> Result<Cost, Error> {
    let mut cost = cost(op, p)?;
    if !p.contains_key("symbol") {
        let authority = authority.ok_or(Error::Validation(
            "current venue trading-symbol count required",
        ))?;
        cost.weight = op
            .weight
            .checked_mul(authority.count())
            .ok_or(Error::Validation("all-symbol request weight overflow"))?;
        cost.authority_expiry = Some(authority.expires_at_millis());
    }
    Ok(cost)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{advanced_trading::portfolio_margin::rest_requests as rest, core::Request};

    #[test]
    fn every_cancel_is_eligible_without_placing_orders() {
        let empty = BTreeMap::new();
        for op in [
            rest::CancelUmOrder::OP,
            rest::CancelAllUmOpenOrders::OP,
            rest::CancelUmAlgoOrder::OP,
            rest::CancelAllUmAlgoOpenOrders::OP,
            rest::CancelCmOrder::OP,
            rest::CancelAllCmOpenOrders::OP,
            rest::CancelCmAlgoOrder::OP,
            rest::CancelAllCmAlgoOpenOrders::OP,
            rest::CancelCmConditionalOrder::OP,
            rest::CancelAllCmOpenConditionalOrders::OP,
            rest::CancelMarginAccountOrder::OP,
            rest::CancelMarginAccountOcoOrders::OP,
            rest::CancelMarginAccountAllOpenOrdersOnASymbol::OP,
        ] {
            let cost = cost(op, &empty).unwrap();
            assert!(cost.exit.is_eligible(), "{}", op.name);
            assert_eq!(cost.placements(), 0, "{}", op.name);
        }
    }

    /// An amendment can grow an order, and a Margin order states no condition that it reduces.
    #[test]
    fn only_a_futures_order_that_must_reduce_is_eligible() {
        let with = |pairs: &[(&str, &str)]| -> BTreeMap<String, Value> {
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), Value::from(*value)))
                .collect()
        };
        let reducing = [
            with(&[("side", "SELL"), ("reduceOnly", "true")]),
            with(&[("side", "SELL"), ("positionSide", "LONG")]),
            with(&[("side", "BUY"), ("positionSide", "SHORT")]),
        ];
        let plain = [
            with(&[("side", "SELL")]),
            with(&[("side", "SELL"), ("reduceOnly", "false")]),
            with(&[("side", "SELL"), ("positionSide", "BOTH")]),
            with(&[("side", "BUY"), ("positionSide", "LONG")]),
        ];
        for op in [
            rest::NewUmOrder::OP,
            rest::NewCmOrder::OP,
            rest::NewCmConditionalOrder::OP,
            rest::NewUmAlgoOrder::OP,
            rest::NewCmAlgoOrder::OP,
        ] {
            for p in &reducing {
                assert!(cost(op, p).unwrap().exit.is_eligible(), "{} {p:?}", op.name);
            }
            for p in &plain {
                assert!(
                    !cost(op, p).unwrap().exit.is_eligible(),
                    "{} {p:?}",
                    op.name
                );
            }
        }
        for op in [
            rest::ModifyUmOrder::OP,
            rest::ModifyCmOrder::OP,
            rest::NewMarginOrder::OP,
            rest::MarginAccountNewOco::OP,
        ] {
            for p in &reducing {
                assert!(!cost(op, p).unwrap().exit.is_eligible(), "{}", op.name);
            }
        }
        let repaying = with(&[("side", "SELL"), ("sideEffectType", "AUTO_REPAY")]);
        let cost = cost(rest::NewMarginOrder::OP, &repaying).unwrap();
        assert!(!cost.exit.is_eligible());
    }
}
