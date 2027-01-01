// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What the venue documents about the orders of a list and how they fit together.

use super::validation::{required, text, validate_iceberg, validate_order_terms};
use crate::{Error, core::ParameterView};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn validate(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    required(p, &["listClientOrderId"])?;
    if !p.contains_key("workingType") {
        required(p, &["aboveClientOrderId", "belowClientOrderId"])?;
        validate_pair(p, "side", "aboveType", "belowType")?;
        validate_leg(p, "above", "side", "quantity")?;
        return validate_leg(p, "below", "side", "quantity");
    }
    required(p, &["workingClientOrderId"])?;
    if matches!(
        op,
        "orderListOpo" | "orderListOpoco" | "orderListPlaceOpo" | "orderListPlaceOpoco"
    ) {
        check_opo_sides(side(p, "workingSide")?, side(p, "pendingSide")?)?;
    }
    validate_leg(p, "working", "workingSide", "workingQuantity")?;
    let quantity = if p.contains_key("pendingQuantity") {
        "pendingQuantity"
    } else {
        "workingQuantity"
    };
    if !p.contains_key("pendingAboveType") {
        required(p, &["pendingClientOrderId"])?;
        return validate_leg(p, "pending", "pendingSide", quantity);
    }
    required(
        p,
        &[
            "pendingAboveClientOrderId",
            "pendingBelowClientOrderId",
            "pendingBelowType",
        ],
    )?;
    validate_pair(p, "pendingSide", "pendingAboveType", "pendingBelowType")?;
    validate_leg(p, "pendingAbove", "pendingSide", quantity)?;
    validate_leg(p, "pendingBelow", "pendingSide", quantity)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Buy,
    Sell,
}

/// The two kinds of order that form a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PairLeg {
    StopLoss,
    /// A `LIMIT_MAKER`, `TAKE_PROFIT` or `TAKE_PROFIT_LIMIT` order.
    Profit,
}

// A pair is one stop-loss order and one order that takes the profit, and its side decides
// which of them goes above. The venue refuses every other pair with one of -1165, -1166,
// -1168 and -1196 to -1199:
// https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-list-oco
// https://developers.binance.com/en/docs/products/spot/errors
pub(super) fn check_pair(side: Side, above: PairLeg, below: PairLeg) -> Result<(), Error> {
    match (side, above, below) {
        (Side::Buy, PairLeg::StopLoss, PairLeg::Profit)
        | (Side::Sell, PairLeg::Profit, PairLeg::StopLoss) => Ok(()),
        (_, PairLeg::StopLoss, PairLeg::StopLoss) => Err(Error::Validation(
            "a pair needs a LIMIT_MAKER or take-profit leg",
        )),
        (_, PairLeg::Profit, PairLeg::Profit) => {
            Err(Error::Validation("a pair needs a stop-loss leg"))
        }
        (Side::Buy, PairLeg::Profit, PairLeg::StopLoss) => Err(Error::Validation(
            "the stop-loss leg of a buy pair must be above",
        )),
        (Side::Sell, PairLeg::StopLoss, PairLeg::Profit) => Err(Error::Validation(
            "the stop-loss leg of a sell pair must be below",
        )),
    }
}

// The pending orders of an OPO or OPOCO sell what its working order bought. The venue
// refuses other sides with -1222 and -1223:
// https://developers.binance.com/en/docs/products/spot/faqs/opo
// https://developers.binance.com/en/docs/products/spot/errors
pub(super) fn check_opo_sides(working: Side, pending: Side) -> Result<(), Error> {
    match (working, pending) {
        (Side::Buy, Side::Sell) => Ok(()),
        (Side::Sell, _) => Err(Error::Validation(
            "the working side of an OPO or OPOCO must be BUY",
        )),
        (Side::Buy, Side::Buy) => Err(Error::Validation(
            "the pending side of an OPO or OPOCO must be SELL",
        )),
    }
}

fn validate_pair(
    p: &impl ParameterView,
    pair_side: &str,
    above: &str,
    below: &str,
) -> Result<(), Error> {
    check_pair(
        side(p, pair_side)?,
        pair_leg(p, above)?,
        pair_leg(p, below)?,
    )
}

fn side(p: &impl ParameterView, name: &str) -> Result<Side, Error> {
    match text(p, name) {
        Some("BUY") => Ok(Side::Buy),
        Some("SELL") => Ok(Side::Sell),
        _ => Err(Error::Validation("Spot order side")),
    }
}

fn pair_leg(p: &impl ParameterView, leg: &str) -> Result<PairLeg, Error> {
    match text(p, leg) {
        Some("STOP_LOSS" | "STOP_LOSS_LIMIT") => Ok(PairLeg::StopLoss),
        Some("LIMIT_MAKER" | "TAKE_PROFIT" | "TAKE_PROFIT_LIMIT") => Ok(PairLeg::Profit),
        _ => Err(Error::Validation("Spot order type")),
    }
}

fn validate_leg(
    p: &BTreeMap<String, Value>,
    prefix: &str,
    side: &str,
    quantity: &str,
) -> Result<(), Error> {
    let mut leg = BTreeMap::new();
    for key in ["symbol", "quantity", "side"] {
        let source = match key {
            "quantity" => quantity,
            "side" => side,
            _ => key,
        };
        if let Some(v) = p.get(source) {
            leg.insert(key.to_owned(), v);
        }
    }
    for (key, value) in p {
        if let Some(suffix) = key.strip_prefix(prefix)
            && !suffix.is_empty()
        {
            let mut chars = suffix.chars();
            if let Some(first) = chars.next() {
                let name = format!("{}{}", first.to_ascii_lowercase(), chars.as_str());
                let name = if name == "clientOrderId" {
                    "newClientOrderId".into()
                } else {
                    name
                };
                leg.insert(name, value);
            }
        }
    }
    validate_order_terms(&leg)?;
    // Working and pending LIMIT_MAKER legs may leave out the time in force beside a display
    // quantity; one they state has to be GTC. The legs of a plain OCO always need GTC:
    // https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#new-order-list---oto-trade
    let triggered_list = !matches!(prefix, "above" | "below");
    if triggered_list
        && text(&leg, "type") == Some("LIMIT_MAKER")
        && !leg.contains_key("timeInForce")
    {
        return Ok(());
    }
    validate_iceberg(&leg)
}
