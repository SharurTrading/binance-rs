// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! WebSocket API replies in SBE, and what is left of one whose result does not decode.
//!
//! A `WebSocketResponse` states the status, rate limits and request ID ahead of the result,
//! so these still answer the request when the result is damaged. Only the deprecation flag
//! stands before the status, and it is passed over. A rate refusal thus still holds the pool
//! when nothing but its status decodes.

use super::schema::{RESPONSE, Schema, api_schema, decode_value, open};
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
        Ok(mut value) => Ok(BinaryPayload::Json(value.take())),
        Err(error @ Error::BinaryDecode { .. }) => match envelope(bytes, schema) {
            Some(envelope) => Ok(BinaryPayload::Unread { envelope, error }),
            None => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// The JSON form of what an undecodable reply states ahead of its result: `status`, then
/// `rateLimits` and `id` as far as they decode. What decides more than this one request
/// stands under `error`: the retry timing of a rate refusal, and the code of a `401`.
fn envelope(bytes: &[u8], schema: &Schema) -> Option<Value> {
    let (_, _, node) = open(bytes, schema, Vec::new()).ok()?;
    if node.name != RESPONSE {
        return None;
    }
    // The deprecation flag says nothing about the request, so an unreadable one hides nothing.
    let [deprecated, stated @ .., _result] = node.children.as_slice() else {
        return None;
    };
    let flag = schema.size(deprecated.attr("type")?).ok()?;
    let (mut envelope, rest) = (1..=stated.len())
        .rev()
        .filter_map(|known| stated.get(..known))
        .find_map(|known| {
            let (mut reader, block, _) = open(bytes, schema, Vec::new()).ok()?;
            reader.skip(flag).ok()?;
            let block = block.checked_sub(flag)?;
            let mut read = reader.body(known, block, &mut Vec::new(), false).ok()?;
            // The result follows the whole envelope and nothing less.
            let whole = known.len() == stated.len();
            Some((read.take(), whole.then(|| reader.rest())))
        })?;
    // The result follows its length, which a damaged reply need not honour.
    let error = || stated_error(rest?.get(size_of::<u32>()..)?, schema);
    let error = match envelope.get("status").and_then(Value::as_u64)? {
        // https://developers.binance.com/en/docs/products/spot/web-socket-api says that replies
        // of both statuses include a `retryAfter`, but its example of a 429 to a cancel-replace
        // (code -1015) has none. Whether one that was not read was there is thus unknown. The
        // client cannot rule it out, so it puts text there: timing it cannot use, which holds
        // the pool.
        418 | 429 => error().or_else(|| Some(json!({"retryAfter": "not read"}))),
        // No request to settle, and no refusal to apply.
        _ if rest.is_none() => return None,
        // The code tells a revoked session from one refused request.
        401 => error(),
        _ => None,
    };
    if let Some(error) = error {
        envelope.as_object_mut()?.insert("error".into(), error);
    }
    Some(envelope)
}

/// The fixed block of an `ErrorResponse`, which states the code and the retry timing ahead of
/// the error's texts.
fn stated_error(bytes: &[u8], schema: &Schema) -> Option<Value> {
    let (mut reader, block, node) = open(bytes, schema, Vec::new()).ok()?;
    if node.name != "ErrorResponse" {
        return None;
    }
    let texts = node.children.iter().position(|n| n.kind != "field")?;
    let fixed = node.children.get(..texts)?;
    let mut error = reader.body(fixed, block, &mut Vec::new(), false).ok()?;
    Some(error.take())
}
