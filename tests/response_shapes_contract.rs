// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Every supported JSON method has independently sourced native response fixtures.
#![allow(clippy::unwrap_used, reason = "synthetic protocol assertions")]
#[path = "support/response_shape_dispatch.rs"]
mod dispatch;
#[path = "support/documented_numbers.rs"]
mod documented_numbers;

/// What the dispatch checks of each documented reply and its model.
fn typed<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
    unknown: impl FnOnce(&T) -> bool,
) -> Result<(), String> {
    let decoded: T = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if unknown(&decoded) {
        return Err("documented member decoded as unknown evidence".into());
    }
    Ok(())
}

/// Reply fields that are text on purpose although an example shows a number.
const TEXT: &[documented_numbers::Text] = &[
    (&[], &["code"], "a result code"),
    (
        &[],
        &[
            "downloadId",
            "orderId",
            "quoteId",
            "tradeId",
            "tranId",
            "clientTranId",
            "depositId",
        ],
        "an identity",
    ),
    (&["depositHistory"], &["id"], "an identity"),
    (&["tokenList"], &["chainId"], "an identity"),
    (
        &["tokenList"],
        &["count24h", "holders"],
        "a count of trades or holders",
    ),
    (
        &["autoCancelAllOpenOrders"],
        &["countdownTime"],
        "milliseconds",
    ),
    (&["openInterest"], &["timestamp"], "milliseconds"),
    (&[], &["addressTag"], "the memo of a deposit address"),
    (
        &["symbolPriceTicker"],
        &["ps"],
        "a pair, where an old COIN-M example shows a price",
    ),
    (
        &[],
        &["[][11]", "data[][11]"],
        "the reserved column of a candle",
    ),
    (
        &[
            "indexPriceKlineCandlestickData",
            "markPriceKlineCandlestickData",
            "premiumIndexKlineData",
        ],
        &["[][5]", "[][7]", "[][8]", "[][9]", "[][10]"],
        "a column COIN-M documents as ignored",
    ),
    (
        &[],
        &["native"],
        "a synthetic member that no model declares",
    ),
];

/// What the dispatch checks of each documented reply and its model.
fn typed<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
    unknown: impl FnOnce(&T) -> bool,
) -> Result<(), String> {
    let decoded: T = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if unknown(&decoded) {
        return Err("documented member decoded as unknown evidence".into());
    }
    Ok(())
}

#[test]
fn every_documented_response_shape_decodes_without_unknown_success_members() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/response-shapes.json")).unwrap();
    let mut failures = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        if let Err(error) = dispatch::check(
            case["product"].as_str().unwrap(),
            case["transport"].as_str().unwrap(),
            case["operation"].as_str().unwrap(),
            case["response"].clone(),
        ) {
            failures.push(format!(
                "{} {}/{}/{}: {error}",
                case["id"], case["product"], case["transport"], case["operation"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} native response failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn a_documented_number_that_is_not_a_number_is_refused_in_every_reply() {
    let corpus = serde_json::from_str(include_str!("fixtures/response-shapes.json")).unwrap();
    documented_numbers::assert_refused_when_malformed(&corpus, TEXT, |case, reply| {
        dispatch::check(
            case["product"].as_str().unwrap(),
            case["transport"].as_str().unwrap(),
            case["operation"].as_str().unwrap(),
            reply,
        )
    });
}
