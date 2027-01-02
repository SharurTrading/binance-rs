// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What the Margin pages document about the orders of a list and how they fit together.
//! `docs/margin-coverage.md#order-lists` compares the pages.

use super::{
    orders::{AT_MARKET, NO_TRIGGER, order},
    validation::{required, text},
};
use crate::{Decimal, Error};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Buy,
    Sell,
}

/// What an order of a pair does: rest at its limit price, or wait for its stop price.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PairLeg {
    Limit,
    Stop,
}

pub(super) fn validate_oco(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    if p.contains_key("stopLimitPrice") != p.contains_key("stopLimitTimeInForce") {
        return Err(Error::Validation(
            "Margin stop limit price/timeInForce pair",
        ));
    }
    if p.contains_key("stopIcebergQty") && text(p, "stopLimitTimeInForce") != Some("GTC") {
        return Err(Error::Validation("Margin stop iceberg requires GTC"));
    }
    validate_pair_prices(p, "side", "price", "stopPrice")
}

pub(super) fn validate_oto(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    validate_triggered(p)?;
    order(p, "working", "workingQuantity", false)?;
    order(p, "pending", "pendingQuantity", false)?;
    if p.contains_key("pendingTrailingDelta") {
        required(p, &["pendingPrice"])?;
    }
    Ok(())
}

pub(super) fn validate_otoco(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    validate_triggered(p)?;
    order(p, "working", "workingQuantity", false)?;
    let above = validate_pair(p)?;
    if !p.contains_key("pendingBelowType") {
        validate_untyped_below(p, above)?;
    }
    for prefix in ["pendingAbove", "pendingBelow"] {
        // `validate_untyped_below` checks the order below where its type is left out.
        if p.contains_key(&format!("{prefix}Type")) {
            order(p, prefix, "pendingQuantity", false)?;
        }
        if p.contains_key(&format!("{prefix}IcebergQty"))
            && text(p, &format!("{prefix}TimeInForce")) != Some("GTC")
        {
            return Err(Error::Validation("Margin iceberg requires GTC"));
        }
        if p.contains_key(&format!("{prefix}TrailingDelta")) {
            required(p, &[&format!("{prefix}Price")])?;
        }
    }
    let (limit, stop) = match above {
        PairLeg::Limit => ("pendingAbovePrice", "pendingBelowStopPrice"),
        PairLeg::Stop => ("pendingBelowPrice", "pendingAboveStopPrice"),
    };
    validate_pair_prices(p, "pendingSide", limit, stop)
}

// The venue refuses pending orders on the side of the working order with -2018, and of another
// quantity with -2017. The page states no exception to either rule:
// https://developers.binance.com/en/docs/products/margin-trading/error-code
fn validate_triggered(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    if side(p, "workingSide")? == side(p, "pendingSide")? {
        return Err(Error::Validation(
            "Margin pendingSide must be the opposite of workingSide",
        ));
    }
    if decimal(p, "workingQuantity")? != decimal(p, "pendingQuantity")? {
        return Err(Error::Validation(
            "Margin pendingQuantity must equal workingQuantity",
        ));
    }
    Ok(())
}

// The pending orders of an OTOCO follow the rules of an OCO, which is a limit order and a
// stop-loss order. The venue refuses two contingent orders with -1110 and none with -1122. To
// sell, the limit price is above the last price and the stop price below it; to buy, it is the
// other way round:
// https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-otoco
// https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oco
// https://developers.binance.com/en/docs/products/margin-trading/error-code
fn validate_pair(p: &BTreeMap<String, Value>) -> Result<PairLeg, Error> {
    let above = pair_leg(p, "pendingAboveType")?;
    if p.contains_key("pendingBelowType") && above == pair_leg(p, "pendingBelowType")? {
        return Err(Error::Validation(match above {
            PairLeg::Limit => "a Margin pair needs a stop-loss leg",
            PairLeg::Stop => "a Margin pair needs a LIMIT_MAKER leg",
        }));
    }
    match (side(p, "pendingSide")?, above) {
        (Side::Buy, PairLeg::Stop) | (Side::Sell, PairLeg::Limit) => Ok(above),
        (Side::Buy, PairLeg::Limit) => Err(Error::Validation(
            "the LIMIT_MAKER leg of a Margin buy pair must be below",
        )),
        (Side::Sell, PairLeg::Stop) => Err(Error::Validation(
            "the LIMIT_MAKER leg of a Margin sell pair must be above",
        )),
    }
}

// The native below type is optional, and its absence does not authorize inventing it. The order
// above still leaves only the other half of the pair for it, so a field that no type of that half
// can have is refused. What the type would require stays the venue's answer.
fn validate_untyped_below(p: &BTreeMap<String, Value>, above: PairLeg) -> Result<(), Error> {
    match above {
        PairLeg::Stop
            if p.contains_key("pendingBelowStopPrice")
                || p.contains_key("pendingBelowTrailingDelta") =>
        {
            Err(Error::Validation(NO_TRIGGER))
        }
        // A STOP_LOSS cannot be an iceberg, and a STOP_LOSS_LIMIT states its price.
        PairLeg::Limit
            if p.contains_key("pendingBelowIcebergQty") && !p.contains_key("pendingBelowPrice") =>
        {
            Err(Error::Validation(AT_MARKET))
        }
        PairLeg::Limit | PairLeg::Stop => Ok(()),
    }
}

// The last price lies between the two prices of a pair, so their order alone can contradict its
// side. Where each lies relative to the last price is the venue's answer, and so is a trailing
// stop without a stop price.
fn validate_pair_prices(
    p: &BTreeMap<String, Value>,
    pair_side: &str,
    limit: &str,
    stop: &str,
) -> Result<(), Error> {
    if !p.contains_key(limit) || !p.contains_key(stop) {
        return Ok(());
    }
    let (limit, stop) = (decimal(p, limit)?, decimal(p, stop)?);
    match side(p, pair_side)? {
        Side::Buy if limit >= stop => Err(Error::Validation(
            "the limit price of a Margin buy pair must be below its stop price",
        )),
        Side::Sell if limit <= stop => Err(Error::Validation(
            "the limit price of a Margin sell pair must be above its stop price",
        )),
        Side::Buy | Side::Sell => Ok(()),
    }
}

fn side(p: &BTreeMap<String, Value>, name: &str) -> Result<Side, Error> {
    match text(p, name) {
        Some("BUY") => Ok(Side::Buy),
        Some("SELL") => Ok(Side::Sell),
        _ => Err(Error::Validation("Margin order side")),
    }
}

fn pair_leg(p: &BTreeMap<String, Value>, name: &str) -> Result<PairLeg, Error> {
    match text(p, name) {
        Some("LIMIT_MAKER") => Ok(PairLeg::Limit),
        Some("STOP_LOSS" | "STOP_LOSS_LIMIT") => Ok(PairLeg::Stop),
        _ => Err(Error::Validation("Margin order type")),
    }
}

fn decimal(p: &BTreeMap<String, Value>, name: &str) -> Result<Decimal, Error> {
    let value = p
        .get(name)
        .ok_or(Error::Validation("required Margin parameter"))?;
    super::wire::parse_decimal(value).map_err(|_| Error::Validation("Margin financial parameter"))
}
