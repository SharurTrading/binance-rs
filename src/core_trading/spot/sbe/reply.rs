// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! WebSocket API replies in SBE, and what is left of one whose result does not decode.
//!
//! A `WebSocketResponse` states the status, rate limits and request ID ahead of the result,
//! so these still answer the request when the result is damaged. The status stands first of all,
//! so a rate refusal still holds the pool when nothing after it decodes.

use super::schema::{Node, RESPONSE, Schema, api_schema, decode_value, open};
use crate::{Error, core::socket::BinaryPayload};
use serde_json::{Value, json};

/// Decode one message of a WebSocket API connection.
///
/// # Errors
/// Returns [`Error::BinaryDecode`] when a reply states neither its request nor a rate refusal
/// that can be read.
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

/// The JSON form of what an undecodable reply states ahead of its result: `status`, then
/// `rateLimits` and `id` as far as they decode. The retry timing of a rate refusal stands
/// under `error`.
fn envelope(bytes: &[u8], schema: &Schema) -> Option<Value> {
    let (_, _, node) = open(bytes, schema, Vec::new()).ok()?;
    if node.name != RESPONSE {
        return None;
    }
    let (_result, stated) = node.children.split_last()?;
    let (mut envelope, rest) = (fixed_fields(node)..=stated.len())
        .rev()
        .filter_map(|known| stated.get(..known))
        .find_map(|known| {
            let (mut reader, block, _) = open(bytes, schema, Vec::new()).ok()?;
            let read = reader.body(known, block, &mut Vec::new(), false).ok()?;
            // The result follows the whole envelope and nothing less.
            let whole = known.len() == stated.len();
            Some((read, whole.then(|| reader.rest())))
        })?;
    if let 418 | 429 = envelope.get("status").and_then(Value::as_u64)? {
        // The result follows its length, which a damaged reply need not honour.
        let error = rest.and_then(|rest| rest.get(size_of::<u32>()..));
        // https://developers.binance.com/en/docs/products/spot/web-socket-api says that replies
        // of both statuses include a `retryAfter`, but its example of a 429 to a cancel-replace
        // (code -1015) has none. Whether one that was not read was there is thus unknown. The
        // client cannot rule it out, so it puts text there: timing it cannot use, which holds
        // the pool.
        let retry_after = error
            .and_then(|error| retry_after(error, schema))
            .unwrap_or_else(|| "not read".into());
        envelope
            .as_object_mut()?
            .insert("error".into(), json!({"retryAfter": retry_after}));
    } else if rest.is_none() {
        // No request to settle, and no refusal to apply.
        return None;
    }
    Some(envelope)
}

/// How many fields stand in a message's fixed block, ahead of its groups and texts.
fn fixed_fields(node: &Node) -> usize {
    node.children
        .iter()
        .take_while(|n| n.kind == "field")
        .count()
}

/// The retry timing of an `ErrorResponse`, which stands in the fixed block ahead of its texts.
fn retry_after(bytes: &[u8], schema: &Schema) -> Option<Value> {
    let (mut reader, block, node) = open(bytes, schema, Vec::new()).ok()?;
    if node.name != "ErrorResponse" {
        return None;
    }
    let fixed = node.children.get(..fixed_fields(node))?;
    let mut error = reader.body(fixed, block, &mut Vec::new(), false).ok()?;
    error.get_mut("retryAfter").map(Value::take)
}
