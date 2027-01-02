// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes Wallet pages other than its error-code page document as refusals.

/// Refusals the Wallet error-code page leaves out. `schema/wallet-error-codes.json` names
/// the page of each under `documented_elsewhere`. The codes that page does document are in
/// [`crate::core::sapi_error_codes::DEFINITIVE`].
pub(crate) const DOCUMENTED_ELSEWHERE: [i64; 2] = [-30106, -31002];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::sapi_error_codes::DEFINITIVE;

    const PAGE: &str = include_str!("../../../schema/wallet-error-codes.json");

    #[test]
    fn refusals_documented_elsewhere_equal_the_pinned_ones_and_are_not_on_the_page() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let pinned: Vec<i64> = page["documented_elsewhere"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["code"].as_i64().unwrap())
            .collect();
        assert_eq!(DOCUMENTED_ELSEWHERE.to_vec(), pinned);
        assert!(
            DOCUMENTED_ELSEWHERE
                .iter()
                .all(|code| !DEFINITIVE.contains(code))
        );
    }
}
