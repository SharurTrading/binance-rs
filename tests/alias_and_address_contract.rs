// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Account aliases, token contracts and the other names that came with them. An odd alias or
//! address never costs the event, the balance reply or the list of tokens that states it. An
//! event is read by its name, and a stream is named as its page shows.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{
    Error,
    advanced_trading::{alpha, portfolio_margin, stocks},
    coinm, usdm, wallet,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// The first documented body of one operation or event.
fn documented(corpus: &str, product: &str, operation: &str) -> Value {
    let corpus: Value = serde_json::from_str(corpus).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    let case = cases
        .iter()
        .find(|case| case["product"] == product && case["operation"] == operation);
    case.unwrap()["response"].clone()
}
fn event(product: &str, operation: &str) -> Value {
    let corpus = include_str!("fixtures/stream-shapes.json");
    documented(corpus, product, operation)
}
fn reply(product: &str, operation: &str) -> Value {
    let corpus = include_str!("fixtures/response-shapes.json");
    documented(corpus, product, operation)
}

/// Each statement at `pointer` is read, and written back exactly as sent.
fn assert_kept(
    document: &Value,
    pointer: &str,
    statements: &[Value],
    read: impl Fn(Value) -> Value,
) {
    for statement in statements {
        let mut changed = document.clone();
        *changed.pointer_mut(pointer).unwrap() = statement.clone();
        let read = read(changed);
        assert_eq!(read.pointer(pointer), Some(statement), "{pointer}");
    }
}
fn read_as<T: DeserializeOwned + Serialize>(body: Value) -> Value {
    serde_json::to_value(serde_json::from_value::<T>(body).unwrap()).unwrap()
}

/// Text of any form, and JSON that is no text.
fn statements() -> [Value; 5] {
    [
        json!("SfsR"),
        json!(""),
        json!("line\nbreak"),
        json!(7),
        json!({"id": "x"}),
    ]
}

/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams>
#[test]
fn a_coinm_event_arrives_with_any_account_alias() {
    use coinm::stream_models as models;
    let kept = |operation: &str, read: fn(Value) -> Value| {
        assert_kept(&event("coinm", operation), "/i", &statements(), read);
    };
    kept("accountUpdate", read_as::<models::AccountUpdateEvent>);
    kept("marginCall", read_as::<models::MarginCallEvent>);
    kept("orderTradeUpdate", read_as::<models::OrderTradeUpdateEvent>);
}

/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/ws-streams>
#[test]
fn a_portfolio_margin_event_arrives_with_any_account_alias() {
    use portfolio_margin::event_payloads::{Payload, decode};
    for operation in ["accountUpdate", "orderTradeUpdate"] {
        let sent = event("portfolio_margin", operation);
        assert_kept(&sent, "/i", &statements(), |frame| {
            match decode(None, frame).unwrap() {
                Payload::AccountUpdate(event) => serde_json::to_value(event),
                Payload::OrderTradeUpdate(event) => serde_json::to_value(event),
                other => panic!("{operation} required, got {other:?}"),
            }
            .unwrap()
        });
    }
}

/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/account#futures-account-balance>
/// and <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/account#futures-account-balance-v3>
#[test]
fn a_futures_balance_reply_arrives_with_any_account_alias() {
    let kept = |product: &str, operation: &str, read: fn(Value) -> Value| {
        let sent = reply(product, operation);
        assert_kept(&sent, "/0/accountAlias", &statements(), read);
    };
    let balance = "futuresAccountBalance";
    kept(
        "coinm",
        balance,
        read_as::<coinm::rest_models::FuturesAccountBalanceResponse>,
    );
    kept(
        "coinm",
        balance,
        read_as::<coinm::ws_models::FuturesAccountBalanceResponse>,
    );
    kept(
        "usdm",
        balance,
        read_as::<usdm::ws_models::FuturesAccountBalanceResponse>,
    );
    let balance = "futuresAccountBalanceV2";
    kept(
        "usdm",
        balance,
        read_as::<usdm::rest_models::FuturesAccountBalanceV2Response>,
    );
    kept(
        "usdm",
        balance,
        read_as::<usdm::ws_models::FuturesAccountBalanceV2Response>,
    );
    let balance = "futuresAccountBalanceV3";
    kept(
        "usdm",
        balance,
        read_as::<usdm::rest_models::FuturesAccountBalanceV3Response>,
    );
}

