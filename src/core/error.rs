// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::core::VenueMessage;
use std::{collections::BTreeMap, time::Duration};

/// What the available evidence proves about an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// Refused before the wire; the venue did not receive this attempt.
    NotSent,
    /// A documented definitive venue rejection.
    Rejected,
    /// A venue acknowledgment accepted a leg; this does not prove any fill.
    Accepted,
    /// A documented multi-leg operation accepted some work and refused other work.
    Partial,
    /// A mutation may have executed; query venue truth before taking further action.
    Unknown,
    /// A read failed; no mutation was requested.
    ReadFailed,
}

/// Safe classification of a transport or response failure.
///
/// The category does not reveal a raw dependency error, response body, or URL.
/// Header categories describe HTTP attempts, WebSocket upgrades included; body
/// categories describe HTTP attempts alone. The content type, binary decoding, response model
/// decoding and rate evidence are shared with WebSocket replies. A mutation timeout still has an
/// unknown outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportFailure {
    /// The request timed out before complete response headers arrived.
    ResponseHeadersTimeout,
    /// The request failed before complete response headers arrived.
    ResponseHeadersFailed,
    /// Received rate evidence could not be applied safely.
    ///
    /// A WebSocket upgrade reports it, and a read whose answer is the venue's own limits or
    /// counts. Any other reply reports what the venue answered instead.
    RateEvidenceFailed,
    /// Complete response headers arrived, but the body timed out.
    ResponseBodyTimeout,
    /// Complete response headers arrived, but the body could not be read.
    ResponseBodyFailed,
    /// A reply whose status is outside `2xx` had a body over 1 MiB (1,048,576 bytes). The
    /// client stopped reading, kept none of it and took no verdict from it, so a mutation's
    /// outcome is unknown. Status and rate headers are retained.
    ResponseBodyTooLarge,
    /// The WebSocket HTTP upgrade returned a status other than 101.
    WebSocketHandshakeRejected,
    /// A received 101 response failed the native WebSocket upgrade validation.
    WebSocketHandshakeInvalid,
    /// The WebSocket HTTP upgrade sent 64 KiB (65,536 bytes) or more without completing its
    /// reply headers, and the client stopped reading. Any status and rate headers received
    /// by then are retained.
    WebSocketHandshakeTooLarge,
    /// The response body was not valid JSON.
    JsonDecodeFailed,
    /// The response body, or the result inside a WebSocket reply, could not be decoded as the
    /// negotiated binary format. What it said is unknown, a refusal included.
    BinaryDecodeFailed,
    /// The response used an unexpected content type for negotiated binary data. On a WebSocket
    /// connection it was JSON that does not refuse the request, and its result was not read.
    UnexpectedContentType,
    /// A decoded response could not be converted to its operation's response type, or a
    /// WebSocket reply stated no usable status, or neither a result nor an error.
    ResponseDecodeFailed,
    /// The reply was read in full, and its listing has no row for the requested symbol.
    /// This is what the venue answered, not a fault in reading it.
    SymbolNotListed,
}

/// Venue rate evidence retained on successes and failures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RateEvidence {
    /// Safe rate/counter header names and values, including unknown future intervals.
    pub counters: BTreeMap<String, u64>,
    /// A positive `REQUEST_WEIGHT` per-minute limit the reply stated in its
    /// `rateLimits` alongside the counters, for the window they report; absent
    /// when it states none or its limit evidence is unusable, leaving the
    /// owner's existing limit standing.
    pub stated_weight_per_minute: Option<u64>,
    /// A counted rate-limit statement was malformed. No limit from that
    /// statement was adopted. A WebSocket response still retains its venue
    /// outcome and counter evidence; its driver also emits a continuity gap.
    /// Account order queries and exchange metadata fail with retained response metadata.
    pub stated_limits_unusable: bool,
    /// HTTP Retry-After seconds, or WebSocket retry deadline converted to a duration.
    pub retry_after: Option<Duration>,
    /// The venue sent retry timing this client cannot use, so no expiry is invented
    /// and every send sharing the owner is refused until the caller releases it with
    /// `release_unknown_ban`. Also set for an SBE `418` or `429` whose retry timing could
    /// not be read, which may have had none, and for a WebSocket deadline that arrived
    /// while the client could not read its clock.
    pub retry_after_unusable: bool,
}

