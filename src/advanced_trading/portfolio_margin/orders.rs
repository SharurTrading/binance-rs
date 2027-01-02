// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which fields the type of a Portfolio Margin order requires and which it rules out.
//! `docs/advanced-trading-coverage.md#portfolio-margin-orders` names the pages.

use crate::{
    Decimal, Error,
    advanced_trading::validation::{Parameters, either, forbidden, required, text, truth},
};

pub(super) fn standard(op: &str, p: &Parameters) -> Result<(), Error> {
    positive(p, &["quoteOrderQty", "icebergQty"])?;
    let margin = op == "newMarginOrder";
    match text(p, "type") {
        Some("LIMIT" | "STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT") => {
            required(p, &["quantity", "timeInForce"])?;
            if !p.contains_key("priceMatch") {
                required(p, &["price"])?;
            }
        }
        Some("LIMIT_MAKER") if margin => required(p, &["quantity", "price"])?,
        Some("MARKET") => {
            if margin {
                either(p, "quantity", "quoteOrderQty")?;
            } else {
                required(p, &["quantity"])?;
            }
        }
        Some("STOP_LOSS" | "TAKE_PROFIT") if margin => required(p, &["quantity", "stopPrice"])?,
        _ => return Err(Error::Validation("Portfolio Margin native order type")),
    }
    if margin
        && matches!(
            text(p, "type"),
            Some("STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT")
        )
    {
        required(p, &["stopPrice"])?;
    }
    type_fields(p)?;
    if p.contains_key("priceMatch") {
        forbidden(p, &["price"])?;
    }
    if p.contains_key("quoteOrderQty") && p.contains_key("quantity") {
        return Err(Error::Validation(
            "base quantity conflicts with quote spend",
        ));
    }
    hedge(p)?;
    if text(p, "timeInForce") == Some("GTD") {
        required(p, &["goodTillDate"])?;
    }
    Ok(())
}

// Each parameter stands beside the sentence that gives it to some types and so rules out the
// others. Were the venue to ignore it, the order would trade at once or at any price:
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-margin-order
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-um-order
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-cm-order
// https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/common-definition
fn type_fields(p: &Parameters) -> Result<(), Error> {
    let kind = text(p, "type");
    // "Since `MARKET` orders have no price", said of Futures and of Cross Margin.
    if kind == Some("MARKET") && p.contains_key("price") {
        return Err(Error::Validation(
            "a Portfolio Margin MARKET order has no price",
        ));
    }
    // "only avaliable for `LIMIT`/`STOP`/`TAKE_PROFIT` order". Of these, the UM and CM order
    // endpoints take `LIMIT` alone.
    if kind != Some("LIMIT") && p.contains_key("priceMatch") {
        return Err(Error::Validation(
            "Portfolio Margin priceMatch needs a LIMIT order",
        ));
    }
    // "Used with `STOP_LOSS`, `STOP_LOSS_LIMIT`, `TAKE_PROFIT`, and `TAKE_PROFIT_LIMIT` orders."
    if matches!(kind, Some("MARKET" | "LIMIT" | "LIMIT_MAKER")) && p.contains_key("stopPrice") {
        return Err(Error::Validation(
            "a Portfolio Margin stop price needs a stop-loss or take-profit type",
        ));
    }
    // "Used with `LIMIT`, `STOP_LOSS_LIMIT`, and `TAKE_PROFIT_LIMIT` to create an iceberg order".
    if p.contains_key("icebergQty")
        && !matches!(
            kind,
            Some("LIMIT" | "STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT")
        )
    {
        return Err(Error::Validation(
            "a Portfolio Margin iceberg needs LIMIT, STOP_LOSS_LIMIT or TAKE_PROFIT_LIMIT",
        ));
    }
    Ok(())
}

// To sell, "Limit Price > Last Price > Stop Price". The page cuts its line for a pair that buys
// off after "Limit Price", so the venue answers for that side. Where the two prices lie around
// the last price is its answer too:
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#margin-account-new-oco
pub(super) fn oco(p: &Parameters) -> Result<(), Error> {
    positive(p, &["limitIcebergQty", "stopIcebergQty"])?;
    if p.contains_key("stopLimitPrice") {
        required(p, &["stopLimitTimeInForce"])?;
    } else if p.contains_key("stopIcebergQty") {
        // Without that price the leg is a STOP_LOSS, which the page of the single order leaves
        // out of the types that can be an iceberg.
        return Err(Error::Validation(
            "a Portfolio Margin stop iceberg needs stopLimitPrice",
        ));
    }
    if text(p, "side") == Some("SELL") && decimal(p, "price")? <= decimal(p, "stopPrice")? {
        return Err(Error::Validation(
            "the limit price of a Portfolio Margin sell pair must be above its stop price",
        ));
    }
    Ok(())
}

