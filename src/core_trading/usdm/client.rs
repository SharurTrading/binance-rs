// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Native REST transport and shared client configuration.

use super::{
    Protocol,
    rest_models::{CompressedAggregateTradesListResponse, OldTradesLookupResponse},
    rest_requests::{CompressedAggregateTradesList, OldTradesLookup},
};
use crate::RequestReceipt;
use crate::core_trading::futures;
use tokio::time::Instant;

/// Cloneable REST client sharing native transport pools and venue budgets.
pub type RestClient = futures::RestClient<Protocol>;

impl RestClient {
    /// The same read as [`Self::compressed_aggregate_trades_list`] with local admission
    /// evidence on both success and failure. See [`RequestReceipt`] for cancellation semantics.
    pub async fn compressed_aggregate_trades_list_with_admission(
        &self,
        request: &CompressedAggregateTradesList,
        deadline: Instant,
    ) -> RequestReceipt<CompressedAggregateTradesListResponse> {
        self.inner.execute_with_admission(request, deadline).await
    }

    /// The same read as [`Self::old_trades_lookup`] with local admission evidence
    /// on both success and failure. See [`RequestReceipt`] for cancellation semantics.
    pub async fn old_trades_lookup_with_admission(
        &self,
        request: &OldTradesLookup,
        deadline: Instant,
    ) -> RequestReceipt<OldTradesLookupResponse> {
        self.inner.execute_with_admission(request, deadline).await
    }
}
