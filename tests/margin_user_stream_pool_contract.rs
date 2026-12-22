// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The Margin v2 stream answers to the pool of the host that serves it.
//!
//! `fstream.binance.com` is the USDⓈ-M stream host, so its refusals hold the Futures
//! pool. The 300 connections per five minutes come from Margin's General Info:
//! <https://developers.binance.com/en/docs/products/margin-trading/general-info>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    BudgetLimits, Budgets, Credentials, Error, ExitReserve, PoolEnvironment, PoolKey,
    SensitiveString, Symbol, VenuePool, WeightPools, margin, spot, usdm,
};
use futures_util::StreamExt;
use margin::UserDataListenKey;
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::ServerBuilder;

// A five-minute boundary, so no window ends during a test.
const NOW: u64 = 1_798_000_200_000;

fn credentials() -> Credentials {
    Credentials::hmac("synthetic-key", "synthetic-secret").unwrap()
}
fn clock() -> Arc<FixedClock> {
    Arc::new(FixedClock(NOW))
}
fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}
fn key() -> UserDataListenKey {
    UserDataListenKey::new(SensitiveString::new("synthetic-listen-key")).unwrap()
}
fn stream_config(pools: &WeightPools, http_url: &str) -> margin::WsConfig {
    margin::WsConfig::with_pools(pools)
        .unwrap()
        .user_data_url(&http_url.replace("http", "ws"))
        .unwrap()
        .clock(clock())
}
async fn dial(config: &margin::WsConfig) -> Error {
    margin::UserDataStream::connect(config.clone(), &key())
        .await
        .err()
        .unwrap()
}
fn futures_config(pools: &WeightPools, url: &str) -> usdm::Config {
    usdm::Config::with_pools(usdm::Environment::Production, pools)
        .unwrap()
        .rest_url(url)
        .unwrap()
        .clock(clock())
        .credentials(credentials())
}
async fn futures_cancel(client: &usdm::RestClient) -> Result<(), Error> {
    let cancel = usdm::rest_requests::CancelOrder::new()
        .symbol(symbol())
        .order_id(7);
    client.cancel_order(&cancel, deadline()).await.map(drop)
}
fn spot_client(pools: &WeightPools, url: &str) -> spot::RestClient {
    spot::RestClient::new(
        spot::Config::with_pools(spot::Environment::Production, pools)
            .unwrap()
            .rest_url(url)
            .unwrap()
            .clock(clock())
            .credentials(credentials()),
    )
    .unwrap()
}
/// Whether a Spot cancel reached the venue, whatever its synthetic answer decodes to.
async fn spot_cancel_is_sent(client: &spot::RestClient, venue: &HttpFixture) -> bool {
    let before = venue.connections_accepted();
    let cancel = spot::rest_requests::DeleteOrder::new()
        .symbol(symbol())
        .order_id(7);
    let _ = client.delete_order(&cancel, deadline()).await;
    venue.connections_accepted() == before + 1
}
fn margin_config(pools: &WeightPools, url: &str) -> margin::Config {
    margin::Config::with_pools(pools)
        .unwrap()
        .rest_url(url)
        .unwrap()
        .clock(clock())
        .credentials(credentials())
}
async fn margin_cancel_is_sent(client: &margin::RestClient, venue: &HttpFixture) -> bool {
    let before = venue.connections_accepted();
    let cancel = margin::rest_requests::MarginAccountCancelOrder::new()
        .symbol(symbol())
        .order_id(margin::OrderId::new(7));
    let _ = client
        .margin_account_cancel_order(&cancel, deadline())
        .await;
    venue.connections_accepted() == before + 1
}

#[tokio::test]
async fn a_refused_stream_holds_futures_and_never_spot_or_margin_cancels() {
    for (status, headers) in [(429, "Retry-After: 120\r\n"), (418, "")] {
        let pools = WeightPools::new();
        let host = HttpFixture::new(status, headers, "", None, false).await;
        let venue = HttpFixture::new(200, "", "{}", None, false).await;
        let config = stream_config(&pools, &host.url);
        assert!(matches!(dial(&config).await, Error::Transport { .. }));
        assert_eq!(host.connections_accepted(), 1);

        assert!(spot_cancel_is_sent(&spot_client(&pools, &venue.url), &venue).await);
        let margin = margin::RestClient::new(margin_config(&pools, &venue.url)).unwrap();
        assert!(margin_cancel_is_sent(&margin, &venue).await);

        let sent = venue.connections_accepted();
        let futures = usdm::RestClient::new(futures_config(&pools, &venue.url)).unwrap();
        assert!(matches!(
            futures_cancel(&futures).await,
            Err(Error::Admission { .. } | Error::CooldownTimingUnknown)
        ));
        assert_eq!(venue.connections_accepted(), sent);
        // The host that refused is not dialled again.
        assert!(matches!(
            dial(&config).await,
            Error::Admission { .. } | Error::CooldownTimingUnknown
        ));
        assert_eq!(host.connections_accepted(), 1);
        host.finish().await;
        venue.finish().await;
    }
}

