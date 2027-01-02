// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Single-symbol exchange-information reads (issue #203).
//!
//! Neither futures endpoint documents a parameter, so each read sends the
//! whole-market request and returns one row of its reply. Rows carry the fields and
//! example values of the documented reply:
//! <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#exchange-information>
//! <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/market-data#exchange-information>

#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{
    Error, LimitSource, Outcome, PoolUsage, Response, Symbol, TransportFailure, WeightPools,
};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

fn listing(symbols: &Value) -> Value {
    json!({
        "exchangeFilters": [],
        "rateLimits": [{"rateLimitType": "REQUEST_WEIGHT", "interval": "MINUTE", "intervalNum": 1, "limit": 1800}],
        "serverTime": 1_565_613_908_500_i64,
        "symbols": symbols,
        "timezone": "UTC",
    })
}

/// The failure category of a read that kept the venue's status, operation and counters.
fn failure(error: &Error) -> TransportFailure {
    assert_eq!(error.outcome(), Some(Outcome::ReadFailed), "{error:?}");
    let Error::Transport {
        operation: "exchangeInformation",
        failure: Some(failure),
        meta: Some(meta),
        ..
    } = error
    else {
        panic!("the reply's evidence was lost: {error:?}");
    };
    assert_eq!(meta.operation, "exchangeInformation");
    assert_eq!(meta.status, 200);
    assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 77);
    *failure
}

macro_rules! single_symbol_read {
    ($market:ident, $path:literal, listed: $listed:literal, other: $other:literal, row: $row:expr, check: $check:expr) => {
        mod $market {
            use super::*;
            use binance_client::$market;

            type Row = $market::rest_models::ExchangeInformationResponseSymbolsItem;

            async fn client(body: &Value) -> ($market::RestClient, HttpFixture) {
                let counter = "X-MBX-USED-WEIGHT-1M: 77\r\n";
                let fixture = HttpFixture::new(200, counter, &body.to_string(), None, false).await;
                let config =
                    $market::Config::with_pools($market::Environment::Demo, &WeightPools::new())
                        .unwrap()
                        .rest_url(&fixture.url)
                        .unwrap()
                        .clock(Arc::new(FixedClock(1_700_000_001_000)));
                ($market::RestClient::new(config).unwrap(), fixture)
            }

            async fn read(
                body: &Value,
                symbol: &str,
            ) -> (Result<Response<Row>, Error>, PoolUsage, String) {
                let (client, mut fixture) = client(body).await;
                let symbol = Symbol::new(symbol).unwrap();
                let result = client
                    .exchange_information_for_symbol(&symbol, deadline())
                    .await;
                let request = fixture.requests.recv().await.unwrap();
                assert_eq!(fixture.connections_accepted(), 1);
                fixture.finish().await;
                (result, client.pool_usage().unwrap(), request)
            }

            async fn refusal(symbols: &Value, symbol: &str) -> TransportFailure {
                failure(&read(&listing(symbols), symbol).await.0.unwrap_err())
            }

            #[tokio::test]
            async fn returns_the_row_the_whole_market_read_returns() {
                let body = listing(&json!([{"symbol": $other, "marginAsset": "OTHER"}, $row]));
                let (result, _, request) = read(&body, $listed).await;
                let response = result.unwrap();

                let (client, fixture) = client(&body).await;
                let whole = client
                    .exchange_information(
                        &$market::rest_requests::ExchangeInformation::new(),
                        deadline(),
                    )
                    .await
                    .unwrap();
                fixture.finish().await;

                assert_eq!(response.data, whole.data.symbols.unwrap()[1]);
                assert_eq!(response.meta, whole.meta);
                let check: fn(&Row) = $check;
                check(&response.data);
                let (line, _) = request.split_once("\r\n").unwrap();
                assert_eq!(
                    line.replace("? ", " "),
                    concat!("GET ", $path, " HTTP/1.1"),
                    "no parameter is documented, so none is sent"
                );
            }

            #[tokio::test]
            async fn adopts_the_limits_the_reply_states() {
                let (result, usage, _) = read(&listing(&json!([$row])), $listed).await;

                result.unwrap();
                assert_eq!(usage.request_weight.limit, 1800);
                assert_eq!(usage.request_weight.source, LimitSource::Stated);
            }

            #[tokio::test]
            async fn an_unlisted_symbol_is_a_failure_that_keeps_the_reply_evidence() {
                for symbols in [json!([{"symbol": $other}]), json!([])] {
                    assert_eq!(
                        refusal(&symbols, $listed).await,
                        TransportFailure::SymbolNotListed,
                        "{symbols}"
                    );
                }
            }

            #[tokio::test]
            async fn a_row_without_its_symbol_does_not_hide_the_listed_row() {
                let expected = read(&listing(&json!([$row])), $listed).await.0.unwrap();
                let mut unnamed = $row;
                unnamed.as_object_mut().unwrap().remove("symbol");
                unnamed["marginAsset"] = json!("OTHER");
                for symbols in [json!([unnamed, $row]), json!([$row, unnamed])] {
                    let (result, _, _) = read(&listing(&symbols), $listed).await;
                    assert_eq!(result.unwrap().data, expected.data, "{symbols}");
                }
            }

            #[tokio::test]
            async fn a_reply_that_cannot_settle_the_question_is_not_read_as_unlisted() {
                let mut unnamed = $row;
                unnamed.as_object_mut().unwrap().remove("symbol");
                let mut conflicting = $row;
                conflicting["marginAsset"] = json!("OTHER");
                for (case, symbols, field, expected) in [
                    ("no listing", Value::Null, "symbols", "an array"),
                    (
                        "a row without its symbol",
                        json!([{"symbol": $other}, unnamed]),
                        "symbols[1].symbol",
                        "a required field",
                    ),
                    (
                        "two rows for the symbol",
                        json!([$row, conflicting]),
                        "symbols",
                        "one row for each symbol",
                    ),
                ] {
                    let error = read(&listing(&symbols), $listed).await.0.unwrap_err();
                    assert_eq!(
                        failure(&error),
                        TransportFailure::ResponseDecodeFailed,
                        "{case}"
                    );
                    let Error::Transport {
                        malformed: Some(malformed),
                        ..
                    } = error
                    else {
                        panic!("{case}: the member at fault must be named")
                    };
                    assert_eq!(
                        (malformed.field.as_str(), malformed.expected.as_str()),
                        (field, expected),
                        "{case}"
                    );
                }
            }
        }
    };
}

