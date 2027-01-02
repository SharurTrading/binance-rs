// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which fields the type of a Spot order rules out. docs/spot-coinm-coverage.md#spot-order-types
//! lists the pages behind each rule.

use super::validation::text;
use crate::{Error, core::ParameterView};

pub(super) const MARKET_ICEBERG: &str = "an order that executes at market cannot be an iceberg";

// The table of the OCO legs gives a price only to the limit types, and a stop price only to
// the types that wait for one. A trailing delta is for those types too:
// https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-list-oco
// https://developers.binance.com/en/docs/products/spot/faqs/trailing-stop-faq
pub(super) fn validate(p: &impl ParameterView) -> Result<(), Error> {
    let trigger = p.contains_key("stopPrice") || p.contains_key("trailingDelta");
    match text(p, "type") {
        Some("STOP_LOSS" | "TAKE_PROFIT") if p.contains_key("price") => {
            Err(Error::Validation("STOP_LOSS and TAKE_PROFIT have no price"))
        }
        Some("MARKET" | "LIMIT" | "LIMIT_MAKER") if trigger => Err(Error::Validation(
            "a trigger needs a stop-loss or take-profit type",
        )),
        _ => validate_iceberg(p),
    }
}

// The order page gives `icebergQty` to the four limit types. The tables of the order lists ask
// for GTC and leave the type open, but a leg is an order of its type, and at market it never
// rests: docs/spot-coinm-coverage.md#where-the-pages-leave-the-iceberg-type-open
//
// An iceberg has to be GTC. A LIMIT_MAKER is that without naming a time in force. The pages
// disagree on whether it has to name one beside `icebergQty`, so the client does not ask for
// it; docs/spot-coinm-coverage.md#spot-iceberg-orders compares them:
// https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#new-order
// https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-list-oco
// https://developers.binance.com/en/docs/products/spot/errors
fn validate_iceberg(p: &impl ParameterView) -> Result<(), Error> {
    if !p.contains_key("icebergQty") {
        return Ok(());
    }
    let time_in_force = match text(p, "type") {
        Some("MARKET" | "STOP_LOSS" | "TAKE_PROFIT") => {
            return Err(Error::Validation(MARKET_ICEBERG));
        }
        Some("LIMIT_MAKER") if !p.contains_key("timeInForce") => Some("GTC"),
        _ => text(p, "timeInForce"),
    };
    if time_in_force != Some("GTC") {
        return Err(Error::Validation("iceberg requires GTC"));
    }
    Ok(())
}
