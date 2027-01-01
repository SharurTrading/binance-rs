// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

pub(crate) use crate::advanced_trading::validation::{validate, validate_time};

/// Whether an answer carries a code the product's error-code page documents as a refusal.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    crate::core::error::documented_refusal(
        status,
        value,
        &crate::core::sapi_error_codes::DEFINITIVE,
    )
}

pub(crate) fn response_failed(_op: &str, value: &serde_json::Value) -> bool {
    crate::advanced_trading::validation::string_response_failed(value, "000000")
}