single_symbol_read!(
    usdm,
    "/fapi/v1/exchangeInfo",
    listed: "BLZUSDT",
    other: "BLZUSDT_260925",
    row: json!({
        "symbol": "BLZUSDT", "pair": "BLZUSDT", "contractType": "PERPETUAL",
        "deliveryDate": 4_133_404_800_000_i64, "onboardDate": 1_598_252_400_000_i64,
        "status": "TRADING", "maintMarginPercent": "2.5000", "requiredMarginPercent": "5.0000",
        "baseAsset": "BLZ", "quoteAsset": "USDT", "marginAsset": "USDT",
        "pricePrecision": 5, "quantityPrecision": 0, "baseAssetPrecision": 8, "quotePrecision": 8,
        "underlyingType": "COIN", "underlyingSubType": ["STORAGE"], "settlePlan": 0,
        "triggerProtect": "0.15",
        "filters": [
            {"filterType": "PRICE_FILTER", "maxPrice": "300", "minPrice": "0.0001", "tickSize": "0.0001"},
            {"filterType": "LOT_SIZE", "maxQty": "10000000", "minQty": "1", "stepSize": "1"},
        ],
        "orderTypes": ["LIMIT"], "timeInForce": ["GTC"],
        "liquidationFee": "0.010000", "marketTakeBound": "0.30",
    }),
    check: |row| {
        assert_eq!(row.symbol.as_ref().unwrap().as_str(), "BLZUSDT");
        let margin = row.margin_asset.as_ref().and_then(|stated| stated.named());
        assert_eq!(margin.map(binance_client::Asset::as_str), Some("USDT"));
        assert_eq!(row.contract_type, Some(usdm::enums::ContractType::Perpetual));
        let filters = row.filters.as_ref().unwrap();
        assert_eq!(filters[0].tick_size, Some(Decimal::new(1, 4)));
        assert_eq!(filters[1].step_size, Some(Decimal::ONE));
    }
);

single_symbol_read!(
    coinm,
    "/dapi/v1/exchangeInfo",
    listed: "BTCUSD_200925",
    other: "BTCUSD_PERP",
    row: json!({
        "filters": [
            {"filterType": "PRICE_FILTER", "maxPrice": "100000", "minPrice": "0.1", "tickSize": "0.1"},
            {"filterType": "LOT_SIZE", "maxQty": "100000", "minQty": "1", "stepSize": "1"},
        ],
        "orderTypes": ["LIMIT"], "timeInForce": ["GTC"],
        "liquidationFee": "0.010000", "marketTakeBound": "0.30",
        "symbol": "BTCUSD_200925", "pair": "BTCUSD", "contractType": "CURRENT_QUARTER",
        "deliveryDate": 1_601_020_800_000_i64, "onboardDate": 1_590_739_200_000_i64,
        "contractStatus": "TRADING", "contractSize": 100,
        "quoteAsset": "USD", "baseAsset": "BTC", "marginAsset": "BTC",
        "pricePrecision": 1, "quantityPrecision": 0, "baseAssetPrecision": 8, "quotePrecision": 8,
        "equalQtyPrecision": 4, "triggerProtect": "0.0500",
        "maintMarginPercent": "2.5000", "requiredMarginPercent": "5.0000",
        "underlyingType": "COIN", "underlyingSubType": [],
    }),
    check: |row| {
        assert_eq!(row.symbol.as_ref().unwrap().as_str(), "BTCUSD_200925");
        let margin = row.margin_asset.as_ref().and_then(|stated| stated.named());
        assert_eq!(margin.map(binance_client::Asset::as_str), Some("BTC"));
        assert_eq!(row.contract_size, Some(Decimal::ONE_HUNDRED));
        let filters = row.filters.as_ref().unwrap();
        assert_eq!(filters[0].tick_size, Some(Decimal::new(1, 1)));
        assert_eq!(filters[1].step_size, Some(Decimal::ONE));
    }
);