/// <https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/rest-api>
/// and <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#all-coins-information>
#[test]
fn a_token_list_arrives_with_any_contract_address() {
    assert_kept(
        &reply("alpha", "tokenList"),
        "/data/0/contractAddress",
        &statements(),
        read_as::<alpha::rest_models::TokenListResponse>,
    );
    assert_kept(
        &reply("wallet", "allCoinsInformation"),
        "/0/networkList/0/contractAddress",
        &statements(),
        read_as::<wallet::rest_models::AllCoinsInformationResponse>,
    );
}

/// A token's name is not Binance's choice, on the list read as on the list pushed.
#[test]
fn an_alpha_token_list_arrives_with_any_token_name() {
    assert_kept(
        &reply("alpha", "tokenList"),
        "/data/0/symbol",
        &statements(),
        read_as::<alpha::rest_models::TokenListResponse>,
    );
}

/// <https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/market-data#tokenized-assets>
#[test]
fn a_tokenized_asset_has_a_validated_code() {
    type Assets = stocks::rest_models::TokenizedAssetsResponse;
    let listed = reply("stocks", "tokenizedAssets");
    assert_eq!(read_as::<Assets>(listed.clone()), listed);
    let mut unnamed = listed;
    unnamed[0]["assetCode"] = json!("");
    assert!(serde_json::from_value::<Assets>(unnamed).is_err());
}

/// The pages state a contract as `address@chain`, and nothing more about either part:
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/ws-streams>
#[test]
fn a_token_contract_joins_an_address_and_a_chain_id() {
    for stated in [
        "0x8fce7206e3043dd360f115afa956ee31b90b787c@56",
        "G7vQWurMkMMm2dU3iZpXYFTHT9Biio4F4gZCrwFpKNwG@CT_501",
    ] {
        let contract = alpha::TokenContract::new(stated).unwrap();
        assert_eq!(contract.as_str(), stated);
        assert_eq!(contract.to_string(), stated);
    }
    for stated in [
        "",
        "@",
        "0x8fce",
        "@56",
        "0x8fce@",
        "0x8fce@56@",
        "0x@8fce@56",
    ] {
        let refused = alpha::TokenContract::new(stated);
        assert!(matches!(refused, Err(Error::Validation(_))), "{stated}");
    }
}

/// Any text is the alias or the address as stated. Only other JSON is unreadable.
#[test]
fn text_without_a_documented_grammar_is_never_unreadable() {
    let mut sent = event("coinm", "accountUpdate");
    for (statement, text) in
        statements()
            .into_iter()
            .zip([Some("SfsR"), Some(""), Some("line\nbreak"), None, None])
    {
        sent["i"] = statement;
        let update: coinm::stream_models::AccountUpdateEvent =
            serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(update.i.unwrap().named().map(String::as_str), text);
    }
}

/// The page shows the name of the stream for the contract address and chain ID that its
/// parameters show, in lowercase:
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/ws-streams/~#contract-kline-stream>
#[test]
fn a_contract_kline_stream_has_its_documented_name() {
    let stream = alpha::Stream::contract_kline_stream(
        "G7vQWurMkMMm2dU3iZpXYFTHT9Biio4F4gZCrwFpKNwG",
        "CT_501",
        "1s",
    );
    assert_eq!(
        stream.unwrap().name(),
        "came@g7vqwurmkmmm2du3izpxyftht9biio4f4gzcrwfpknwg@ct_501@kline_1s"
    );
}

/// The COIN-M index price event has two documented shapes. Every other event of the product,
/// some of which also state an `i` and a `p`, is refused by its name.
#[test]
fn only_an_index_price_event_reads_as_one() {
    use coinm::stream_models::IndexPriceStreamEvent;
    let corpus: Value = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    let mut read = 0;
    for case in corpus["cases"].as_array().unwrap() {
        if case["product"] != "coinm" {
            continue;
        }
        let event = &case["response"];
        for event in event.as_array().unwrap_or(&vec![event.clone()]) {
            let decoded = serde_json::from_value::<IndexPriceStreamEvent>(event.clone());
            assert_eq!(decoded.is_ok(), event["e"] == "indexPriceUpdate", "{event}");
            read += usize::from(decoded.is_ok());
        }
    }
    assert!(read > 0);
    let renamed = json!({"e": "futureEvent", "E": 1, "i": "BTCUSD", "p": "1"});
    let lost = serde_json::from_value::<IndexPriceStreamEvent>(renamed);
    assert!(lost.unwrap_err().to_string().contains("indexPriceUpdate"));
}
