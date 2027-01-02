// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Documented quotas that only some endpoints draw on, beside request weight.

use super::WindowCharge;

/// The per-IP request quotas of the USDⓈ-M funding reads, one unit a request:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#get-funding-rate-history>
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FundingQuota {
    /// `fundingInfo`, and `fundingRate` with a `limit` of 200 or less: 500 in five minutes.
    Shared,
    /// `fundingRate` with a `limit` above 200: 100 in five minutes.
    LargeHistory,
}

impl FundingQuota {
    pub(super) fn window(self) -> WindowCharge {
        match self {
            Self::Shared => ("funding", 300_000, 500, 1),
            Self::LargeHistory => ("fundingLargeHistory", 300_000, 100, 1),
        }
    }
}

/// The calendar-month quota that a history download job draws on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DownloadQuota {
    /// USDⓈ-M order history; Portfolio Margin states the same limit for its UM orders.
    Orders,
    /// USDⓈ-M trade history; Portfolio Margin states the same limit for its UM trades.
    Trades,
    /// Transaction history of both futures markets, which share one quota.
    FuturesTransactions,
    /// COIN-M order history.
    CoinmOrders,
    /// COIN-M trade history.
    CoinmTrades,
    /// Portfolio Margin UM transaction history.
    PortfolioUmTransactions,
    /// Portfolio Margin CM order history.
    PortfolioCmOrders,
    /// Portfolio Margin CM trade history.
    PortfolioCmTrades,
    /// Portfolio Margin CM transaction history.
    PortfolioCmTransactions,
}

impl DownloadQuota {
    /// The account counter it is counted under, and the jobs a month admits.
    pub(super) fn per_month(self) -> (&'static str, u64) {
        match self {
            Self::Orders => ("downloadOrders", 10),
            Self::Trades => ("downloadTrades", 5),
            Self::FuturesTransactions => ("downloadIncome", 100),
            Self::CoinmOrders => ("downloadCMOrders", 8),
            Self::CoinmTrades => ("downloadCMTrades", 8),
            Self::PortfolioUmTransactions => ("downloadPMUMIncome", 5),
            Self::PortfolioCmOrders => ("downloadPMCMOrders", 10),
            Self::PortfolioCmTrades => ("downloadPMCMTrades", 5),
            Self::PortfolioCmTransactions => ("downloadPMCMIncome", 5),
        }
    }
}