#[tokio::test]
async fn a_futures_ban_stops_the_stream_before_it_dials_and_a_spot_ban_does_not() {
    let pools = WeightPools::new();
    let banned = HttpFixture::new(418, "", "{}", None, false).await;
    let host = HttpFixture::new(410, "", "", None, false).await;
    let config = stream_config(&pools, &host.url);

    assert!(spot_cancel_is_sent(&spot_client(&pools, &banned.url), &banned).await);
    assert!(matches!(dial(&config).await, Error::Transport { .. }));
    assert_eq!(host.connections_accepted(), 1);

    let futures_config = futures_config(&pools, &banned.url);
    let futures = usdm::RestClient::new(futures_config.clone()).unwrap();
    futures_cancel(&futures).await.unwrap_err();
    assert!(matches!(dial(&config).await, Error::CooldownTimingUnknown));
    assert_eq!(host.connections_accepted(), 1);

    futures_config.release_unknown_ban().unwrap();
    assert!(matches!(dial(&config).await, Error::Transport { .. }));
    assert_eq!(host.connections_accepted(), 2);
    banned.finish().await;
    host.finish().await;
}

#[tokio::test]
async fn the_connection_window_is_shared_with_the_other_margin_and_spot_sockets() {
    let mut limits = BudgetLimits::spot();
    limits.connections_per_five_minutes = Some(1);
    let host = HttpFixture::new(410, "", "", None, false).await;
    let config = stream_config(&WeightPools::new(), &host.url)
        .budgets(Budgets::new(limits).unwrap())
        .risk_url(&host.url.replace("http", "ws"))
        .unwrap();
    assert!(matches!(dial(&config).await, Error::Transport { .. }));
    assert!(matches!(dial(&config).await, Error::Admission { .. }));
    assert!(matches!(
        margin::RiskStream::connect(config, &SensitiveString::new("synthetic-risk-key")).await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(host.connections_accepted(), 1);
    host.finish().await;
}

#[tokio::test]
async fn an_open_stream_leaves_the_futures_and_margin_cancel_reserves_whole() {
    let pools = WeightPools::new();
    let venue = HttpFixture::new(200, "", "{}", None, false).await;
    let futures_config = futures_config(&pools, &venue.url);
    futures_config
        .set_exit_reserve(ExitReserve::default().request_weight(2399))
        .unwrap();
    let futures = usdm::RestClient::new(futures_config).unwrap();
    let margin_config = margin_config(&pools, &venue.url);
    margin_config
        .set_exit_reserve(ExitReserve::default().sapi_weight(11_995))
        .unwrap();
    let margin = margin::RestClient::new(margin_config).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let stream = listener.accept().await.unwrap().0;
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        while ws.next().await.is_some() {}
    });
    let (stream, mut events, driver) =
        margin::UserDataStream::connect(stream_config(&pools, &url), &key())
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());

    let time = usdm::rest_requests::CheckServerTime::new();
    // The stream's handshake took none of the one unit left to ordinary requests.
    let _ = futures.check_server_time(&time, deadline()).await;
    assert_eq!(venue.connections_accepted(), 1);
    assert!(matches!(
        futures.check_server_time(&time, deadline()).await,
        Err(Error::Admission { .. })
    ));
    assert!(!matches!(
        futures_cancel(&futures).await,
        Err(Error::Admission { .. })
    ));
    let query = margin::rest_requests::QueryMarginAccountsOrder::new()
        .symbol(symbol())
        .order_id(margin::OrderId::new(7));
    assert!(matches!(
        margin.query_margin_accounts_order(&query, deadline()).await,
        Err(Error::Admission { .. })
    ));
    assert!(margin_cancel_is_sent(&margin, &venue).await);

    stream.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
    venue.finish().await;
}

#[test]
fn the_stream_reports_the_futures_pool_unless_given_its_own_owner() {
    let config = margin::WsConfig::with_pools(&WeightPools::new()).unwrap();
    assert_eq!(
        config.user_data_pool_key(),
        Some(PoolKey::new(
            VenuePool::Futures,
            PoolEnvironment::Production
        ))
    );
    let own = Budgets::new(BudgetLimits::usdm()).unwrap();
    assert_eq!(config.user_data_budgets(own).user_data_pool_key(), None);
}