// `crate::core::validate_parameters` checks `quantity`, which every product has. These amounts
// belong to the Margin orders alone.
fn positive(p: &Parameters, names: &[&str]) -> Result<(), Error> {
    for name in names {
        if p.contains_key(*name) && decimal(p, name)? <= Decimal::ZERO {
            return Err(Error::Validation("positive Portfolio Margin magnitude"));
        }
    }
    Ok(())
}

fn decimal(p: &Parameters, name: &str) -> Result<Decimal, Error> {
    let value = p
        .get(name)
        .ok_or(Error::Validation("required Portfolio Margin parameter"))?;
    super::wire::parse_decimal(value)
        .map_err(|_| Error::Validation("Portfolio Margin financial parameter"))
}

fn hedge(p: &Parameters) -> Result<(), Error> {
    if text(p, "positionSide").is_some_and(|s| s != "BOTH") && p.contains_key("reduceOnly") {
        return Err(Error::Validation(
            "Portfolio Margin reduceOnly in Hedge Mode",
        ));
    }
    if truth(p, "closePosition") {
        forbidden(p, &["quantity", "reduceOnly"])?;
        if matches!(
            (text(p, "positionSide"), text(p, "side")),
            (Some("LONG"), Some("BUY")) | (Some("SHORT"), Some("SELL"))
        ) {
            return Err(Error::Validation("Portfolio Margin hedge close direction"));
        }
    }
    Ok(())
}

pub(super) fn conditional(op: &str, p: &Parameters) -> Result<(), Error> {
    let kind = text(
        p,
        if op == "newCmConditionalOrder" {
            "strategyType"
        } else {
            "type"
        },
    );
    let trigger = if op == "newCmConditionalOrder" {
        "stopPrice"
    } else {
        "triggerPrice"
    };
    match kind {
        Some("STOP" | "TAKE_PROFIT") => {
            required(p, &["quantity", trigger])?;
            if !p.contains_key("priceMatch") {
                required(p, &["price"])?;
            }
        }
        Some("STOP_MARKET" | "TAKE_PROFIT_MARKET") => {
            required(p, &[trigger])?;
            if !truth(p, "closePosition") {
                required(p, &["quantity"])?;
            }
        }
        Some("TRAILING_STOP_MARKET") => required(p, &["quantity", "callbackRate"])?,
        _ => return Err(Error::Validation("Portfolio Margin conditional order type")),
    }
    if p.contains_key("priceMatch") {
        forbidden(p, &["price"])?;
    }
    if truth(p, "closePosition") && !matches!(kind, Some("STOP_MARKET" | "TAKE_PROFIT_MARKET")) {
        return Err(Error::Validation(
            "Portfolio Margin closePosition order type",
        ));
    }
    trailing_fields(op, kind, p)?;
    hedge(p)
}

// "Used with `TRAILING_STOP_MARKET`" stands beside the activation price and the callback rate on
// all three pages. Only the page of the strategy order gives its stop price and its price
// protection to the other types:
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-um-algo-order
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-cm-algo-order
// https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-cm-conditional-order
fn trailing_fields(op: &str, kind: Option<&str>, p: &Parameters) -> Result<(), Error> {
    if kind != Some("TRAILING_STOP_MARKET") {
        if ["activationPrice", "activatePrice", "callbackRate"]
            .iter()
            .any(|name| p.contains_key(*name))
        {
            return Err(Error::Validation(
                "a Portfolio Margin activation price or callback rate needs TRAILING_STOP_MARKET",
            ));
        }
        return Ok(());
    }
    if op == "newCmConditionalOrder" {
        if p.contains_key("stopPrice") {
            return Err(Error::Validation(
                "a Portfolio Margin trailing strategy has no stop price",
            ));
        }
        // "false" is the default, so it states nothing that the page rules out.
        if truth(p, "priceProtect") {
            return Err(Error::Validation(
                "a Portfolio Margin trailing strategy has no price protection",
            ));
        }
    }
    Ok(())
}
