// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Single-symbol exchange-information reads (issue #203) return one typed row
//! from the documented whole-market endpoint, send no invented parameter, and
//! refuse a listing that has no row for the symbol. Recorded shapes mirror the
//! venue replies pinned in `schema/usdm-rest.json` / `schema/coinm-rest.json`:
//! <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#exchange-information>
//! <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/market-data#exchange-information>

#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{Error, Symbol, WeightPools, coinm, usdm};
use std::{sync::Arc, time::Duration};
use support::{FixedClock, HttpFixture};

const USDM_BODY: &str = r#"{"exchangeFilters":[],"rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":2400}],"serverTime":1700000000000,"symbols":[{"symbol":"ETHUSDT","contractType":"PERPETUAL","status":"TRADING","marginAsset":"USDT"},{"symbol":"BTCUSDT","contractType":"PERPETUAL","status":"TRADING","marginAsset":"USDT","baseAsset":"BTC","quoteAsset":"USDT"}],"timezone":"UTC"}"#;
const COINM_BODY: &str = r#"{"exchangeFilters":[],"rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":2400}],"serverTime":1700000000000,"symbols":[{"symbol":"ETHUSD_PERP","pair":"ETHUSD","contractType":"PERPETUAL","contractStatus":"TRADING","marginAsset":"ETH"},{"symbol":"BTCUSD_PERP","pair":"BTCUSD","contractType":"PERPETUAL","contractStatus":"TRADING","marginAsset":"BTC","baseAsset":"BTC","quoteAsset":"USD"}],"timezone":"UTC"}"#;

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(10)
}

#[tokio::test]
async fn usdm_single_symbol_read_returns_only_the_requested_row() {
    let mut fixture = HttpFixture::new(200, "", USDM_BODY, None, false).await;
    let client = usdm::RestClient::new(
        usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&fixture.url)
            .unwrap()
            .clock(Arc::new(FixedClock(1_700_000_001_000))),
    )
    .unwrap();
    let response = client
        .exchange_information_for_symbol(&Symbol::new("BTCUSDT").unwrap(), deadline())
        .await
        .unwrap();
    assert_eq!(response.meta.operation, "exchangeInformation");
    assert_eq!(
        response.data.symbol.as_ref().map(Symbol::as_str),
        Some("BTCUSDT")
    );
    assert_eq!(
        response.data.contract_type,
        Some(usdm::enums::ContractType::Perpetual)
    );
    assert_eq!(response.data.margin_asset.as_deref(), Some("USDT"));
    // No invented symbol parameter reaches the wire.
    let request = fixture.requests.recv().await.unwrap();
    assert!(
        request.starts_with("GET /fapi/v1/exchangeInfo"),
        "{request}"
    );
    assert!(!request.contains("symbol="), "{request}");
    // A symbol the listing does not carry is a gap, never a fabricated row.
    let missing = client
        .exchange_information_for_symbol(&Symbol::new("DOGEUSDT").unwrap(), deadline())
        .await
        .unwrap_err();
    assert!(matches!(missing, Error::Gap(_)), "{missing:?}");
    fixture.requests.recv().await.unwrap();
    fixture.finish().await;
}

#[tokio::test]
async fn coinm_single_symbol_read_returns_only_the_requested_row() {
    let mut fixture = HttpFixture::new(200, "", COINM_BODY, None, false).await;
    let client = coinm::RestClient::new(
        coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&fixture.url)
            .unwrap()
            .clock(Arc::new(FixedClock(1_700_000_001_000))),
    )
    .unwrap();
    let response = client
        .exchange_information_for_symbol(&Symbol::new("BTCUSD_PERP").unwrap(), deadline())
        .await
        .unwrap();
    assert_eq!(response.meta.operation, "exchangeInformation");
    assert_eq!(
        response.data.symbol.as_ref().map(Symbol::as_str),
        Some("BTCUSD_PERP")
    );
    assert_eq!(
        response.data.contract_type,
        Some(coinm::enums::ContractType::Perpetual)
    );
    assert_eq!(
        response
            .data
            .margin_asset
            .as_ref()
            .map(binance_client::Asset::as_str),
        Some("BTC")
    );
    let request = fixture.requests.recv().await.unwrap();
    assert!(
        request.starts_with("GET /dapi/v1/exchangeInfo"),
        "{request}"
    );
    assert!(!request.contains("symbol="), "{request}");
    let missing = client
        .exchange_information_for_symbol(&Symbol::new("SOLUSD_PERP").unwrap(), deadline())
        .await
        .unwrap_err();
    assert!(matches!(missing, Error::Gap(_)), "{missing:?}");
    fixture.requests.recv().await.unwrap();
    fixture.finish().await;
}