/// Transport response metadata independent of product payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResponseMeta {
    /// Units selected for the provider timestamps in this response.
    pub time_unit: super::TimeUnit,
    /// Caller-supplied reconciliation identities keyed by parameter paths, including client,
    /// native order, order list, quote and withdrawal IDs; numbers retain exact decimal text.
    pub client_order_ids: BTreeMap<String, String>,
    /// HTTP-equivalent status.
    pub status: u16,
    /// The operation name; never a signed URI.
    pub operation: &'static str,
    /// Provider rate evidence.
    pub rates: RateEvidence,
}

/// A decoded product-native response together with its rate evidence.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Response<T> {
    /// Product-native response data. Batch responses preserve each member's outcome.
    pub data: T,
    /// Evidence from this attempt.
    pub meta: ResponseMeta,
}

/// Whether a particular HTTP request consumed local admission capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestAdmission {
    /// This attempt did not pass admission and did not consume its native cost.
    NotAdmitted,
    /// Admission charged this attempt's native cost, even if sending later failed.
    Admitted,
}

/// The result and local admission evidence for one completed HTTP read.
///
/// Admission is independent of the response or error, and refers only to this
/// invocation even when other clients share the budget. Admission does not prove
/// that the request reached the venue. Dropping the future before it returns
/// yields no receipt and does not refund an admitted attempt.
#[derive(Debug)]
#[non_exhaustive]
#[must_use]
pub struct RequestReceipt<T> {
    /// Whether the local rate budget granted admission to this attempt.
    pub admission: RequestAdmission,
    /// The original native response or typed failure from the same attempt.
    pub result: Result<Response<T>, Error>,
}

/// Typed evidence for an unsuccessful venue response, with venue text redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct VenueFailure {
    /// Caller-supplied order identities retained for reconciliation.
    pub client_order_ids: BTreeMap<String, String>,
    /// HTTP-equivalent status.
    pub status: u16,
    /// Operation identity, excluding parameters and secrets.
    pub operation: &'static str,
    /// Venue error code, absent if the error envelope itself was malformed.
    pub code: Option<i64>,
    /// Native string code, including leading zeros, when the product uses a string
    /// envelope; exact unless `text_truncated`. Redacted because future values may contain
    /// sensitive text.
    pub text_code: Option<super::SensitiveString>,
    /// Native unsuccessful/unknown submission status, retained without inventing
    /// acceptance from HTTP success; exact unless `text_truncated`. This is not an order
    /// lifecycle status.
    pub service_status: Option<super::SensitiveString>,
    /// Exact service success flag when the product supplies one.
    pub service_success: Option<bool>,
    /// Venue explanation when `msg` or `message` is a string. Explicit access
    /// is required because the venue may echo sensitive request data in this field.
    pub message: Option<VenueMessage>,
    /// Whether `text_code`, `service_status` or `message` was longer than 4 KiB and holds
    /// only its first 4,096 bytes, less any partial character. `code` and `outcome` come
    /// from the whole reply and are unaffected.
    pub text_truncated: bool,
    /// Classification of the operation's execution outcome.
    pub outcome: Outcome,
    /// Rate evidence, even when the payload could not be read or decoded.
    pub rates: RateEvidence,
    /// Safe, independent leg evidence from a documented partial-operation response.
    /// Financial/account payloads are not stored in errors; query venue state for fills.
    pub partial: Option<Box<PartialOperation>>,
}

/// Safe evidence for each leg of a multi-operation request, keyed by wire leg name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PartialOperation {
    /// Every venue-reported leg remains, including unknown outcomes. Empty when
    /// the product reports only an aggregate partial outcome without leg identities.
    pub legs: BTreeMap<String, OperationLeg>,
    /// Strongest documented overall execution evidence.
    pub outcome: Outcome,
}

