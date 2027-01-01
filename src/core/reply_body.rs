// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reads one HTTP reply body, bounding what an unsuccessful reply can make the client keep
//! and clearing what an account's reply leaves in memory.

use super::{Security, TransportFailure};
use http_body_util::BodyExt as _;
use hyper::body::{Body, Bytes};
use std::ops::Deref;
use zeroize::Zeroize as _;

/// The most body bytes read into memory from a reply whose status is outside `2xx`.
///
/// Binance publishes no maximum. Its error envelopes are a few hundred bytes, but a partly
/// successful Spot cancel/replace answers `409` with the new order's own response. In the
/// `FULL` format, the default for `MARKET` and `LIMIT`, an order response has one row per
/// fill (<https://developers.binance.com/en/docs/products/spot/rest-api>). The page's `409`
/// example shows no fills, so this allows for them without claiming they were observed: a
/// row is about 120 bytes, which leaves room for more than eight thousand.
const UNSUCCESSFUL_LIMIT: usize = 1024 * 1024;

/// One complete reply body.
///
/// Unless the operation is public, its reply can issue a listen key or token, and the bytes
/// are zeroized on drop where nothing else holds them. A buffer this client joined always is.
/// A part as it arrived is a slice of hyper's read buffer, which the connection shares until
/// a later read of its own asks for a new one (hyper 1.13.1, `src/proto/h1/io.rs`,
/// `read_mem` and `poll_read_from_io`). Nothing tells this client when that has happened, so
/// a part dropped earlier is left as it is.
pub(super) struct ReplyBody {
    bytes: Bytes,
    security: Security,
}

impl Deref for ReplyBody {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for ReplyBody {
    fn drop(&mut self) {
        if self.security != Security::Public {
            drop(cleared(std::mem::take(&mut self.bytes)));
        }
    }
}

/// The zeroized buffer behind `bytes`, or `None` when something else holds it too.
fn cleared(bytes: Bytes) -> Option<impl AsRef<[u8]>> {
    let mut buffer = bytes.try_into_mut().ok()?;
    buffer.as_mut().zeroize();
    Some(buffer)
}

/// Read `body` to its end, or refuse it once an unsuccessful reply passes the bound.
///
/// A refused body is dropped whole: no prefix of it is decoded, so it can never be read as
/// a documented refusal. Hyper then closes the connection unless one further read finishes
/// the body, so unread bytes never answer a later request.
pub(super) async fn read<B>(
    body: B,
    status: u16,
    security: Security,
) -> Result<ReplyBody, TransportFailure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    if (200..300).contains(&status) {
        return read_whole(body, security).await;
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
    Ok(ReplyBody {
        bytes: kept.into(),
        security,
    })
}

/// Read `body` to its end, joining its parts in one buffer when there are several.
async fn read_whole<B>(body: B, security: Security) -> Result<ReplyBody, TransportFailure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let mut body = std::pin::pin!(body);
    let mut parts = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(bytes) = frame.map_err(read_failure)?.into_data() {
            parts.push(ReplyBody { bytes, security });
        }
    }
    if parts.len() == 1
        && let Some(whole) = parts.pop()
    {
        return Ok(whole);
    }
    // Sized first: a buffer that grew would leave copies of the reply behind.
    let size = parts
        .iter()
        .fold(0_usize, |size, part| size.saturating_add(part.len()));
    let mut joined = Vec::with_capacity(size);
    for part in parts {
        joined.extend_from_slice(&part);
    }
    Ok(ReplyBody {
        bytes: joined.into(),
        security,
    })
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "synthetic in-memory bodies")]

    use super::*;

    const REPLY: &str = r#"{"listenKey":"synthetic"}"#;

    /// Read `REPLY` cut into `parts`, each a slice of one buffer, as hyper delivers them.
    /// Also returns the connection's own handle to that buffer.
    async fn received(parts: usize) -> (Bytes, ReplyBody) {
        let connection = Bytes::from(REPLY.to_owned());
        let size = REPLY.len().div_ceil(parts);
        let frames = (0..parts).map(|part| {
            let end = (size * (part + 1)).min(REPLY.len());
            let bytes = connection.slice(size * part..end);
            Ok::<_, std::io::Error>(hyper::body::Frame::data(bytes))
        });
        let frames = futures_util::stream::iter(frames.collect::<Vec<_>>());
        let body = http_body_util::StreamBody::new(frames);
        let body = read(body, 200, Security::Key).await.unwrap();
        assert_eq!(&*body, REPLY.as_bytes());
        (connection, body)
    }

    #[tokio::test]
    async fn joined_parts_are_cleared_while_the_connection_lives() {
        let (_connection, mut body) = received(3).await;
        let buffer = cleared(std::mem::take(&mut body.bytes)).unwrap();
        assert_eq!(buffer.as_ref(), [0; REPLY.len()]);
    }

    #[tokio::test]
    async fn a_single_part_is_cleared_only_once_the_connection_lets_go() {
        let (connection, mut body) = received(1).await;
        assert!(cleared(std::mem::take(&mut body.bytes)).is_none());
        assert_eq!(connection, REPLY, "the connection's buffer is not touched");

        let (connection, mut body) = received(1).await;
        drop(connection);
        let buffer = cleared(std::mem::take(&mut body.bytes)).unwrap();
        assert_eq!(buffer.as_ref(), [0; REPLY.len()]);
    }

    #[tokio::test]
    async fn a_reply_without_a_body_reads_as_empty() {
        let body = http_body_util::Empty::<Bytes>::new();
        let body = read(body, 200, Security::Key).await.unwrap();
        assert!(body.is_empty());
    }
}
