// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{Error, core::ParameterView};
use serde_json::Value;

use crate::core_trading::futures::validation::{required, str_field, truth};

pub(crate) fn validate(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    crate::core::validate_parameters(p, &[], &[], &[])?;
    if p.get("recvWindow").is_some_and(|v| {
        crate::core::request::text(v)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .is_none()
    }) {
        return Err(Error::Validation(
            "Futures recvWindow must be integer milliseconds",
        ));
    }
    validate_order_enums(op, p)?;
    validate_batch(op, p)?;
    if op == "newOrder" {
        validate_standard_order(p)?;
    }
    if op == "newAlgoOrder" {
        required(p, &["algoType", "symbol", "side", "type", "clientAlgoId"])?;
        if str_field(p, "algoType") != Some("CONDITIONAL") {
            return Err(Error::Validation("algoType"));
        }
        match str_field(p, "type") {
            Some("STOP" | "TAKE_PROFIT") => {
                required(p, &["quantity", "triggerPrice"])?;
                if !p.contains_key("price") && !p.contains_key("priceMatch") {
                    return Err(Error::Validation("conditional limit price"));
                }
            }
            Some("STOP_MARKET" | "TAKE_PROFIT_MARKET") => {
                required(p, &["triggerPrice"])?;
                if !truth(p, "closePosition") {
                    required(p, &["quantity"])?;
                }
            }
            Some("TRAILING_STOP_MARKET") => required(p, &["quantity", "callbackRate"])?,
            _ => return Err(Error::Validation("algo order type")),
        }
    }
    if op == "modifyOrder" {
        // Native pinned REST/WS catalogs and the migrated COIN-M contract
        // require an explicit price. priceMatch does not establish an exception;
        // see docs/futures-modify-order-evidence.md.
        required(p, &["symbol", "side", "quantity", "price"])?;
    }
    if matches!(
        op,
        "cancelOrder" | "queryOrder" | "queryCurrentOpenOrder" | "modifyOrder"
    ) && !p.contains_key("orderId")
        && !p.contains_key("origClientOrderId")
    {
        return Err(Error::Validation("order identity required"));
    }
    if matches!(op, "cancelAlgoOrder" | "queryAlgoOrder")
        && !p.contains_key("algoId")
        && !p.contains_key("clientAlgoId")
    {
        return Err(Error::Validation("algo identity required"));
    }
    if p.contains_key("price") && p.contains_key("priceMatch") {
        return Err(Error::Validation("price conflicts with priceMatch"));
    }
    if str_field(p, "positionSide").is_some_and(|s| s != "BOTH") && p.contains_key("reduceOnly") {
        return Err(Error::Validation("reduceOnly is forbidden in hedge mode"));
    }
    if truth(p, "closePosition") && (p.contains_key("quantity") || p.contains_key("reduceOnly")) {
        return Err(Error::Validation(
            "closePosition conflicts with quantity/reduceOnly",
        ));
    }
    if str_field(p, "timeInForce") == Some("GTD") {
        required(p, &["goodTillDate"])?;
    }
    if op == "cancelMultipleOrders"
        && !p.contains_key("orderIdList")
        && !p.contains_key("origClientOrderIdList")
    {
        return Err(Error::Validation("batch cancellation identities"));
    }
    Ok(())
}

fn validate_batch(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    if matches!(op, "placeMultipleOrders" | "modifyMultipleOrders") {
        let batch = p
            .get("batchOrders")
            .and_then(Value::as_array)
            .ok_or(Error::Validation("batchOrders"))?;
        if batch.is_empty() || batch.len() > 5 {
            return Err(Error::Validation("documented five-order batch maximum"));
        }
        let mut ids = std::collections::BTreeSet::new();
        for member in batch {
            let member = member
                .as_object()
                .ok_or(Error::Validation("batch member"))?;
            validate(
                if op == "placeMultipleOrders" {
                    "newOrder"
                } else {
                    "modifyOrder"
                },
                member,
            )?;
            if let Some(id) = str_field(member, "newClientOrderId")
                && !ids.insert(id)
            {
                return Err(Error::Validation("duplicate batch client ID"));
            }
        }
    }
    Ok(())
}

fn validate_order_enums(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    crate::core::validate_parameters(
        p,
        &[],
        &[
            ("side", &["BUY", "SELL"]),
            ("positionSide", &["BOTH", "LONG", "SHORT"]),
            ("timeInForce", &["GTC", "IOC", "FOK", "GTX", "GTD", "RPI"]),
            ("reduceOnly", &["true", "false"]),
            ("closePosition", &["true", "false"]),
            (
                "priceMatch",
                &[
                    "NONE",
                    "OPPONENT",
                    "OPPONENT_5",
                    "OPPONENT_10",
                    "OPPONENT_20",
                    "QUEUE",
                    "QUEUE_5",
                    "QUEUE_10",
                    "QUEUE_20",
                ],
            ),
            ("newOrderRespType", &["ACK", "RESULT"]),
        ],
        &[],
    )?;
    // An algo order trails by 0.1 to 20 percent and a regular order by 0.1 to 10:
    // https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order
    if let Some(value) = p.get("callbackRate") {
        let value =
            super::wire::parse_decimal(value).map_err(|_| Error::Validation("callbackRate"))?;
        let maximum = if op == "newAlgoOrder" { 20 } else { 10 };
        if value < crate::Decimal::new(1, 1) || value > crate::Decimal::from(maximum) {
            return Err(Error::Validation(
                "callbackRate outside its documented range",
            ));
        }
    }
    Ok(())
}

fn validate_standard_order(p: &impl ParameterView) -> Result<(), Error> {
    required(p, &["symbol", "side", "type", "newClientOrderId"])?;
    match str_field(p, "type") {
        Some("LIMIT") => {
            required(p, &["timeInForce", "quantity"])?;
            if !p.contains_key("price") && !p.contains_key("priceMatch") {
                return Err(Error::Validation("LIMIT needs price or priceMatch"));
            }
        }
        Some("MARKET") => required(p, &["quantity"])?,
        _ => {
            return Err(Error::Validation(
                "conditional execution uses the algo endpoint",
            ));
        }
    }
    Ok(())
}

// GTD rules are checked against the injected venue clock immediately before sending.
// Source: the New Order (TRADE) goodTillDate contract in the pinned catalog.
pub(crate) fn validate_time(p: &impl ParameterView, now: u64) -> Result<(), Error> {
    if let Some(batch) = p.get("batchOrders").and_then(Value::as_array) {
        for member in batch {
            let member = member
                .as_object()
                .ok_or(Error::Validation("batch member"))?;
            validate_time(member, now)?;
        }
    }
    if str_field(p, "timeInForce") == Some("GTD") {
        let expiry = p
            .get("goodTillDate")
            .and_then(Value::as_u64)
            .ok_or(Error::Validation("GTD expiry"))?;
        let earliest = now
            .checked_div(1000)
            .and_then(|n| n.checked_add(600))
            .ok_or(Error::Validation("GTD timestamp overflow"))?;
        if expiry / 1000 <= earliest || expiry >= 253_402_300_799_000 {
            return Err(Error::Validation(
                "GTD expiry must exceed venue time by 600 seconds and precede year 10000",
            ));
        }
    }
    Ok(())
}

/// Whether a venue answer is a refusal of the request. The rule is the one both Futures
/// products share, over the codes this product's error-code page documents and those the
/// venue was observed to refuse with.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    use super::error_codes::{DEFINITIVE, OBSERVED};
    use crate::core_trading::futures::error_codes::definitive;
    definitive(status, value, &DEFINITIVE) || definitive(status, value, &OBSERVED)
}
