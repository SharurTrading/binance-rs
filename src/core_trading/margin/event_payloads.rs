// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Retained future REST fields with redacted diagnostics.
pub use crate::core::wire::UnknownMessage;
use serde_json::Value;

use crate::core::zeroized::zeroized;

/// Native Margin execution and risk evidence, never projected into Spot account state.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum UserPayload {
    /// Announced native margin level/status evidence, distinct from legacy risk events.
    MarginLevelChange(Box<super::stream_models::MarginLevelChangeEvent>),
    /// Announced native per-asset liability records, never a full account replacement.
    LiabilityChange(Box<super::stream_models::LiabilityChangeEvent>),
    /// Cross-margin risk level and call status; no liquidation policy is selected.
    MarginLevelStatusChange(Box<super::stream_models::MarginLevelStatusChangeEvent>),
    /// Native asset principal and interest update, not a full account snapshot.
    UserLiabilityChange(Box<super::stream_models::UserLiabilityChangeEvent>),
    /// Partial balance delta with asset identity.
    BalanceUpdate(Box<super::stream_models::BalanceUpdateEvent>),
    /// Partial free/locked balance update, never a full account replacement.
    OutboundAccountPosition(Box<super::stream_models::OutboundAccountPositionEvent>),
    /// Order execution with client identity and distinct commission asset.
    ExecutionReport(Box<super::stream_models::ExecutionReportEvent>),
    /// Native order-list state; all legs retained.
    ListStatus(Box<super::stream_models::ListStatusEvent>),
    /// Expired risk listen key; no continuity is claimed across renewal.
    ListenKeyExpired(Box<super::stream_models::ListenKeyExpiredEvent>),
    /// Token subscription expired or explicitly terminated by the venue.
    EventStreamTerminated {
        /// Venue event time, in documented milliseconds.
        event_time: i64,
    },
    /// Future event evidence retained with redacted diagnostics.
    Unknown(UnknownMessage),
}
/// Decode a documented Margin event without inventing missing fields or decimals.
///
/// # Errors
/// Returns a named field diagnostic for malformed known events, or an
/// explicit gap for a missing event discriminator.
pub fn user_payload(value: Value) -> Result<UserPayload, crate::Error> {
    // A message can name the listen key, even one that is refused here, so it is zeroized on drop.
    let value = zeroized(value);
    let kind = value
        .get("e")
        .and_then(Value::as_str)
        .ok_or(crate::Error::Gap("Margin event type required"))?
        .to_owned();
    match kind.as_str() {
        "marginLevelChange" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::MarginLevelChange(Box::new(v))),
        "liabilityChange" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::LiabilityChange(Box::new(v))),
        "MARGIN_LEVEL_STATUS_CHANGE" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::MarginLevelStatusChange(Box::new(v))),
        "USER_LIABILITY_CHANGE" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::UserLiabilityChange(Box::new(v))),
        "balanceUpdate" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::BalanceUpdate(Box::new(v))),
        "outboundAccountPosition" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::OutboundAccountPosition(Box::new(v))),
        "executionReport" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::ExecutionReport(Box::new(v))),
        "listStatus" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::ListStatus(Box::new(v))),
        "listenKeyExpired" => crate::core::decode::decode_account_event(&kind, &value)
            .map(|v| UserPayload::ListenKeyExpired(Box::new(v))),
        "eventStreamTerminated" => value
            .get("E")
            .and_then(Value::as_i64)
            .map(|event_time| UserPayload::EventStreamTerminated { event_time })
            .ok_or(crate::Error::MalformedEvent {
                kind: "eventStreamTerminated".to_owned(),
                field: "E".to_owned(),
                expected: "a 64-bit integer".to_owned(),
            }),
        _ => Ok(UserPayload::Unknown(UnknownMessage::kept(value))),
    }
}
