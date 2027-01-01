// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reads one HTTP reply body, bounding what an unsuccessful reply can make the client keep
//! and clearing what the reply leaves in memory.

use super::TransportFailure;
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
/// A reply can issue a listen key or token, and no caller has to say so: they are all cleared.
/// Each part of one is a slice of hyper's read buffer. The connection shares that buffer until
/// a later read of its own asks for a new one (hyper 1.13.1, `src/proto/h1/io.rs`, `read_mem`
/// and `poll_read_from_io`), and nothing tells this client when that has happened. Clearing
/// the last part clears the whole buffer, unless the connection still holds it.
pub(super) struct Received(Bytes);

impl Deref for Received {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl Zeroize for Received {
    fn zeroize(&mut self) {
        self.0 = cleared(std::mem::take(&mut self.0)).unwrap_or_default();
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
pub(super) async fn read<B>(body: B, status: u16) -> Result<ReplyBody, TransportFailure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    if (200..300).contains(&status) {
        return read_whole(body).await;
    }
    // A declared length settles it before any of the body is read.
    if usize::try_from(body.size_hint().lower()).map_or(true, |size| size > UNSUCCESSFUL_LIMIT) {
        return Err(TransportFailure::ResponseBodyTooLarge);
    }
    let mut body = std::pin::pin!(body);
    let mut kept = Kept::default();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.map_err(read_failure)?.into_data() else {
            continue; // Trailers, which hyper bounds itself.
        };
        let part = Zeroizing::new(Received(data));
        if part.len() > UNSUCCESSFUL_LIMIT.saturating_sub(kept.len()) {
            return Err(TransportFailure::ResponseBodyTooLarge);
        }
        kept.push(part);
    }
    Ok(kept.finish())
}

/// An unsuccessful reply as it arrives.
///
/// Its text can repeat a listen key sent to the venue, so it is cleared like any other reply.
/// Only the latest part is held: a part can hold a whole read buffer however few bytes it has,
/// so a sender choosing tiny chunks would otherwise make each byte cost a buffer.
#[derive(Default)]
struct Kept {
    /// The bytes of every part before the last.
    earlier: Zeroizing<Vec<u8>>,
    last: Option<ReplyBody>,
}

impl Kept {
    fn len(&self) -> usize {
        let last = self.last.as_ref().map_or(0, |part| part.len());
        self.earlier.len().saturating_add(last)
    }

    /// Hold `part`, then copy and release the one before it.
    ///
    /// The connection reads into one buffer at a time. By now it has left the earlier part's
    /// buffer, which is then cleared, or `part` is a slice of that buffer and clears it later.
    fn push(&mut self, part: ReplyBody) {
        if let Some(earlier) = self.last.replace(part) {
            drop(append(&mut self.earlier, &earlier));
        }
    }

