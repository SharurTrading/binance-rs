// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The Margin risk stream answers to its own host alone.
//!
//! Binance does not publish which limit covers `margin-stream.binance.com`, or that it
//! shares one with another host:
//! <https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    BudgetLimits, Budgets, Credentials, Error, PoolEnvironment, PoolKey, SensitiveString, Symbol,
    VenuePool, WeightPools, margin, spot, usdm,
};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

fn credentials() -> Credentials {
    Credentials::hmac("synthetic-key", "synthetic-secret").unwrap()
}
/// A five-minute boundary, so no window ends during a test.
fn clock() -> Arc<FixedClock> {
    Arc::new(FixedClock(1_798_000_200_000))
}
fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}
fn risk_config(pools: &WeightPools, host: &HttpFixture) -> margin::WsConfig {
    margin::WsConfig::with_pools(pools)
        .unwrap()
        .risk_url(&host.url.replace("http", "ws"))
        .unwrap()
        .clock(clock())
}
async fn dial(config: &margin::WsConfig) -> Error {
    margin::RiskStream::connect(config.clone(), &SensitiveString::new("synthetic-risk-key"))
        .await
        .err()
        .unwrap()
}
/// Send one cancel on Spot, USDⓈ-M and Margin, and count those that reached the venue,
/// whatever its synthetic answers decode to.
async fn cancels_sent(pools: &WeightPools, venue: &HttpFixture) -> usize {
    let before = venue.connections_accepted();
    let spot = spot::RestClient::new(
        spot::Config::with_pools(spot::Environment::Production, pools)
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock())
            .credentials(credentials()),
    )
    .unwrap();
    let cancel = spot::rest_requests::DeleteOrder::new()
        .symbol(symbol())
        .order_id(7);
    let _ = spot.delete_order(&cancel, deadline()).await;
    let futures = usdm::RestClient::new(
        usdm::Config::with_pools(usdm::Environment::Production, pools)
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock())
            .credentials(credentials()),
    )
    .unwrap();
    let cancel = usdm::rest_requests::CancelOrder::new()
        .symbol(symbol())
        .order_id(7);
    let _ = futures.cancel_order(&cancel, deadline()).await;
    let margin = margin::RestClient::new(
        margin::Config::with_pools(pools)
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock())
            .credentials(credentials()),
    )
    .unwrap();
    let cancel = margin::rest_requests::MarginAccountCancelOrder::new()
        .symbol(symbol())
        .order_id(margin::OrderId::new(7));
    let _ = margin
        .margin_account_cancel_order(&cancel, deadline())
        .await;
    venue.connections_accepted() - before
}

#[tokio::test]
async fn a_refused_risk_stream_holds_its_own_host_and_no_cancel() {
    for (status, headers) in [(429, "Retry-After: 120\r\n"), (418, "")] {
        let pools = WeightPools::new();
        let host = HttpFixture::new(status, headers, "", None, false).await;
        let venue = HttpFixture::new(200, "", "{}", None, false).await;
        assert!(matches!(
            dial(&risk_config(&pools, &host)).await,
            Error::Transport { .. }
        ));
        assert_eq!(host.connections_accepted(), 1);

        assert_eq!(cancels_sent(&pools, &venue).await, 3, "after a {status}");

        // Another client of the registry does not dial the host that refused.
        assert!(matches!(
            dial(&risk_config(&pools, &host)).await,
            Error::Admission { .. } | Error::CooldownTimingUnknown
        ));
        assert_eq!(host.connections_accepted(), 1);
        host.finish().await;
        venue.finish().await;
    }
}

#[tokio::test]
async fn a_ban_on_the_other_hosts_does_not_stop_the_risk_stream() {
    let pools = WeightPools::new();
    let banned = HttpFixture::new(418, "", "{}", None, false).await;
    let host = HttpFixture::new(410, "", "", None, false).await;
    assert_eq!(cancels_sent(&pools, &banned).await, 3);
    assert_eq!(cancels_sent(&pools, &banned).await, 0);

    assert!(matches!(
        dial(&risk_config(&pools, &host)).await,
        Error::Transport { .. }
    ));
    assert_eq!(host.connections_accepted(), 1);
    banned.finish().await;
    host.finish().await;
}

#[tokio::test]
async fn an_untimed_risk_ban_is_released_through_its_own_control() {
    let pools = WeightPools::new();
    let host = HttpFixture::new(418, "", "", None, false).await;
    let config = risk_config(&pools, &host);
    dial(&config).await;
    assert!(matches!(dial(&config).await, Error::CooldownTimingUnknown));

    let control = config.risk_hold_control();
    assert!(control.snapshot().unwrap().venue().is_some());
    control.release_unknown_ban().unwrap();

    assert!(matches!(dial(&config).await, Error::Transport { .. }));
    assert_eq!(host.connections_accepted(), 2);
    host.finish().await;
}

#[test]
fn the_risk_stream_reports_its_hosts_pool_unless_given_its_own_owner() {
    let config = margin::WsConfig::with_pools(&WeightPools::new()).unwrap();
    assert_eq!(
        config.risk_pool_key(),
        Some(PoolKey::new(
            VenuePool::MarginRisk,
            PoolEnvironment::Production
        ))
    );
    let own = Budgets::new(BudgetLimits::spot()).unwrap();
    assert_eq!(config.risk_budgets(own).risk_pool_key(), None);
}