/// Identifiers and execution evidence for one operation leg; never a raw body.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OperationLeg {
    /// Strongest outcome supported by the documented result and venue code.
    pub outcome: Outcome,
    /// Venue error code, including unknown future codes.
    pub code: Option<i64>,
    /// Venue order identity when an acknowledgment supplies it.
    pub order_id: Option<i64>,
    /// Client order identity returned by the venue, always whole. Absent when the venue sent
    /// none, or when `client_order_id_omitted`. The ID the caller sent is in
    /// [`VenueFailure::client_order_ids`]. For a cancel sent without an ID of its own, this is
    /// the one the venue generated, and that map holds none for the cancel.
    pub client_order_id: Option<String>,
    /// Whether the venue sent a client order ID over 4 KiB (4,096 bytes). It is left out
    /// because a cut ID would name another order. An acknowledgment left without its ID has
    /// an unknown outcome.
    pub client_order_id_omitted: bool,
}

/// Where a reply stopped decoding: the field at fault and the type expected there.
///
/// Neither holds a wire value, so both are safe to log.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MalformedField {
    /// Path of the field by wire names, such as `fills[0].price`, from the top of the
    /// operation's response. `(reply)` is the reply as a whole, and `*` a key that the
    /// response type does not name.
    pub field: String,
    /// What the field had to be, such as `an exact decimal`.
    pub expected: String,
}

