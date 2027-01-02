// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Received rate evidence is applied only at a valid receipt-time observation.

use crate::core::{Budgets, Clock, Cost, Error, Outcome, ResponseMeta, TransportFailure};

#[derive(Clone, Copy)]
pub(crate) enum Transport {
    Http(Cost),
    /// An upgrade handshake: its evidence holds the pool, but it is never an answer.
    Handshake,
}

pub(crate) fn observe(
    budgets: &Budgets,
    clock: &dyn Clock,
    meta: &ResponseMeta,
    outcome: Outcome,
    transport: Transport,
) -> Result<u64, Error> {
    let failed = || {
        crate::core::http::transport_after_response(
            meta,
            outcome,
            TransportFailure::RateEvidenceFailed,
        )
    };
    let Ok(now) = clock.now_millis() else {
        budgets
            .hold_after_receipt_failure(Some(meta.status), (&meta.rates).into())
            .map_err(|_| failed())?;
        return Err(failed());
    };
    match transport {
        Transport::Http(cost) => budgets.observe_cost(cost, &meta.rates, now, meta.status),
        Transport::Handshake => budgets
            .hold_unknown_ban(Some(meta.status), &meta.rates)
            .and_then(|_| budgets.observe(&meta.rates, now, true)),
    }
    .map_err(|_| failed())?;
    Ok(now)
}
