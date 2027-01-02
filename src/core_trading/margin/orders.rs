// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which fields the type of a Margin order requires and which it rules out.
//! `docs/margin-coverage.md#order-types` names the pages behind each rule.

use super::validation::{required, text};
use crate::Error;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) const NO_TRIGGER: &str = "a Margin trigger needs a stop-loss or take-profit type";
pub(super) const AT_MARKET: &str = "a Margin order that executes at market cannot be an iceberg";

/// Check one order or order-list leg under its `prefix`. Both pending legs of an OTOCO share
/// `pendingQuantity`, so the caller names the parameter that holds the leg's quantity.
pub(super) fn order(
    p: &BTreeMap<String, Value>,
    prefix: &str,
    quantity: &str,
    has_quote: bool,
) -> Result<(), Error> {
    let key = |plain: &str, capitalized: &str| {
        if prefix.is_empty() {
            plain.to_owned()
        } else {
            format!("{prefix}{capitalized}")
        }
    };
    let kind = key("type", "Type");
    let price = key("price", "Price");
    let tif = key("timeInForce", "TimeInForce");
    let stop = key("stopPrice", "StopPrice");
    let trailing = key("trailingDelta", "TrailingDelta");
    let iceberg = key("icebergQty", "IcebergQty");
    let quote = has_quote && p.contains_key("quoteOrderQty");
    if quote && p.contains_key(quantity) {
        return Err(Error::Validation(
            "Margin base quantity conflicts with quote spend",
        ));
    }
    match text(p, &kind) {
        Some("MARKET") => {
            if p.contains_key(quantity) == quote {
                return Err(Error::Validation("Margin MARKET amount direction"));
            }
            // "Since `MARKET` orders have no price":
            // https://developers.binance.com/en/docs/products/margin-trading/common-definition
            if p.contains_key(&price) {
                return Err(Error::Validation("a Margin MARKET order has no price"));
            }
        }
        Some("LIMIT") => required(p, &[quantity, &price, &tif])?,
        Some("LIMIT_MAKER") => required(p, &[quantity, &price])?,
        Some("STOP_LOSS" | "TAKE_PROFIT" | "STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT") => {
            required(p, &[quantity])?;
            if !p.contains_key(&stop) && !p.contains_key(&trailing) {
                return Err(Error::Validation("Margin stop trigger required"));
            }
            if matches!(
                text(p, &kind),
                Some("STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT")
            ) {
                required(p, &[&price, &tif])?;
            }
        }
        _ => return Err(Error::Validation("Margin order type")),
    }
    if quote && text(p, &kind) != Some("MARKET") {
        return Err(Error::Validation("Margin quote spend requires MARKET"));
    }
    // `stopPrice` and `trailingDelta` are "Used with `STOP_LOSS`, `STOP_LOSS_LIMIT`,
    // `TAKE_PROFIT`, and `TAKE_PROFIT_LIMIT` orders". An order of a list is an order of its type.
    // Were the venue to ignore the trigger of another type, that order would trade at once:
    // https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-order
    if matches!(text(p, &kind), Some("MARKET" | "LIMIT" | "LIMIT_MAKER"))
        && (p.contains_key(&stop) || p.contains_key(&trailing))
    {
        return Err(Error::Validation(NO_TRIGGER));
    }
    if p.contains_key(&iceberg) {
        validate_iceberg(
            text(p, &kind),
            text(p, &tif),
            prefix.is_empty() && !p.contains_key(&tif),
        )?;
    }
    Ok(())
}

// `icebergQty` is "Used with `LIMIT`, `STOP_LOSS_LIMIT`, and `TAKE_PROFIT_LIMIT`". The OTO and
// OTOCO pages give an iceberg quantity to a LIMIT_MAKER too, but nothing gives one to a type that
// executes at market and never rests.
//
// An iceberg has to be GTC (-1124), and the tables of the order lists ask each leg to say so,
// whatever its type. The page of the single order does not ask that of a LIMIT_MAKER, so there
// its time in force may stay unstated. docs/margin-coverage.md#iceberg-orders compares the pages:
// https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-order
// https://developers.binance.com/en/docs/products/margin-trading/error-code
fn validate_iceberg(
    kind: Option<&str>,
    time_in_force: Option<&str>,
    may_be_unstated: bool,
) -> Result<(), Error> {
    match kind {
        Some("MARKET" | "STOP_LOSS" | "TAKE_PROFIT") => Err(Error::Validation(AT_MARKET)),
        Some("LIMIT_MAKER") if may_be_unstated => Ok(()),
        _ if time_in_force == Some("GTC") => Ok(()),
        _ => Err(Error::Validation("Margin iceberg requires GTC")),
    }
}
