// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A history download link opens an account's orders, trades or income to whoever holds
//! it, so every product's reply keeps it out of `Debug`. For example
//! <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/account#get-futures-order-history-download-link-by-id>.

#![allow(clippy::unwrap_used, reason = "synthetic reply assertions")]

use binance_client::{advanced_trading::portfolio_margin, coinm, usdm};
use serde_json::json;

const LINK: &str = "https://example.invalid/history?Signature=SYNTHETICSECRET";

macro_rules! redacted {
    ($($product:ident::$reply:ident),+ $(,)?) => {$(
        let reply: $product::rest_models::$reply = serde_json::from_value(json!({
            "downloadId": "545923594199212032",
            "status": "completed",
            "url": LINK,
            "notified": true,
            "expirationTimestamp": 1_645_009_771_000_i64,
            "isExpired": null
        }))
        .unwrap();
        let name = concat!(stringify!($product), "::", stringify!($reply));
        assert_eq!(reply.url.as_ref().unwrap().as_str(), LINK, "{name}");
        let shown = format!("{reply:?}");
        assert!(!shown.contains("SYNTHETICSECRET"), "{name}: {shown}");
        assert!(shown.contains("[REDACTED]"), "{name}: {shown}");
    )+};
}

#[test]
fn no_download_link_reply_shows_its_link_in_debug() {
    redacted!(
        usdm::GetFuturesOrderHistoryDownloadLinkByIdResponse,
        usdm::GetFuturesTradeDownloadLinkByIdResponse,
        usdm::GetFuturesTransactionHistoryDownloadLinkByIdResponse,
        coinm::GetFuturesOrderHistoryDownloadLinkByIdResponse,
        coinm::GetFuturesTradeDownloadLinkByIdResponse,
        coinm::GetFuturesTransactionHistoryDownloadLinkByIdResponse,
        portfolio_margin::GetUmFuturesOrderDownloadLinkByIdResponse,
        portfolio_margin::GetUmFuturesTradeDownloadLinkByIdResponse,
        portfolio_margin::GetUmFuturesTransactionDownloadLinkByIdResponse,
        portfolio_margin::GetCmFuturesOrderDownloadLinkByIdResponse,
        portfolio_margin::GetCmFuturesTradeDownloadLinkByIdResponse,
        portfolio_margin::GetCmFuturesTransactionDownloadLinkByIdResponse,
    );
}
