// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reads one HTTP reply body, bounding what an unsuccessful reply can make the client keep
//! and clearing what an account's reply leaves in memory.

use super::{Security, TransportFailure};
use http_body_util::BodyExt as _;
use hyper::body::{Body, Bytes};
use std::ops::Deref;
use zeroize::{Zeroize, Zeroizing};

/// The most body bytes read into memory from a reply whose status is outside `2xx`.
///
/// Binance publishes no maximum. Its error envelopes are a few hundred bytes, but a partly
/// successful Spot cancel/replace answers `409` with the new order's own response. In the
/// `FULL` format, the default for `MARKET` and `LIMIT`, an order response has one row per
/// fill (<https://developers.binance.com/en/docs/products/spot/rest-api>). The page's `409`
/// example shows no fills, so this allows for them without claiming they were observed: a
/// row is about 120 bytes, which leaves room for more than eight thousand.
const UNSUCCESSFUL_LIMIT: usize = 1024 * 1024;

/// One complete reply body, or one part of it, zeroized on drop where nothing else holds it.
pub(super) type ReplyBody = Zeroizing<Received>;

/// Reply bytes as they arrived.
///
/// Unless the operation is public, its reply can issue a listen key or token. Each part of it
/// is a slice of hyper's read buffer. The connection shares that buffer until a later read of
/// its own asks for a new one (hyper 1.13.1, `src/proto/h1/io.rs`, `read_mem` and
/// `poll_read_from_io`), and nothing tells this client when that has happened. Clearing the
/// last part clears the whole buffer, unless the connection still holds it.
pub(super) struct Received {
    bytes: Bytes,
    security: Security,
}

impl Deref for Received {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Zeroize for Received {
    fn zeroize(&mut self) {
        if self.security != Security::Public {
            self.bytes = cleared(std::mem::take(&mut self.bytes)).unwrap_or_default();
        }
    }
}

/// The zeroized allocation behind `bytes`, or `None` when something else holds it too.
fn cleared(bytes: Bytes) -> Option<Bytes> {
    let mut buffer = bytes.try_into_mut().ok()?;
    // Other parts of the reply were slices of this allocation and could not be cleared while
    // this one shared it. An emptied handle that asks for one byte more than follows it is
    // moved back to the front; `false` means that it was there already.
    buffer.clear();
    let _ = buffer.try_reclaim(buffer.capacity().saturating_add(1));
    buffer.resize(buffer.capacity(), 0);
    // Written again so that the compiler cannot drop a write nothing reads.
    buffer.as_mut().zeroize();
    Some(buffer.freeze())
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
    // each byte cost a whole frame. An unsuccessful reply issues no key, so what this buffer
    // outgrows is not cleared.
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
    Ok(Zeroizing::new(Received {
        bytes: kept.into(),
        security,
    }))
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
            parts.push(Zeroizing::new(Received { bytes, security }));
        }
    }
    if parts.len() == 1
        && let Some(whole) = parts.pop()
    {
        return Ok(whole);
    }
    Ok(Zeroizing::new(Received {
        bytes: join(parts).into(),
        security,
    }))
}

/// Copy `parts` into one buffer, clearing each once it is copied.
fn join(parts: Vec<ReplyBody>) -> Vec<u8> {
    // Sized first: a buffer that grew would leave copies of the reply behind.
    let size = parts
        .iter()
        .fold(0_usize, |size, part| size.saturating_add(part.len()));
    let mut joined = Vec::with_capacity(size);
    for part in parts {
        joined.extend_from_slice(&part);
    }
    joined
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
    use crate::core::zeroized::assert_zeroized_on_drop;

    const HEAD: &str = "HTTP/1.1 200 OK\r\n\r\n";
    const REPLY: &str = r#"{"listenKey":"synthetic"}"#;

    /// `REPLY` cut into `count` slices of one buffer, as hyper delivers it, and the
    /// connection's own handle to that buffer, which also held the response head.
    fn slices(count: usize) -> (Bytes, Vec<Bytes>) {
        let mut buffer = Bytes::from([HEAD, REPLY].concat()).try_into_mut().unwrap();
        drop(buffer.split_to(HEAD.len()).freeze());
        let size = REPLY.len().div_ceil(count);
        let parts = (0..count).map(|_| {
            let end = size.min(buffer.len());
            buffer.split_to(end).freeze()
        });
        let parts = parts.collect();
        (buffer.freeze(), parts)
    }

    async fn read_reply(parts: Vec<Bytes>) -> ReplyBody {
        let frames = parts
            .into_iter()
            .map(|part| Ok::<_, std::io::Error>(hyper::body::Frame::data(part)));
        let body = http_body_util::StreamBody::new(futures_util::stream::iter(frames));
        let body = read(body, 200, Security::Key).await.unwrap();
        assert_eq!(&**body, REPLY.as_bytes());
        body
    }

    #[tokio::test]
    async fn a_reply_is_cleared_when_it_drops() {
        for count in [1, 3] {
            let (connection, parts) = slices(count);
            drop(connection);
            let mut body = read_reply(parts).await;
            assert_zeroized_on_drop(&body);
            body.zeroize();
            assert!(body.len() >= REPLY.len(), "{count}");
            assert!(body.iter().all(|byte| *byte == 0), "{count}");
        }
    }

    /// Whichever part drops last has the whole buffer to itself, with what every other part
    /// left in it.
    #[test]
    fn the_last_part_clears_the_whole_read_buffer() {
        for last in 0..3 {
            let (connection, mut parts) = slices(3);
            drop(connection);
            let bytes = parts.remove(last);
            drop(parts);
            let mut part = Received {
                bytes,
                security: Security::Key,
            };
            part.zeroize();
            assert_eq!(&*part, [0; HEAD.len() + REPLY.len()], "{last}");
        }
    }

    #[tokio::test]
    async fn a_buffer_the_connection_still_holds_is_not_touched() {
        let (connection, parts) = slices(1);
        let held = parts[0].clone();
        drop(connection);
        let mut body = read_reply(parts).await;
        body.zeroize();
        assert!(body.is_empty());
        assert_eq!(held, REPLY);
    }

    #[test]
    fn parts_are_joined_without_moving() {
        let (_connection, parts) = slices(3);
        let parts = parts.into_iter().map(|bytes| {
            Zeroizing::new(Received {
                bytes,
                security: Security::Key,
            })
        });
        let joined = join(parts.collect());
        assert_eq!(joined, REPLY.as_bytes());
        assert_eq!(joined.capacity(), joined.len());
    }

    #[test]
    fn a_public_reply_is_not_cleared() {
        let mut part = Received {
            bytes: Bytes::from(REPLY),
            security: Security::Public,
        };
        part.zeroize();
        assert_eq!(&*part, REPLY.as_bytes());
    }

    #[tokio::test]
    async fn a_reply_without_a_body_reads_as_empty() {
        let body = http_body_util::Empty::<Bytes>::new();
        let body = read(body, 200, Security::Key).await.unwrap();
        assert!(body.is_empty());
    }
}
