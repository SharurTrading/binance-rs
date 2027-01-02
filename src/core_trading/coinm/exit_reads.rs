// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The reads an exit makes before it can cancel or close, admitted from the exit reserve.
//!
//! Each method sends the same request as its ordinary counterpart and is admitted as
//! cancellations and reducing orders are: up to the venue's whole limit, the exit
//! reserve included. Only these explicit calls draw on the reserve; the ordinary
//! methods never do, whatever the caller intends.
//!
//! After [`super::RestClient::cancel_all_algo_open_orders`], whose reply says neither, the
//! two order reads show what is still open and the position read shows what the account
//! holds. An order that triggered and filled first is in neither order list. Send the
//! position read with a `pair` or `marginAsset`; without either it may leave out
//! contracts that are not in `TRADING` status.

use super::rest_models::{
    CurrentAllOpenOrdersResponse, OpenAlgoOrdersResponse, PositionInformationResponse,
};
use super::rest_requests::{CurrentAllOpenOrders, OpenAlgoOrders, PositionInformation};
use crate::{Error, Response};
use tokio::time::Instant;

impl crate::core::ExitRead for CurrentAllOpenOrders {}

impl crate::core::ExitRead for OpenAlgoOrders {}

impl crate::core::ExitRead for PositionInformation {}

impl super::RestClient {
    /// [currentAllOpenOrders](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#current-all-open-orders)
    /// for an exit, admitted from the exit reserve.
    ///
    /// The same read as [`Self::current_all_open_orders`], for an exit that must name
    /// the regular orders it cancels. It is sent at most once and never waits for
    /// capacity.
    ///
    /// # Errors
    /// As [`Self::current_all_open_orders`].
    /// Nothing is sent when the request is refused before sending: [`Error::Admission`]
    /// when the venue's whole limit, reserve included, is spent in the current window
    /// or a venue `Retry-After` cooldown is active, with `retry_after` saying when to
    /// try again; [`Error::CooldownTimingUnknown`] while a ban the venue gave no
    /// timing for stands; and [`Error::Expired`] once `deadline` has passed.
    pub async fn current_all_open_orders_for_exit(
        &self,
        request: &CurrentAllOpenOrders,
        deadline: Instant,
    ) -> Result<Response<CurrentAllOpenOrdersResponse>, Error> {
        self.inner.execute_exit_read(request, deadline).await
    }

    /// [openAlgoOrders](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#current-all-algo-open-orders)
    /// for an exit, admitted from the exit reserve.
    ///
    /// The same read as [`Self::open_algo_orders`], for an exit that must name the
    /// conditional orders it cancels one by one. It is sent at most once and never
    /// waits for capacity.
    ///
    /// # Errors
    /// As [`Self::open_algo_orders`].
    /// Nothing is sent when the request is refused before sending: [`Error::Admission`]
    /// when the venue's whole limit, reserve included, is spent in the current window
    /// or a venue `Retry-After` cooldown is active, with `retry_after` saying when to
    /// try again; [`Error::CooldownTimingUnknown`] while a ban the venue gave no
    /// timing for stands; and [`Error::Expired`] once `deadline` has passed.
    pub async fn open_algo_orders_for_exit(
        &self,
        request: &OpenAlgoOrders,
        deadline: Instant,
    ) -> Result<Response<OpenAlgoOrdersResponse>, Error> {
        self.inner.execute_exit_read(request, deadline).await
    }

    /// [positionInformation](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#position-information)
    /// for an exit, admitted from the exit reserve.
    ///
    /// The same read as [`Self::position_information`], for an exit that must learn
    /// the positions it closes. It is sent at most once and never waits for capacity.
    ///
    /// Send `marginAsset` or `pair`. Without either, the read may leave out a position on a
    /// contract that is delivering, settling or halted. [`Self::position_information`] says
    /// how the venue's notes differ on this.
    ///
    /// # Errors
    /// As [`Self::position_information`].
    /// Nothing is sent when the request is refused before sending: [`Error::Admission`]
    /// when the venue's whole limit, reserve included, is spent in the current window
    /// or a venue `Retry-After` cooldown is active, with `retry_after` saying when to
    /// try again; [`Error::CooldownTimingUnknown`] while a ban the venue gave no
    /// timing for stands; and [`Error::Expired`] once `deadline` has passed.
    pub async fn position_information_for_exit(
        &self,
        request: &PositionInformation,
        deadline: Instant,
    ) -> Result<Response<PositionInformationResponse>, Error> {
        self.inner.execute_exit_read(request, deadline).await
    }
}