/// Client errors never retain the transport request URL or raw response body.
/// Venue explanation fields may echo sensitive URLs and are redacted when formatted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Malformed FIX evidence, excluding raw sensitive fields.
    #[error("FIX decode failure: {reason} at byte {offset}{}", .tag.map_or_else(String::new, |tag| format!(" (tag {tag})")))]
    FixDecode {
        /// Native tag of the field that is malformed or missing. `None` when the bytes at
        /// `offset` state no readable tag, when the header is cut short, and for the framing
        /// header of a FIX SBE message, whose fields have no tag.
        tag: Option<u32>,
        /// Where the fault is, counted from the first byte of the refused message with its
        /// framing. A malformed field is given by its first byte, which is that of its tag in
        /// FIX text. A missing field is given by the end of the message or group entry that
        /// lacks it, one of the first three header fields by the place it has to have, and a
        /// cut header by the end of the input. A group entry that lacks the field that opens
        /// it is given by its first field: the first one that the entry before it already has.
        /// The missing count of a group is given by the first field of its entries.
        offset: usize,
        /// Static safe diagnostic.
        reason: &'static str,
    },
    /// A FIX message arrived with another sequence number than the next one. Counted from
    /// `expected`, the numbers before `received` are missing; the one after 4,294,967,295 is 0.
    /// A `received` that is behind `expected` shows no missing message, but possibly a repeated
    /// one.
    #[error("FIX inbound sequence gap: expected {expected}, received {received}")]
    FixSequence {
        /// The number that the next message had to have, the first missing one.
        expected: u32,
        /// The number that the message states.
        received: u32,
    },
    /// A caller's FIX field is malformed, or one its request needs is missing. Refused before
    /// sending. No message was read, so there is no byte offset to report. A request that
    /// lacks every one of several fields, of which any would do, is an [`Error::Validation`].
    #[error("invalid FIX field {tag}: {reason}")]
    FixField {
        /// Native tag of the malformed or missing field.
        tag: u32,
        /// Static safe diagnostic.
        reason: &'static str,
    },
    /// Invalid binary protocol evidence; no raw sensitive payload is retained.
    #[error("binary decode failure: {reason} at byte {offset}")]
    BinaryDecode {
        /// Schema ID if its header could be read.
        schema_id: Option<u16>,
        /// Schema version if its header could be read.
        version: Option<u16>,
        /// Native template ID if its header could be read.
        template_id: Option<u16>,
        /// Byte offset reached in the refused message, which a reply can embed. A FIX SBE
        /// message starts behind its six-byte framing header, which is not counted.
        offset: usize,
        /// Static safe diagnostic.
        reason: &'static str,
        /// The field at fault and the type expected there, by the schema's JSON names;
        /// `None` for a market stream frame.
        malformed: Option<Box<MalformedField>>,
    },
    /// Invalid input, rejected before network admission.
    #[error("invalid input: {0}")]
    Validation(&'static str),
    /// Invalid client configuration.
    #[error("invalid configuration: {0}")]
    Configuration(&'static str),
    /// Signing failed before network admission.
    #[error("signing failed")]
    Signing,
    /// An operation requiring credentials was refused before sending.
    #[error("credentials required")]
    CredentialsRequired,
    /// A budget or venue cooldown refused admission.
    #[error("rate admission refused; retry after {retry_after:?}")]
    Admission {
        /// How long to wait before a new attempt: the longest wait over every budget and
        /// cooldown that refused this one. No automatic retry is performed.
        ///
        /// After it, the same attempt fits, unless another attempt has used a shared budget
        /// in the meantime, or Binance has stated a higher count, a lower limit or a new
        /// cooldown. Two refusals have no wait that is long enough, and give an estimate: an
        /// attempt that is larger than a whole window allows, where it is the rest of that
        /// window, and a FIX session while every session that Binance allows is open, where it
        /// is how long a session still counts after it closes.
        ///
        /// A refused attempt is not charged, with one exception. A WebSocket upgrade and a
        /// position-mode recovery control are charged before they connect, and checked again
        /// just before their first byte. One refused there keeps its charge, and this wait
        /// allows for it.
        retry_after: Duration,
    },
    /// Venue timing was unusable or an IP ban supplied none.
    /// No expiry is invented: shared owners refuse sends until the caller resolves
    /// the timing uncertainty. Automatic recovery clears only the evidence it
    /// observed through [`crate::HoldControl::release_if_current`]. Explicit release
    /// clears all unknown timing while a known `Retry-After` still holds.
    #[error("shared IP rate timing is unknown")]
    CooldownTimingUnknown,
    /// Admission was refused because receipt time or retry timing still needed a
    /// valid clock reading. No unknown venue hold was active at this refusal.
    #[error("shared IP pool is held for unavailable receipt timing")]
    ReceiptClockHold,
    /// An unsent command expired.
    #[error("deadline expired before sending {0}")]
    Expired(&'static str),
    /// An unsent command was refused before any byte reached the socket. The
    /// reason is a local lifecycle or admission refusal, not a venue verdict.
    #[error("{operation} was not sent: {reason}")]
    NotSent {
        /// Caller-supplied reconciliation identities of the refused command.
        client_order_ids: BTreeMap<String, String>,
        /// Operation identity that never reached the venue.
        operation: &'static str,
        /// Static safe diagnostic.
        reason: &'static str,
    },
    /// Venue response, including ambiguous mutations.
    #[error("venue response: {0:?}")]
    Venue(Box<VenueFailure>),
    /// Transport, response-body, or payload decoding failed, or a reply read in full
    /// does not hold the item the caller asked for.
    ///
    /// The message names only the operation and outcome. Check `failure` before
    /// repeating a read: [`TransportFailure::SymbolNotListed`] is the venue's answer.
    #[error("{operation} failed with {outcome:?}")]
    Transport {
        /// Caller-supplied order identities retained after uncertain sends.
        client_order_ids: BTreeMap<String, String>,
        /// Operation identity.
        operation: &'static str,
        /// The strongest outcome supported by the evidence.
        outcome: Outcome,
        /// Safe category, when known: an HTTP, upgrade, rate evidence or decoding
        /// failure, or a complete reply without the requested item.
        /// WebSocket frame transport failures carry `None`; upgrade failures always
        /// carry a category and retain any HTTP evidence received.
        failure: Option<TransportFailure>,
        /// The field at fault and the type expected there, when `failure` is
        /// [`TransportFailure::JsonDecodeFailed`], [`TransportFailure::BinaryDecodeFailed`]
        /// or [`TransportFailure::ResponseDecodeFailed`]; otherwise `None`.
        malformed: Option<Box<MalformedField>>,
        /// Metadata received before failure, including header counters.
        meta: Option<Box<ResponseMeta>>,
    },
    /// The venue refused a market-stream control message; nothing in it took effect.
    #[error("{operation} refused by the venue with code {code}")]
    ControlRefused {
        /// Control method, such as `SUBSCRIBE`.
        operation: &'static str,
        /// Venue error code, including unknown future codes.
        code: i64,
        /// The venue's own explanation, when it sent one.
        message: Option<VenueMessage>,
    },
    /// Correlation ID reused in a socket generation.
    #[error("duplicate WebSocket request ID")]
    DuplicateRequestId,
    /// Socket lifecycle has ended.
    #[error("socket is closed")]
    Closed,
    /// Malformed stream data or disproven depth continuity.
    #[error("stream continuity lost: {0}")]
    Gap(&'static str),
    /// A known stream event failed to decode; only safe field evidence is
    /// retained and the failing field's wire value never appears.
    #[error("malformed {kind} event at {field}: expected {expected}")]
    MalformedEvent {
        /// Venue event kind, or the stream kind of a market payload.
        kind: String,
        /// Path of the field that failed to decode, by wire field names, such as
        /// `a.P[0].iw`; `(event)` when no single field is at fault, and `*` for a key
        /// that no model names.
        field: String,
        /// Type the model expected at that path; never a wire value.
        expected: String,
    },
    /// A managed task could not be joined.
    #[error("socket task failed")]
    Task,
}

impl Error {
    pub(crate) fn with_order_ids(mut self, ids: BTreeMap<String, String>) -> Self {
        match &mut self {
            Self::Venue(v) => v.client_order_ids = ids,
            Self::Transport {
                client_order_ids, ..
            }
            | Self::NotSent {
                client_order_ids, ..
            } => *client_order_ids = ids,
            _ => (),
        }
        self
    }
    /// The execution outcome, where this error belongs to an operation.
    #[must_use]
    pub fn outcome(&self) -> Option<Outcome> {
        match self {
            Self::Venue(e) => Some(e.outcome),
            Self::Transport { outcome, .. } => Some(*outcome),
            Self::ControlRefused { .. } => Some(Outcome::Rejected),
            Self::Gap(_)
            | Self::MalformedEvent { .. }
            | Self::BinaryDecode { .. }
            | Self::FixDecode { .. }
            | Self::FixSequence { .. }
            | Self::Task
            | Self::Closed => None,
            Self::Validation(_)
            | Self::FixField { .. }
            | Self::Configuration(_)
            | Self::Signing
            | Self::CredentialsRequired
            | Self::Admission { .. }
            | Self::CooldownTimingUnknown
            | Self::ReceiptClockHold
            | Self::Expired(_)
            | Self::NotSent { .. }
            | Self::DuplicateRequestId => Some(Outcome::NotSent),
        }
    }
}

/// Whether an HTTP status can carry the venue's verdict on the request, in any product.
///
/// A reply of `500` or above is the venue's own failure and states nothing about the
/// request. A `408` states nothing either. The
/// [USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/general-info)
/// and [COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/general-info)
/// general-info pages document it as a timeout while waiting for the venue's backend
/// server. Every other product's page leaves it out, so nothing there proves a refusal.
pub(crate) fn refusal_status(status: u16) -> bool {
    status < 500 && status != 408
}

/// Whether a venue answer carries one of `codes`, the refusals a product's own pages
/// document, under a status that can carry a verdict on the request.
pub(crate) fn documented_refusal(status: u16, value: &serde_json::Value, codes: &[i64]) -> bool {
    refusal_status(status)
        && value
            .get("code")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|code| codes.contains(&code))
}

/// Whether a `503` carries one of the two messages that the Options and Portfolio Margin
/// general-info pages document as a failed operation. Those pages document the sibling
/// "Unknown error, please check your request or try again later." as execution unknown.
///
/// - <https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info>
/// - <https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info>
pub(crate) fn documented_503_failure(status: u16, value: &serde_json::Value) -> bool {
    status == 503
        && matches!(
            value.get("msg").and_then(serde_json::Value::as_str),
            Some(
                "Service Unavailable."
                    | "Internal error; unable to process your request. Please try again."
            )
        )
}

pub(crate) fn failure_for(
    op: super::Operation,
    status: u16,
    value: &serde_json::Value,
    rates: RateEvidence,
) -> Error {
    let mut error = failure_classified(
        op.name,
        op.mutation,
        status,
        value,
        rates,
        (op.definitive)(status, value),
    );
    if let Some(parse) = op.partial
        && let Some(partial) = parse(status, value)
        && let Error::Venue(venue) = &mut error
    {
        venue.outcome = partial.outcome;
        venue.partial = Some(Box::new(partial));
    }
    error
}
fn failure_classified(
    operation: &'static str,
    mutation: bool,
    status: u16,
    value: &serde_json::Value,
    rates: RateEvidence,
    definitive: bool,
) -> Error {
    let code = value.get("code").and_then(serde_json::Value::as_i64);
    let message = value
        .get("msg")
        .or_else(|| value.get("message"))
        .and_then(serde_json::Value::as_str)
        .map(VenueMessage::new);
    let mut text_truncated = message.as_ref().is_some_and(VenueMessage::is_truncated);
    let mut kept_text = |field: &str| {
        let (text, truncated) =
            super::venue_message::retained(value.get(field).and_then(serde_json::Value::as_str)?);
        text_truncated |= truncated;
        Some(super::SensitiveString::new(text))
    };
    let text_code = kept_text("code");
    let service_status = kept_text("status");
    let outcome = if !mutation {
        Outcome::ReadFailed
    } else if definitive {
        Outcome::Rejected
    } else {
        Outcome::Unknown
    };
    Error::Venue(Box::new(VenueFailure {
        client_order_ids: BTreeMap::new(),
        status,
        operation,
        code,
        text_code,
        service_status,
        service_success: value.get("success").and_then(serde_json::Value::as_bool),
        message,
        text_truncated,
        outcome,
        rates,
        partial: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn venue_message_uses_existing_msg_precedence_and_retains_only_strings() {
        for (value, expected) in [
            (
                json!({"code":-1021,"msg":"first","message":"second"}),
                Some("first"),
            ),
            (json!({"code":-1021,"message":"fallback"}), Some("fallback")),
            (json!({"code":-1021,"msg":""}), Some("")),
            (json!({"code":-1021}), None),
            (json!({"code":-1021,"msg":null}), None),
            (json!({"code":-1021,"msg":7,"message":"ignored"}), None),
        ] {
            let Error::Venue(failure) = failure_classified(
                "new_order",
                true,
                400,
                &value,
                RateEvidence::default(),
                true,
            ) else {
                panic!("missing venue failure")
            };
            assert_eq!(
                failure
                    .message
                    .as_ref()
                    .map(VenueMessage::expose_sensitive_text),
                expected
            );
            assert_eq!(failure.code, Some(-1021));
            assert_eq!(failure.outcome, Outcome::Rejected);
            assert!(!failure.text_truncated);
        }
    }

    #[test]
    fn any_cut_text_marks_the_failure() {
        let long = "s".repeat(5000);
        for (value, lengths) in [
            (json!({"code":long,"status":"F","msg":"m"}), (4096, 1, 1)),
            (json!({"code":"1","status":long,"msg":"m"}), (1, 4096, 1)),
            (json!({"code":"1","status":"F","msg":long}), (1, 1, 4096)),
        ] {
            let error = failure_classified(
                "new_order",
                true,
                200,
                &value,
                RateEvidence::default(),
                false,
            );
            assert!(!format!("{error:?}").contains("ssss"));
            let Error::Venue(failure) = error else {
                panic!("missing venue failure")
            };
            assert!(failure.text_truncated);
            let message = failure.message.unwrap();
            assert_eq!(message.is_truncated(), lengths.2 == 4096);
            assert_eq!(
                (
                    failure.text_code.unwrap().as_str().len(),
                    failure.service_status.unwrap().as_str().len(),
                    message.expose_sensitive_text().len(),
                ),
                lengths
            );
        }
    }
}
