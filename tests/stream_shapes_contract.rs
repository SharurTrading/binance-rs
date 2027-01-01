// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Whole documented raw and combined event bodies for every supported family.
#![allow(clippy::unwrap_used, reason = "synthetic stream corpus")]
#[path = "support/stream_shape_dispatch.rs"]
mod dispatch;
#[path = "support/documented_numbers.rs"]
mod documented_numbers;

/// Event fields that are text on purpose although an example shows a number.
const TEXT: &[documented_numbers::Text] = &[
    (&["allTokens24hTickerStream"], &["hc"], "a count of holders"),
    (
        &["allTokens24hTickerStream"],
        &["s"],
        "the short name of a token",
    ),
    (
        &[
            "klineStream",
            "klineCandlestickStreams",
            "continuousContractKlineCandlestickStreams",
        ],
        &["B"],
        "a candle member the page says to ignore",
    ),
    (
        &["indexKlineCandlestickStreams"],
        &["s"],
        "a symbol, which is 0 for an index",
    ),
    (
        &["algoUpdate", "algoOrderUpdate"],
        &["act"],
        "an order type",
    ),
    (
        &["algoUpdate"],
        &["spv", "splv"],
        "a CHASE value without a documented unit (#179)",
    ),
    (&["orderTradeUpdate"], &["er"], "an expiry reason"),
    (&["orderTradeUpdate"], &["M"], "an identity"),
    (&["listenKeyExpired"], &["E"], "milliseconds"),
    (
        &["executionReport"],
        &["native"],
        "a synthetic member that no model declares",
    ),
];

#[test]
fn all_documented_market_and_private_event_shapes_decode() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    let mut failures = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        let value = case["unwrap"].as_str().map_or_else(
            || case["response"].clone(),
            |field| case["response"][field].clone(),
        );
        if let Err(error) = dispatch::check(case["model"].as_str().unwrap(), value) {
            failures.push(format!(
                "{} {}/{}: {error}",
                case["id"], case["product"], case["operation"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "native stream failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn a_documented_number_that_is_not_a_number_is_refused_in_every_event() {
    let corpus = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    documented_numbers::assert_refused_when_malformed(&corpus, TEXT, |case, event| {
        dispatch::check(case["model"].as_str().unwrap(), event)
    });
}
