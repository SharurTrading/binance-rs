// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The address one WebSocket upgrade asks for, cleared from memory with its listen key.

use crate::core::{Error, SensitiveString};
use hyper::body::Bytes;
use zeroize::Zeroizing;

/// A socket address whose request text is zeroized on drop.
///
/// A `url::Url` never clears its text, so a listen key is not put into one.
pub(crate) struct SocketUri {
    /// Where to dial: scheme, host and port. Never holds a listen key.
    host: url::Url,
    request: Zeroizing<String>,
}

impl From<url::Url> for SocketUri {
    fn from(host: url::Url) -> Self {
        let request = Zeroizing::new(host.as_str().to_owned());
        Self { host, request }
    }
}

impl SocketUri {
    /// `host` at `path`, then `key` as one path segment, then `suffix`.
    ///
    /// # Errors
    /// Refuses a key that is not a path segment: an empty one, `.` or `..`.
    pub(crate) fn with_key(
        mut host: url::Url,
        path: &str,
        key: &SensitiveString,
        suffix: &str,
    ) -> Result<Self, Error> {
        host.set_path(path);
        host.set_query(None);
        let key = key.as_str();
        // Room for every key byte to be escaped, so the text never moves and leaves a copy.
        let capacity = [key.len(), key.len(), key.len(), suffix.len()]
            .into_iter()
            .fold(host.as_str().len(), usize::saturating_add);
        let mut request = Zeroizing::new(String::with_capacity(capacity));
        request.push_str(host.as_str());
        let start = request.len();
        for byte in key.bytes() {
            push_segment_byte(&mut request, byte);
        }
        if matches!(request.get(start..), None | Some("" | "." | "..")) {
            return Err(Error::Validation("listen key"));
        }
        request.push_str(suffix);
        Ok(Self { host, request })
    }

    /// Where to dial, and the URI to ask for. The URI is made of slices of this text, which
    /// is cleared when the last of them drops.
    pub(crate) fn into_parts(self) -> Result<(url::Url, hyper::Uri), Error> {
        let request = hyper::Uri::from_maybe_shared(Bytes::from_owner(self.request))
            .map_err(|_| Error::Configuration("WebSocket URI"))?;
        Ok((self.host, request))
    }
}

/// Append `byte` as `url` writes it in a path segment of a `ws` or `wss` address.
///
/// Tabs and newlines are left out and the path-segment percent-encode set is escaped:
/// <https://url.spec.whatwg.org/#path-percent-encode-set>.
fn push_segment_byte(text: &mut String, byte: u8) {
    const HEX: [char; 16] = [
        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F',
    ];
    match byte {
        b'\t' | b'\n' | b'\r' => {}
        b'"' | b'#' | b'%' | b'/' | b'<' | b'>' | b'?' | b'\\' | b'^' | b'`' | b'{' | b'}' => {
            text.extend([
                '%',
                HEX[usize::from(byte >> 4)],
                HEX[usize::from(byte & 15)],
            ]);
        }
        b'!'..=b'~' => text.push(char::from(byte)),
        _ => text.extend([
            '%',
            HEX[usize::from(byte >> 4)],
            HEX[usize::from(byte & 15)],
        ]),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "fixed unit-test addresses")]

    use super::*;

    fn host() -> url::Url {
        url::Url::parse("wss://fstream.binance.com/").unwrap()
    }

    fn with_key(key: &str) -> Result<SocketUri, Error> {
        SocketUri::with_key(host(), "/private/ws/", &SensitiveString::new(key), "")
    }

    #[test]
    fn a_key_is_written_as_url_writes_a_path_segment() {
        let every_character = (0..=u8::MAX).map(|code| format!("a{}b", char::from(code)));
        for key in every_character.chain(["\u{20ac}\u{1f600}".to_owned(), "...".to_owned()]) {
            let mut expected = host();
            expected
                .path_segments_mut()
                .unwrap()
                .extend(["private", "ws", key.as_str()]);
            let uri = with_key(&key).unwrap();
            assert_eq!(uri.request.as_str(), expected.as_str(), "{key:?}");
        }
    }

    #[test]
    fn a_key_that_is_not_a_segment_is_refused() {
        for key in ["", ".", "..", "\n", ".\r."] {
            assert!(
                matches!(with_key(key), Err(Error::Validation(_))),
                "{key:?}"
            );
        }
    }

    #[test]
    fn the_host_never_holds_the_key() {
        let (host, request) = with_key("synthetic-listen-key")
            .unwrap()
            .into_parts()
            .unwrap();
        assert_eq!(host.as_str(), "wss://fstream.binance.com/private/ws/");
        assert_eq!(request.path(), "/private/ws/synthetic-listen-key");
    }

    /// A move would leave an uncleared copy behind, so one allocation carries the key from
    /// the first byte written to the URI the handshake reads.
    #[test]
    fn the_key_stays_in_one_cleared_allocation() {
        for key in ["synthetic-listen-key", "%%%%%%%%%%%%%%%%%%%%"] {
            let key = SensitiveString::new(key);
            let uri = SocketUri::with_key(host(), "/equity/ws/", &key, "@orderReport").unwrap();
            let room = host().as_str().len() + "equity/ws/".len() + "@orderReport".len();
            assert_eq!(uri.request.capacity(), room + 3 * key.as_str().len());
            let text = uri.request.as_bytes().as_ptr_range();
            let (_, request) = uri.into_parts().unwrap();
            assert!(text.contains(&request.path().as_ptr()));
        }
    }
}
