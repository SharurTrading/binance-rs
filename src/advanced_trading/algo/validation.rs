// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    advanced_trading::validation::{Parameters, common, either, text},
};
use serde_json::Value;
pub(crate) fn validate(op: &str, p: &Parameters) -> Result<(), Error> {
    common(p)?;
    if op.starts_with("cancelAlgoOrder") {
        either(p, "algoId", "clientAlgoId")?;
    }
    if text(p, "positionSide").is_some_and(|s| s != "BOTH") && p.contains_key("reduceOnly") {
        return Err(Error::Validation(
            "Algo reduceOnly is forbidden in Hedge Mode",
        ));
    }
    if p.get("algoId")
        .and_then(Value::as_i64)
        .is_some_and(|id| id <= 0)
    {
        return Err(Error::Validation("Algo order identity"));
    }
    Ok(())
}
pub(crate) use crate::advanced_trading::validation::validate_time;

/// Whether an answer carries a code the product's error-code page documents as a refusal.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    crate::core::error::documented_refusal(
        status,
        value,
        &crate::core::sapi_error_codes::DEFINITIVE,
    )
}

pub(crate) fn response_failed(_op: &str, value: &serde_json::Value) -> bool {
    value.get("success") == Some(&serde_json::Value::Bool(false))
        || value
            .get("code")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|code| code != 0)
}
