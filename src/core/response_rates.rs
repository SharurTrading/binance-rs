// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Received rate evidence is applied only at a valid receipt-time observation.

use crate::core::{
    Budgets, Clock, Cost, Error, Outcome, ResponseMeta, TransportFailure,
    rate::{RetryScope, RetryToken},
};
use serde_json::Value;

/// What the headers of one HTTP reply led to, before its body was read.
pub(crate) struct Receipt {
    /// When the reply arrived; `None` if the clock could not be read.
    pub at: Option<u64>,
    places_orders: bool,
    wait: Option<RetryToken>,
}

impl Receipt {
    /// Apply the headers of a reply, or hold the pool if the clock cannot be read.
    ///
    /// The venue has answered whatever this client can record of its rates, so nothing here
    /// stands in for the answer. An owner whose state could not be changed is poisoned, and
    /// refuses every later request itself.
    pub(crate) fn observe(
        budgets: &Budgets,
        clock: &dyn Clock,
        meta: &ResponseMeta,
        cost: Cost,
    ) -> Self {
        let at = clock.now_millis().ok();
        let wait = match at {
            Some(now) => budgets.observe_cost(cost, &meta.rates, now, meta.status),
            None => budgets.hold_after_receipt_failure(
                Some(meta.status),
                (&meta.rates).into(),
                RetryScope::Address,
            ),
        };
        Self {
            at,
            places_orders: cost.placements() > 0,
            wait: wait.unwrap_or_default(),
        }
    }

    /// Move the wait off the address once the body shows that it is for the account's orders.
    pub(crate) fn settle_scope(&self, budgets: &Budgets, status: u16, body: &Value) {
        if let Some(wait) = &self.wait
            && RetryScope::of_error(self.places_orders, status, body) == RetryScope::AccountOrders
        {
            // This only fails on a poisoned owner, where the wait stays on the address.
            let _ = budgets.hold_orders_instead(wait);
        }
    }
}

/// Apply the evidence of an upgrade handshake. It holds the pool, but it is never an answer.
pub(crate) fn observe_handshake(
    budgets: &Budgets,
    clock: &dyn Clock,
    meta: &ResponseMeta,
) -> Result<(), Error> {
    let applied = match clock.now_millis() {
        Ok(now) => budgets
            .hold_unknown_ban(Some(meta.status), &meta.rates)
            .and_then(|_| budgets.observe(&meta.rates, now, true)),
        Err(error) => budgets
            .hold_after_receipt_failure(
                Some(meta.status),
                (&meta.rates).into(),
                RetryScope::Address,
            )
            .and(Err(error)),
    };
    applied.map_err(|_| {
        crate::core::http::transport_after_response(
            meta,
            Outcome::ReadFailed,
            TransportFailure::RateEvidenceFailed,
        )
    })
}
