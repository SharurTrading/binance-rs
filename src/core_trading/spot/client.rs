// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Native REST transport and shared client configuration.

use super::{Config, rest_models::AggTradesResponse, rest_requests::AggTrades};
use crate::RequestReceipt;
use tokio::time::Instant;

/// Cloneable REST client; clones share transport pools and venue budgets.
#[derive(Clone)]
pub struct RestClient {
    pub(crate) inner: crate::core::HttpClient,
}

impl RestClient {
    /// The IP windows of the pool this client draws on, read at its clock; see
    /// [`Config::pool_usage`].
    ///
    /// # Errors
    /// Returns the clock's error, or a configuration error if the pool's lock is
    /// poisoned.
    pub fn pool_usage(&self) -> Result<crate::PoolUsage, crate::Error> {
        self.inner.pool_usage()
    }
    /// This account owner's order windows at this client's clock;
    /// see [`Config::account_usage`].
    ///
    /// # Errors
    /// Returns the clock's error, or a configuration error if a budget lock is poisoned.
    pub fn account_usage(&self) -> Result<crate::AccountUsage, crate::Error> {
        self.inner.account_usage()
    }
    /// Clear an IP ban the venue gave no timing for, on the pool this client draws on;
    /// see [`Config::release_unknown_ban`].
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_unknown_ban(&self) -> Result<(), crate::Error> {
        self.inner.release_unknown_ban()
    }
    /// Install the observer of holds of unknown length on the pool this client draws
    /// on; see [`Budgets::set_hold_observer`](crate::Budgets::set_hold_observer).
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn set_hold_observer(
        &self,
        observer: std::sync::Arc<dyn crate::HoldObserver>,
    ) -> Result<(), crate::Error> {
        self.inner.set_hold_observer(observer)
    }
    /// The venue pool this client draws on; see [`Config::pool_key`].
    #[must_use]
    pub fn pool_key(&self) -> Option<crate::PoolKey> {
        self.inner.pool_key()
    }
    /// Receive production SBE schema 3:6, or the newer version of schema 3 that Binance
    /// answers with once 3:6 is deprecated, into the same native response models.
    /// SBE timestamps/signing use microseconds; receive windows remain milliseconds.
    /// JSON negotiation errors retain status/rates; a successful JSON reply is refused as
    /// [`crate::TransportFailure::UnexpectedContentType`].
    ///
    /// # Errors
    /// Returns configuration errors without I/O. No retries or runtime are started.
    pub fn new_sbe(config: Config) -> Result<Self, crate::Error> {
        let mut client = Self::new(config.time_unit(crate::TimeUnit::Microseconds))?;
        client.inner = client.inner.binary_responses(
            super::sbe::schema::API_SCHEMA_PIN,
            super::sbe::schema::decode_api_value,
        );
        Ok(client)
    }
    /// Create a transport without starting a runtime or performing network I/O.
    ///
    /// # Errors
    /// Returns configuration errors from the HTTP transport.
    pub fn new(config: Config) -> Result<Self, crate::Error> {
        Ok(Self {
            inner: crate::core::HttpClient::new(
                config.rest,
                config.credentials,
                config.clock,
                config.budgets,
                config.timeout,
                config.proxy,
            )?
            .time_unit(config.time_unit),
        })
    }

    /// The same read as [`Self::agg_trades`] with local admission evidence on
    /// both success and failure. See [`RequestReceipt`] for cancellation semantics.
    pub async fn agg_trades_with_admission(
        &self,
        request: &AggTrades,
        deadline: Instant,
    ) -> RequestReceipt<AggTradesResponse> {
        self.inner.execute_with_admission(request, deadline).await
    }
}
