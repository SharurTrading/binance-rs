// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Every user stream asks for its documented path with the listen key as one segment.
#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::advanced_trading::{config, portfolio_margin, portfolio_margin_pro, stocks};
use binance_client::{Error, SensitiveString, WeightPools, coinm, margin, options, usdm};
use support::HttpFixture;

/// `^` is not allowed in a path, so the URL standard encodes it; the rest is sent as it is.
const KEY: &str = "synthetic-Key_0~=+^";
const SENT: &str = "synthetic-Key_0~=+%5E";

/// Connect once with a usable key, then with keys that name no path segment.
async fn check<T>(
    product: &str,
    (before, after): (&str, &str),
    open: impl AsyncFn(&str, SensitiveString) -> Result<T, Error>,
) {
    let mut venue = HttpFixture::new(410, "", "", None, false).await;
    let url = venue.url.replacen("http", "ws", 1);
    assert!(open(&url, SensitiveString::new(KEY)).await.is_err());
    let request = venue.requests.recv().await.unwrap();
    assert_eq!(
        request.lines().next(),
        Some(format!("GET {before}{SENT}{after} HTTP/1.1").as_str()),
        "{product}"
    );
    // A browser-style path drops `.` and steps up for `..`, which would open another route.
    for key in ["", ".", ".."] {
        let refused = open(&url, SensitiveString::new(key)).await.err();
        assert!(
            matches!(refused, Some(Error::Validation(_))),
            "{product} {key:?}: {refused:?}"
        );
    }
    assert!(venue.requests.try_recv().is_err(), "{product}");
    venue.finish().await;
}

#[tokio::test]
async fn futures_and_options_keys_end_their_private_route() {
    let pools = WeightPools::new();
    check(
        "USD-M",
        ("/private/ws/", ""),
        async |url: &str, key: SensitiveString| {
            let config = usdm::Config::with_pools(usdm::Environment::Production, &pools)?;
            usdm::Streams::user_data(config.streams_url(url)?, &key).await
        },
    )
    .await;
    check(
        "COIN-M",
        ("/ws/", ""),
        async |url: &str, key: SensitiveString| {
            let config = coinm::Config::with_pools(coinm::Environment::Production, &pools)?;
            coinm::Streams::user_data(config.streams_url(url)?, &key).await
        },
    )
    .await;
    check(
        "Options",
        ("/private/ws/", ""),
        async |url: &str, key: SensitiveString| {
            let config = options::Config::with_pools(options::Environment::Production, &pools)?;
            options::Streams::user_data(config.streams_url(url)?, &key).await
        },
    )
    .await;
}

#[tokio::test]
async fn margin_v1_and_v2_keys_end_their_own_routes() {
    let config = margin::WsConfig::with_pools(&WeightPools::new()).unwrap();
    check(
        "Margin v1",
        ("/ws/", ""),
        async |url: &str, key: SensitiveString| {
            margin::RiskStream::connect(config.clone().risk_url(url)?, &key).await
        },
    )
    .await;
    check(
        "Margin v2",
        ("/private/ws/", ""),
        async |url: &str, key: SensitiveString| {
            let key = margin::UserDataListenKey::new(key)?;
            margin::UserDataStream::connect(config.clone().user_data_url(url)?, &key).await
        },
    )
    .await;
}

#[tokio::test]
async fn advanced_trading_keys_follow_the_configured_base_path() {
    macro_rules! advanced {
        ($product:ident, $base:literal, $suffix:literal) => {
            check(
                stringify!($product),
                (concat!($base, "/ws/"), $suffix),
                async |url: &str, key: SensitiveString| {
                    let config = config::Config::with_pools(&WeightPools::new())?
                        .streams_url(&format!("{url}{}", $base))?;
                    $product::Streams::user_data(config, key).await
                },
            )
            .await;
        };
    }
    advanced!(portfolio_margin, "/pm", "");
    advanced!(portfolio_margin_pro, "/pm-classic", "");
    advanced!(stocks, "/equity", "@orderReport");
}

/// Binance documents an empty reply to a close. Were one to name the key, as the start and
/// keepalive replies do, its `Debug` output must not show it.
#[test]
fn a_close_reply_that_names_the_key_is_redacted() {
    fn check<T: serde::de::DeserializeOwned + serde::Serialize + std::fmt::Debug>(product: &str) {
        let frame = serde_json::json!({"listenKey":"synthetic-listen-key"});
        let reply: T = serde_json::from_value(frame.clone()).unwrap();
        let shown = format!("{reply:?}");
        assert!(
            !shown.contains("synthetic-listen-key"),
            "{product}: {shown}"
        );
        assert_eq!(serde_json::to_value(&reply).unwrap(), frame, "{product}");
        let empty: T = serde_json::from_str("{}").unwrap();
        assert_eq!(serde_json::to_string(&empty).unwrap(), "{}", "{product}");
    }
    check::<usdm::rest_models::CloseUserDataStreamResponse>("usdm rest");
    check::<usdm::ws_models::CloseUserDataStreamResponse>("usdm ws");
    check::<coinm::rest_models::CloseUserDataStreamResponse>("coinm rest");
    check::<coinm::ws_models::CloseUserDataStreamResponse>("coinm ws");
}
