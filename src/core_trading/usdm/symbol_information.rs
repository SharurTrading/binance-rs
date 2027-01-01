// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Single-symbol exchange-information reads over the documented whole-market
//! endpoint.

use super::rest_models::ExchangeInformationResponseSymbolsItem;
use crate::{Error, Response, Symbol, core::listing::row_for_symbol};
use tokio::time::Instant;

impl super::RestClient {
    /// Read one symbol's exchange-information row.
    ///
    /// The venue serves only the whole market:
    /// [exchange information](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#exchange-information)
    /// (`GET /fapi/v1/exchangeInfo`, IP weight 1) documents no parameters, and a live
    /// check on 2026-12-12 saw a `symbol` query ignored. This sends the same request as
    /// [`Self::exchange_information`], adopts the limits the reply states, and returns
    /// the row that names `symbol`. It saves the caller the search, not the download:
    /// the client still receives and decodes the whole listing, so a caller that needs
    /// several symbols should read the listing once.
    ///
    /// # Errors
    /// As [`Self::exchange_information`]. Two more cases are [`Error::Transport`] with
    /// the reply's metadata, told apart by their [`TransportFailure`](crate::TransportFailure):
    ///
    /// - `SymbolNotListed`: the listing has no row for `symbol`.
    /// - `ResponseDecodeFailed`: the reply does not settle it, because it has no
    ///   `symbols`, has two rows for `symbol`, or has no row for it beside one that
    ///   names no symbol.
    pub async fn exchange_information_for_symbol(
        &self,
        symbol: &Symbol,
        deadline: Instant,
    ) -> Result<Response<ExchangeInformationResponseSymbolsItem>, Error> {
        let Response { data, meta } = self
            .exchange_information(&super::rest_requests::ExchangeInformation::new(), deadline)
            .await?;
        let listing = Response {
            data: data.symbols,
            meta,
        };
        row_for_symbol(listing, symbol, |row| row.symbol.as_ref())
    }
}
