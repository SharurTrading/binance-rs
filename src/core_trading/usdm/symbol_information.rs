// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Single-symbol exchange-information reads over the documented whole-market
//! endpoint.

use super::rest_models::ExchangeInformationResponseSymbolsItem;
use crate::{Error, Response, Symbol};
use tokio::time::Instant;

impl super::RestClient {
    /// Read one symbol's exchange-information row.
    ///
    /// The documented endpoint
    /// ([exchange information](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#exchange-information),
    /// `GET /fapi/v1/exchangeInfo`, IP weight 1) takes no parameters: the
    /// venue's catalogue lists none, and a live check on 2026-12-12 confirmed
    /// a `symbol` query is ignored (the full listing returns unchanged). This
    /// read therefore performs that documented whole-market request exactly as
    /// [`Self::exchange_information`] does — including adopting its stated
    /// limits — and returns only the requested symbol's row, so the caller
    /// never decodes or searches the whole listing. The wire payload remains
    /// the whole listing; no invented parameter is sent. See issue #203:
    /// <https://github.com/SharurTrading/binance-rs/issues/203>
    ///
    /// The `symbol` is validated by [`Symbol`] before any send, like every
    /// other request that names a symbol.
    ///
    /// # Errors
    /// As [`Self::exchange_information`]. A listing with no row for `symbol`
    /// (including a listing that omits `symbols`) returns [`Error::Gap`]:
    /// the venue's answer is retained evidence, never an invented definition.
    pub async fn exchange_information_for_symbol(
        &self,
        symbol: &Symbol,
        deadline: Instant,
    ) -> Result<Response<ExchangeInformationResponseSymbolsItem>, Error> {
        let response = self
            .exchange_information(&super::rest_requests::ExchangeInformation::new(), deadline)
            .await?;
        let data = response
            .data
            .symbols
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.symbol.as_ref() == Some(symbol))
            .ok_or(Error::Gap(
                "exchange information has no row for the requested symbol",
            ))?;
        Ok(Response {
            data,
            meta: response.meta,
        })
    }
}
