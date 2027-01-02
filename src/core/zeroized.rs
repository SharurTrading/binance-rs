// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Buffers that can hold a listen key, a listen token, an API key or a signature, cleared from
//! memory on drop.

use hyper::body::Bytes;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io,
    ops::{Deref, DerefMut},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// JSON whose strings are zeroized on drop, wherever that happens: in a queue nobody read,
/// in an answer its caller stopped waiting for, or after an error.
///
/// Decoding borrows it, so a string that no model took is cleared with the rest.
pub(crate) type Zeroized<T> = Zeroizing<Json<T>>;

/// JSON whose strings can be zeroized. Object names and numbers are left as they are.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Json<T>(T);

impl<T> Deref for Json<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T> DerefMut for Json<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}
impl Zeroize for Json<Value> {
    fn zeroize(&mut self) {
        wipe(&mut self.0);
    }
}
impl Zeroize for Json<BTreeMap<String, Value>> {
    fn zeroize(&mut self) {
        self.0.values_mut().for_each(wipe);
    }
}

fn wipe(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(entries) => entries.iter_mut().for_each(wipe),
        Value::Object(entries) => entries.values_mut().for_each(wipe),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Zeroize `json` when it drops.
pub(crate) fn zeroized<T>(json: T) -> Zeroized<T>
where
    Json<T>: Zeroize,
{
    Zeroizing::new(Json(json))
}

/// The JSON text of `value`, zeroized on drop.
pub(crate) fn json_text(value: &impl Serialize) -> serde_json::Result<Zeroizing<Vec<u8>>> {
    written(0, |out| serde_json::to_writer(out, value))
}

/// What `write` writes, in one buffer with room for `spare` more bytes, zeroized on drop.
///
/// `write` runs twice. The first run only measures: text that outgrew its buffer would leave an
/// uncleared copy behind.
pub(crate) fn written<E>(
    spare: usize,
    write: impl Fn(&mut dyn io::Write) -> Result<(), E>,
) -> Result<Zeroizing<Vec<u8>>, E> {
    let mut size = Size(0);
    write(&mut size)?;
    let mut text = Zeroizing::new(Vec::with_capacity(size.0.saturating_add(spare)));
    write(&mut *text)?;
    Ok(text)
}

/// Append `part` to `text`, and return the buffer `text` outgrew for the caller to drop.
///
/// A `Vec` that grows by itself frees its old buffer with a copy of the text in it.
pub(crate) fn append(text: &mut Zeroizing<Vec<u8>>, part: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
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

/// The bytes of `text`, which is zeroized when the last handle to them drops.
pub(crate) fn zeroized_bytes(text: impl AsRef<[u8]> + ZeroizeOnDrop + Send + 'static) -> Bytes {
    Bytes::from_owner(text)
}

/// Counts the bytes written to it.
struct Size(usize);
impl io::Write for Size {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Compiles only for a value that is zeroized when it drops. The crate forbids unsafe code, so
/// no test can read freed memory; tests pair this with a call to `zeroize`.
#[cfg(test)]
pub(crate) fn assert_zeroized_on_drop(_: &impl ZeroizeOnDrop) {}

/// Passes for the bytes of [`zeroized_bytes`]: those an owner keeps are never unique, while a
/// copy made on the way is.
#[cfg(test)]
pub(crate) fn assert_zeroized_bytes(bytes: &Bytes) {
    assert!(!bytes.is_unique(), "copied out of the zeroizing buffer");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TEXT: &[u8] = b"synthetic-secret-text";

    #[test]
    fn zeroizing_json_clears_every_string_in_it() {
        let mut value = zeroized(json!({
            "listenKey": "synthetic-listen-key",
            "nested": [{"token": "synthetic-token", "count": 7}, "synthetic-text", null, true],
        }));
        assert_zeroized_on_drop(&value);
        value.zeroize();
        assert_eq!(
            **value,
            json!({"listenKey": "", "nested": [{"token": "", "count": 7}, "", null, true]})
        );
    }

    #[test]
    fn json_text_is_written_without_moving() -> serde_json::Result<()> {
        // Longer than the 128 bytes `serde_json::to_string` starts with, and escaped.
        for key in ["k".repeat(400), "\"\n\u{1}".repeat(90)] {
            let value = json!({"id": "one", "params": {"listenToken": key}});
            let text = json_text(&value)?;
            assert_zeroized_on_drop(&text);
            assert_eq!(text.as_slice(), serde_json::to_vec(&value)?);
            assert_eq!(text.capacity(), text.len());
        }
        Ok(())
    }

    /// A buffer that grew in place would be freed with the reply still in it, which no test can
    /// read. Here each buffer either stays or comes back, whole, to be cleared as it drops.
    #[test]
    fn grown_text_hands_over_every_buffer_it_outgrows() {
        let mut text = Zeroizing::new(Vec::new());
        let mut moves = 0;
        for part in TEXT.chunks(3).cycle().take(200) {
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
            let mut text = Zeroizing::new(TEXT.to_vec());
            assert!(make_room(&mut text, more).is_some(), "{more}");
            assert_eq!(*text, TEXT);
            assert!(text.capacity() - text.len() >= more, "{more}");
        }
    }
}
