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
        validate_opo_sides(p)?;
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

// A pair is one stop-loss order and one order that takes the profit, and its side decides
// which of them goes above. The venue refuses every other pair with one of -1165, -1166,
// -1168 and -1196 to -1199:
// https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-list-oco
// https://developers.binance.com/en/docs/products/spot/errors
fn validate_pair(
    p: &impl ParameterView,
    side: &str,
    above: &str,
    below: &str,
) -> Result<(), Error> {
    match (text(p, side), stop_loss(p, above)?, stop_loss(p, below)?) {
        (Some("BUY"), true, false) | (Some("SELL"), false, true) => Ok(()),
        (_, true, true) => Err(Error::Validation(
            "a pair needs a LIMIT_MAKER or take-profit leg",
        )),
        (_, false, false) => Err(Error::Validation("a pair needs a stop-loss leg")),
        (Some("BUY"), false, true) => Err(Error::Validation(
            "the stop-loss leg of a buy pair must be above",
        )),
        (Some("SELL"), true, false) => Err(Error::Validation(
            "the stop-loss leg of a sell pair must be below",
        )),
        _ => Err(Error::Validation("Spot order side")),
    }
}

fn stop_loss(p: &impl ParameterView, leg: &str) -> Result<bool, Error> {
    match text(p, leg) {
        Some("STOP_LOSS" | "STOP_LOSS_LIMIT") => Ok(true),
        Some("LIMIT_MAKER" | "TAKE_PROFIT" | "TAKE_PROFIT_LIMIT") => Ok(false),
        _ => Err(Error::Validation("Spot order type")),
    }
}

// The pending orders of an OPO or OPOCO sell what its working order bought. The venue
// refuses other sides with -1222 and -1223:
// https://developers.binance.com/en/docs/products/spot/faqs/opo
// https://developers.binance.com/en/docs/products/spot/errors
fn validate_opo_sides(p: &impl ParameterView) -> Result<(), Error> {
    if text(p, "workingSide") != Some("BUY") {
        return Err(Error::Validation(
            "the working side of an OPO or OPOCO must be BUY",
        ));
    }
    if text(p, "pendingSide") != Some("SELL") {
        return Err(Error::Validation(
            "the pending side of an OPO or OPOCO must be SELL",
        ));
    }
    Ok(())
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
