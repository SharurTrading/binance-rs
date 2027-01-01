// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reads one HTTP reply body, bounding what an unsuccessful reply can make the client keep.

use super::TransportFailure;
use http_body_util::BodyExt as _;
use hyper::body::{Body, Bytes};

/// The most body bytes read into memory from a reply whose status is outside `2xx`.
///
/// Binance publishes no maximum. Its error envelopes are a few hundred bytes, but a partly
/// successful Spot cancel/replace answers `409` with the new order's own response. In the
/// `FULL` format, the default for `MARKET` and `LIMIT`, an order response has one row per
/// fill (<https://developers.binance.com/en/docs/products/spot/rest-api>). The page's `409`
/// example shows no fills, so this allows for them without claiming they were observed: a
/// row is about 120 bytes, which leaves room for more than eight thousand.
const UNSUCCESSFUL_LIMIT: usize = 1024 * 1024;

/// Read `body` to its end, or refuse it once an unsuccessful reply passes the bound.
///
/// A refused body is dropped whole: no prefix of it is decoded, so it can never be read as
/// a documented refusal. Hyper then closes the connection unless one further read finishes
/// the body, so unread bytes never answer a later request.
pub(super) async fn read<B>(body: B, status: u16) -> Result<Bytes, TransportFailure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    if (200..300).contains(&status) {
        return body
            .collect()
            .await
            .map(http_body_util::Collected::to_bytes)
            .map_err(read_failure);
    }
    // A declared length settles it before any of the body is read.
    if usize::try_from(body.size_hint().lower()).map_or(true, |size| size > UNSUCCESSFUL_LIMIT) {
        return Err(TransportFailure::ResponseBodyTooLarge);
    }
    let mut body = std::pin::pin!(body);
    // Copied rather than kept as frames: a sender choosing tiny chunks would otherwise make
    // each byte cost a whole frame.
    let mut kept = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.map_err(read_failure)?.into_data() else {
            continue; // Trailers, which hyper bounds itself.
        };
        if data.len() > UNSUCCESSFUL_LIMIT.saturating_sub(kept.len()) {
            return Err(TransportFailure::ResponseBodyTooLarge);
        }
        kept.extend_from_slice(&data);
    }
    Ok(kept.into())
}

fn read_failure(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> TransportFailure {
    if error
        .into()
        .downcast_ref::<reqwest::Error>()
        .is_some_and(reqwest::Error::is_timeout)
    {
        TransportFailure::ResponseBodyTimeout
    } else {
        TransportFailure::ResponseBodyFailed
    }
}
