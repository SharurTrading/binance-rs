// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! One reply lists every isolated margin account, and each is read by itself.
//!
//! <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-isolated-margin-account-info>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::margin::{
    self, Config, IsolatedAccountRead, RestClient, UnreadableIsolatedAccount,
    rest_models::QueryIsolatedMarginAccountInfoResponse,
    rest_requests::QueryIsolatedMarginAccountInfo,
};
use binance_client::{Credentials, Error, Symbol, TransportFailure, WeightPools};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

fn asset(name: &str, borrowed: &str) -> Value {
    json!({
        "asset": name, "borrowEnabled": true, "borrowed": borrowed, "free": "60.12345678",
        "interest": "0.00012345", "locked": "0", "netAsset": "1", "netAssetOfBtc": "0",
        "repayEnabled": true, "totalAsset": "60.12345678"
    })
}
fn pair(symbol: &str, base: &str, borrowed: &str) -> Value {
    json!({
        "baseAsset": asset(base, "0"), "quoteAsset": asset("USDT", borrowed),
        "symbol": symbol, "isolatedCreated": true, "enabled": true, "marginLevel": "2.5",
        "marginLevelStatus": "NORMAL", "marginRatio": "10", "indexPrice": "60000",
        "liquidatePrice": "41234.56", "liquidateRate": "1.1", "tradeEnabled": true
    })
}
fn without(mut pair: Value, side: &str, field: &str) -> Value {
    pair[side].as_object_mut().unwrap().remove(field).unwrap();
    pair
}
async fn read(body: &Value) -> Result<QueryIsolatedMarginAccountInfoResponse, Error> {
    let venue = HttpFixture::new(200, "", &body.to_string(), None, false).await;
    let config = Config::with_pools(&WeightPools::new())
        .unwrap()
        .rest_url(&venue.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_798_000_200_000)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap());
    let request = QueryIsolatedMarginAccountInfo::new().build().unwrap();
    let reply = RestClient::new(config)
        .unwrap()
        .query_isolated_margin_account_info(&request, deadline())
        .await
        .map(|reply| reply.data);
    venue.finish().await;
    reply
}
fn unread(read: &IsolatedAccountRead) -> &UnreadableIsolatedAccount {
    read.as_result().unwrap_err()
}
fn borrowed(read: &IsolatedAccountRead) -> (&str, String) {
    let account = read.as_result().unwrap();
    (
        account.symbol.as_str(),
        account.quote_asset.borrowed.to_string(),
    )
}

#[tokio::test]
async fn one_unreadable_account_leaves_the_others_as_stated() {
    let bad = without(pair("ETHUSDT", "ETH", "7"), "quoteAsset", "borrowed");
    let reply = read(&json!({"assets": [
        pair("BTCUSDT", "BTC", "40"), bad, pair("SOLUSDT", "SOL", "0.5")
    ]}))
    .await
    .unwrap();

    assert_eq!(reply.assets.len(), 3);
    assert_eq!(borrowed(&reply.assets[0]), ("BTCUSDT", "40".to_owned()));
    assert_eq!(borrowed(&reply.assets[2]), ("SOLUSDT", "0.5".to_owned()));
    let failure = unread(&reply.assets[1]);
    assert_eq!(failure.symbol, Some(Symbol::new("ETHUSDT").unwrap()));
    assert_eq!(failure.field, "quoteAsset.borrowed");
    assert_eq!(
        failure.to_string(),
        "isolated margin account ETHUSDT unreadable at quoteAsset.borrowed: expected a required field"
    );
}

#[tokio::test]
async fn a_malformed_amount_names_its_field_and_never_shows_its_value() {
    let mut bad = pair("ETHUSDT", "ETH", "7");
    bad["baseAsset"]["interest"] = json!("secret-looking-text");
    let reply = read(&json!({"assets": [bad.clone()]})).await.unwrap();

    let failure = unread(&reply.assets[0]);
    assert_eq!(failure.field, "baseAsset.interest");
    assert_eq!(failure.expected, "an exact decimal");
    assert!(!format!("{failure} {failure:?}").contains("secret-looking-text"));
    // The exact row stays available to a caller that asks for it.
    assert_eq!(failure.row.as_value(), &bad);
}

#[tokio::test]
async fn venue_text_that_reads_like_a_diagnostic_never_becomes_a_field_name() {
    let mut bad = pair("ETHUSDT", "ETH", "7");
    bad["quoteAsset"]["borrowEnabled"] = json!("missing field `balance 5000`");
    let reply = read(&json!({"assets": [bad]})).await.unwrap();

    assert_eq!(
        unread(&reply.assets[0]).to_string(),
        "isolated margin account ETHUSDT unreadable at quoteAsset.borrowEnabled: expected a boolean"
    );
}

#[tokio::test]
async fn an_account_that_states_no_symbol_is_reported_without_one() {
    let mut unnamed = pair("ETHUSDT", "ETH", "7");
    unnamed.as_object_mut().unwrap().remove("symbol").unwrap();
    let reply = read(&json!({"assets": [unnamed, null, pair("BTCUSDT", "BTC", "40")]}))
        .await
        .unwrap();

    let failure = unread(&reply.assets[0]);
    assert_eq!((&failure.symbol, failure.field.as_str()), (&None, "symbol"));
    assert_eq!(
        failure.to_string(),
        "isolated margin account without a symbol unreadable at symbol: expected a required field"
    );
    let failure = unread(&reply.assets[1]);
    assert_eq!(
        (&failure.symbol, failure.field.as_str()),
        (&None, "(account)")
    );
    assert_eq!(borrowed(&reply.assets[2]), ("BTCUSDT", "40".to_owned()));
}

#[tokio::test]
async fn an_empty_list_is_no_accounts() {
    let reply = read(&json!({"assets": []})).await.unwrap();

    assert_eq!(reply.assets, []);
}

#[tokio::test]
async fn a_reply_of_the_wrong_shape_fails_as_a_whole() {
    for body in [
        json!({"assets": {"BTCUSDT": pair("BTCUSDT", "BTC", "40")}}),
        json!({"totalAssetOfBtc": "0"}),
        json!([pair("BTCUSDT", "BTC", "40")]),
    ] {
        assert!(
            matches!(
                read(&body).await,
                Err(Error::Transport {
                    failure: Some(TransportFailure::ResponseDecodeFailed),
                    ..
                })
            ),
            "{body}"
        );
    }
}

#[test]
fn both_outcomes_serialize_to_the_row_the_venue_sent() {
    let good = pair("BTCUSDT", "BTC", "40");
    let bad = without(pair("ETHUSDT", "ETH", "7"), "baseAsset", "free");
    for row in [good, bad] {
        let read: margin::IsolatedAccountRead = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), row);
    }
}
