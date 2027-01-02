// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Every supported JSON method has independently sourced native response fixtures.
#![allow(clippy::unwrap_used, reason = "synthetic protocol assertions")]
#[path = "support/response_shape_dispatch.rs"]
mod dispatch;
#[path = "support/documented_fields.rs"]
mod documented_fields;
#[path = "support/documented_numbers.rs"]
mod documented_numbers;
#[path = "support/objects.rs"]
mod objects;
#[path = "support/unread.rs"]
mod unread;

use serde_json::Value;
use unread::{Checked, typed};

/// Reply fields that no type reads on purpose.
const UNTYPED: &[documented_fields::Untyped] = &[
    (
        &["getPortfolioMarginProAccountInfo"],
        &[".totalAvailableBalance"],
        "the page says to ignore it, and its example is not a number",
    ),
    (
        &["session.logon", "session.status", "session.logout"],
        &[".futureSessionField"],
        "a synthetic field that no page documents",
    ),
];

/// Objects whose names are data, such as an asset, so that no field can be added to them.
const MAPS: &[(&str, &str)] = &[
    ("assetDetail", ""),
    ("futuresTradingQuantitativeRulesIndicators", ".indicators"),
    (
        "portfolioMarginUmTradingQuantitativeRulesIndicators",
        ".indicators",
    ),
    ("queryMarginAvailableInventory", ".assets"),
];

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
        "a column of a price-only candle, which is no volume",
    ),
    (
        &[],
        &["native"],
        "a synthetic member that no model declares",
    ),
];

fn corpus() -> Value {
    serde_json::from_str(include_str!("fixtures/response-shapes.json")).unwrap()
}

/// What the model of `case` makes of `reply`.
fn check(case: &Value, reply: Value) -> Checked {
    dispatch::check(
        case["product"].as_str().unwrap(),
        case["transport"].as_str().unwrap(),
        case["operation"].as_str().unwrap(),
        reply,
    )
}

#[test]
fn every_field_of_every_documented_reply_is_typed() {
    documented_fields::assert_every_field_is_read(&corpus(), UNTYPED, check);
}

#[test]
fn a_field_that_no_model_names_is_reported_at_every_depth_of_every_reply() {
    documented_fields::assert_an_added_field_is_never_missed(&corpus(), MAPS, check);
}

#[test]
fn a_documented_number_that_is_not_a_number_is_refused_in_every_reply() {
    documented_numbers::assert_refused_when_malformed(&corpus(), TEXT, check);
}
