// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! WebSocket API replies in SBE, and what is left of one whose result does not decode.
//!
//! A `WebSocketResponse` states the status, rate limits and request ID ahead of the result,
//! so these still answer the request when the result is damaged.

use super::schema::{RESPONSE, Schema, api_schema, decode_value, open};
use crate::{Error, core::socket::BinaryPayload};
use serde_json::{Value, json};

/// Decode one message of a WebSocket API connection.
///
/// # Errors
/// Returns [`Error::BinaryDecode`] when not even a reply's envelope decodes.
pub(crate) fn decode(bytes: &[u8]) -> Result<BinaryPayload, Error> {
    let schema = api_schema()?;
    match decode_value(bytes, schema, false) {
        Ok(value) => Ok(BinaryPayload::Json(value)),
        Err(error @ Error::BinaryDecode { .. }) => match envelope(bytes, schema) {
            Some(envelope) => Ok(BinaryPayload::Unread { envelope, error }),
            None => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// The JSON form of an undecodable reply without its result: `id`, `status` and
/// `rateLimits`, with the retry timing of an error under `error`.
fn envelope(bytes: &[u8], schema: &Schema) -> Option<Value> {
    let (mut reader, block, node) = open(bytes, schema, Vec::new()).ok()?;
    if node.name != RESPONSE {
        return None;
    }
    let (_result, stated) = node.children.split_last()?;
    let mut envelope = reader.body(stated, block, &mut Vec::new(), false).ok()?;
    if let 418 | 429 = envelope.get("status").and_then(Value::as_u64)? {
        // The result follows its length, which a damaged reply need not honour.
        let error = reader.rest().get(size_of::<u32>()..).unwrap_or_default();
        // https://developers.binance.com/en/docs/products/spot/web-socket-api documents a
        // `retryAfter` in every reply of both statuses. One that was not read is not absent:
        // text in its place is timing that the client cannot use, which holds the pool.
        let retry_after = retry_after(error, schema).unwrap_or_else(|| "not read".into());
        envelope
            .as_object_mut()?
            .insert("error".into(), json!({"retryAfter": retry_after}));
    }
    Some(envelope)
}

/// The retry timing of an `ErrorResponse`, which stands in the fixed block ahead of its texts.
fn retry_after(bytes: &[u8], schema: &Schema) -> Option<Value> {
    let (mut reader, block, node) = open(bytes, schema, Vec::new()).ok()?;
    if node.name != "ErrorResponse" {
        return None;
    }
    let fixed = node.children.iter().position(|n| n.kind != "field")?;
    let (fixed, _) = node.children.split_at_checked(fixed)?;
    let mut error = reader.body(fixed, block, &mut Vec::new(), false).ok()?;
    error.get_mut("retryAfter").map(Value::take)
}
