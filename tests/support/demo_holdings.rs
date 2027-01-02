// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What a Futures probe still holds on Demo, for the cleanup in `close_out.rs`.

use super::close_out::{Holdings, holding};
use super::loopback::{Loopback, json};
use binance_client::coinm::rest_requests::{
    CurrentAllOpenOrders as CoinmOpenOrders, OpenAlgoOrders, PositionInformation,
};
use binance_client::usdm::rest_requests::{
    CurrentAllAlgoOpenOrders, CurrentAllOpenOrders, PositionInformationV3,
};
use binance_client::{Credentials, Decimal, Error, Symbol, WeightPools, coinm, usdm};
use std::collections::BTreeMap;
use std::time::Duration;

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(20)
}

/// Orders are read before positions, so a fill between the reads is still seen.
pub async fn usdm_holdings(client: &usdm::RestClient, symbol: &Symbol) -> Result<Holdings, Error> {
    let orders = client
        .current_all_open_orders(
            &CurrentAllOpenOrders::new().symbol(symbol.clone()),
            deadline(),
        )
        .await?;
    let algo_orders = client
        .current_all_algo_open_orders(
            &CurrentAllAlgoOpenOrders::new().symbol(symbol.clone()),
            deadline(),
        )
        .await?;
    // This read lists only symbols with a position or an open order:
    // <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#position-information-v3>
    let positions = client
        .position_information_v3(
            &PositionInformationV3::new().symbol(symbol.clone()),
            deadline(),
        )
        .await?;
    Ok(Holdings {
        orders: orders.data.len(),
        algo_orders: algo_orders.data.len(),
        positions: positions.data.iter().map(|row| row.position_amt).collect(),
    })
}

/// The COIN-M counterpart of [`usdm_holdings`]. This market lists flat symbols too, so
/// a missing row is an amount the venue did not state:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#position-information>
pub async fn coinm_holdings(
    client: &coinm::RestClient,
    symbol: &Symbol,
) -> Result<Holdings, Error> {
    let orders = client
        .current_all_open_orders(&CoinmOpenOrders::new().symbol(symbol.clone()), deadline())
        .await?;
    let algo_orders = client
        .open_algo_orders(&OpenAlgoOrders::new().symbol(symbol.clone()), deadline())
        .await?;
    let rows = client
        .position_information(
            &PositionInformation::new().pair(Symbol::new("BTCUSD")?),
            deadline(),
        )
        .await?;
    let mut positions: Vec<_> = rows
        .data
        .iter()
        .filter(|row| row.symbol.as_ref() == Some(symbol))
        .map(|row| row.position_amt)
        .collect();
    if positions.is_empty() {
        positions.push(None);
    }
    Ok(Holdings {
        orders: orders.data.len(),
        algo_orders: algo_orders.data.len(),
        positions,
    })
}

/// Both markets on a loopback venue that answers every request with `[]`, except that for the
/// positions.
pub struct Markets {
    pub usdm: usdm::RestClient,
    pub coinm: coinm::RestClient,
    pub venue: Loopback,
}

impl Markets {
    pub async fn new(positions: &str) -> Self {
        let positions = positions.to_owned();
        let venue = Loopback::new(move |request| {
            let asked = request.route.ends_with("/positionRisk");
            json(if asked { &positions } else { "[]" })
        })
        .await;
        let credentials = || Credentials::hmac("synthetic-key", "synthetic-secret").unwrap();
        let pools = WeightPools::new();
        let usdm = usdm::Config::with_pools(usdm::Environment::Demo, &pools).unwrap();
        let usdm = usdm
            .rest_url(&venue.url)
            .unwrap()
            .credentials(credentials());
        let coinm = coinm::Config::with_pools(coinm::Environment::Demo, &pools).unwrap();
        let coinm = coinm
            .rest_url(&venue.url)
            .unwrap()
            .credentials(credentials());
        Self {
            usdm: usdm::RestClient::new(usdm).unwrap(),
            coinm: coinm::RestClient::new(coinm).unwrap(),
            venue,
        }
    }

    /// The orders that were sent, on USD-M and then on COIN-M.
    pub fn orders(&self) -> [Vec<BTreeMap<String, String>>; 2] {
        ["POST /fapi/v1/order", "POST /dapi/v1/order"].map(|route| self.venue.asked(route))
    }
}

async fn read_with(positions: &str) -> (Holdings, Holdings) {
    let markets = Markets::new(positions).await;
    (
        usdm_holdings(&markets.usdm, &Symbol::new("BTCUSDT").unwrap())
            .await
            .unwrap(),
        coinm_holdings(&markets.coinm, &Symbol::new("BTCUSD_PERP").unwrap())
            .await
            .unwrap(),
    )
}

/// USD-M leaves a flat symbol out of its position read; COIN-M lists it.
#[tokio::test]
async fn an_empty_position_read_is_flat_on_usdm_only() {
    let (usdm, coinm) = read_with("[]").await;
    assert_eq!(usdm, holding(0, 0, &[]));
    assert!(usdm.nothing());
    assert_eq!(coinm, holding(0, 0, &[None]));
    assert!(!coinm.nothing());
}

/// Each market asks for its own symbol, and the COIN-M read picks its rows out of the pair's.
#[tokio::test]
async fn a_position_row_without_an_amount_is_not_flat_on_either_market() {
    let (usdm, coinm) = read_with(
        r#"[{"symbol":"BTCUSD_PERP","positionSide":"LONG"},{"symbol":"BTCUSD_PERP","positionSide":"SHORT","positionAmt":"0"}]"#,
    )
    .await;
    for read in [usdm, coinm] {
        assert_eq!(read, holding(0, 0, &[None, Some(Decimal::ZERO)]));
        assert!(!read.nothing());
    }
}