    /// The whole reply. One that came in one part is not copied.
    fn finish(mut self) -> ReplyBody {
        if let Some(last) = self.last.take() {
            if self.earlier.is_empty() {
                return last;
            }
            drop(append(&mut self.earlier, &last));
        }
        Zeroizing::new(Received(std::mem::take(&mut *self.earlier).into()))
    }
}

/// Append `part` to `text`, and return the buffer `text` outgrew for the caller to drop.
///
/// A `Vec` that grows by itself frees its old buffer with a copy of the reply in it.
fn append(text: &mut Zeroizing<Vec<u8>>, part: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let outgrown = make_room(text, part.len());
    text.extend_from_slice(part);
    outgrown
}

/// Move `text` to a larger buffer if `more` bytes do not fit, and return the one it left.
fn make_room(text: &mut Zeroizing<Vec<u8>>, more: usize) -> Option<Zeroizing<Vec<u8>>> {
    let size = text.len().saturating_add(more);
    if size <= text.capacity() {
        return None;
    }
    let capacity = size.max(text.capacity().saturating_mul(2));
    let mut larger = Zeroizing::new(Vec::with_capacity(capacity));
    larger.extend_from_slice(text);
    Some(std::mem::replace(text, larger))
}

/// Read `body` to its end, joining its parts in one buffer when there are several.
async fn read_whole<B>(body: B) -> Result<ReplyBody, TransportFailure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let mut body = std::pin::pin!(body);
    let mut parts = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(bytes) = frame.map_err(read_failure)?.into_data() {
            parts.push(Zeroizing::new(Received(bytes)));
        }
    }
    if parts.len() == 1
        && let Some(whole) = parts.pop()
    {
        return Ok(whole);
    }
    Ok(Zeroizing::new(Received(join(parts).into())))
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

    async fn read_reply(parts: Vec<Bytes>, status: u16) -> ReplyBody {
        let frames = parts
            .into_iter()
            .map(|part| Ok::<_, std::io::Error>(hyper::body::Frame::data(part)));
        let body = http_body_util::StreamBody::new(futures_util::stream::iter(frames));
        let body = read(body, status).await.unwrap();
        assert_eq!(&**body, REPLY.as_bytes());
        body
    }

    #[tokio::test]
    async fn a_reply_is_cleared_when_it_drops() {
        for (status, count) in [(200, 1), (200, 3), (400, 1), (400, 3)] {
            let (connection, parts) = slices(count);
            drop(connection);
            let mut body = read_reply(parts, status).await;
            assert_zeroized_on_drop(&body);
            body.zeroize();
            // A reply in one part is not copied, so this clears the connection's buffer.
            let least = if count == 1 { HEAD.len() } else { 0 } + REPLY.len();
            assert!(body.len() >= least, "{status} {count}");
            assert!(body.iter().all(|byte| *byte == 0), "{status} {count}");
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
            let mut part = Received(bytes);
            part.zeroize();
            assert_eq!(&*part, [0; HEAD.len() + REPLY.len()], "{last}");
        }
    }

    #[tokio::test]
    async fn a_buffer_the_connection_still_holds_is_not_touched() {
        let (connection, parts) = slices(1);
        let held = parts[0].clone();
        drop(connection);
        let mut body = read_reply(parts, 200).await;
        body.zeroize();
        assert!(body.is_empty());
        assert_eq!(held, REPLY);
    }

    /// Were an earlier part released too soon, nothing could clear the buffer once the
    /// connection leaves it; were one kept too long, the last part could not clear it.
    #[test]
    fn an_unsuccessful_reply_holds_its_read_buffer_through_its_latest_part_alone() {
        let mut kept = Kept::default();
        for _ in 0..2 {
            let (connection, parts) = slices(3);
            for part in parts {
                kept.push(Zeroizing::new(Received(part)));
            }
            drop(connection);
            // What dropping this part does when the next one arrives.
            let mut last = kept.last.take().unwrap();
            last.zeroize();
            assert_eq!(&**last, [0; HEAD.len() + REPLY.len()]);
        }
    }

    #[test]
    fn an_unsuccessful_reply_in_many_parts_is_kept_in_order() {
        let mut kept = Kept::default();
        let sent: Vec<u8> = (0..=255).cycle().take(5_000).collect();
        for part in sent.chunks(7) {
            kept.push(Zeroizing::new(Received(Bytes::copy_from_slice(part))));
        }
        assert_eq!(kept.len(), sent.len());
        assert_zeroized_on_drop(&kept.earlier);
        assert_eq!(&**kept.finish(), sent);
    }

    /// A buffer that grew in place would be freed with the reply still in it, which no test can
    /// read. Here each buffer either stays or comes back, whole, to be cleared as it drops.
    #[test]
    fn a_kept_reply_hands_over_every_buffer_it_outgrows() {
        let mut text = Zeroizing::new(Vec::new());
        let mut moves = 0;
        for part in REPLY.as_bytes().chunks(3).cycle().take(200) {
            let before = text.clone();
            let (address, capacity) = (text.as_ptr(), text.capacity());
            if let Some(outgrown) = append(&mut text, part) {
                assert_zeroized_on_drop(&outgrown);
                assert_eq!((outgrown.as_ptr(), &outgrown), (address, &before));
                moves += 1;
            } else {
                assert_eq!((text.as_ptr(), text.capacity()), (address, capacity));
            }
            assert_eq!(*text, [&before, part].concat());
        }
        assert!(moves > 1);
    }

    /// Otherwise appending would move the text once more, without handing that buffer over.
    #[test]
    fn a_larger_buffer_has_room_for_the_whole_part() {
        for more in [1, 9, 4_000] {
            let mut text = Zeroizing::new(REPLY.as_bytes().to_vec());
            assert!(make_room(&mut text, more).is_some(), "{more}");
            assert_eq!(*text, REPLY.as_bytes());
            assert!(text.capacity() - text.len() >= more, "{more}");
        }
    }

    #[test]
    fn parts_are_joined_without_moving() {
        let (_connection, parts) = slices(3);
        let parts = parts.into_iter().map(Received).map(Zeroizing::new);
        let joined = join(parts.collect());
        assert_eq!(joined, REPLY.as_bytes());
        assert_eq!(joined.capacity(), joined.len());
    }

    #[tokio::test]
    async fn a_reply_without_a_body_reads_as_empty() {
        let body = http_body_util::Empty::<Bytes>::new();
        let body = read(body, 200).await.unwrap();
        assert!(body.is_empty());
    }
}
