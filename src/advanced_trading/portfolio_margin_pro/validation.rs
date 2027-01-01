// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    advanced_trading::validation::{Parameters, common, range, text, together},
};
pub(crate) fn validate(op: &str, p: &Parameters) -> Result<(), Error> {
    common(p)?;
    if let Some(value) = p.get("marginCallLevel") {
        let level = super::wire::parse_decimal(value)
            .map_err(|_| Error::Validation("Portfolio Margin Pro margin-call level"))?;
        if level < crate::Decimal::new(11, 1) || level > crate::Decimal::from(2) {
            return Err(Error::Validation(
                "Portfolio Margin Pro margin-call level range",
            ));
        }
    }
    if op == "fundCollectionByAsset" {
        if text(p, "asset") == Some("BNB") {
            return Err(Error::Validation(
                "Portfolio Margin Pro BNB uses its dedicated transfer endpoint",
            ));
        }
        together(p, "amount", "futureType")?;
    }
    if op == "queryPortfolioMarginProBankruptcyLoanRepayHistory" {
        range(p, 360 * 86_400_000, false)?;
    }
    Ok(())
}
pub(crate) use crate::advanced_trading::validation::validate_time;

/// Whether an answer carries a code the product's error-code page documents as a refusal.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    crate::core::error::documented_refusal(status, value, &super::error_codes::DEFINITIVE)
}

pub(crate) fn response_failed(_op: &str, value: &serde_json::Value) -> bool {
    value.get("code").is_some() || value.get("success") == Some(&serde_json::Value::Bool(false))
}
