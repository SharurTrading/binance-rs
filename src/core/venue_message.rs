// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use zeroize::Zeroizing;

/// The most bytes of one venue text kept in an error. The longest message on any Binance
/// error-code page is a few hundred.
const TEXT_LIMIT: usize = 4096;

/// The part of a venue text an error keeps, and whether that is less than all of it.
pub(super) fn retained(text: &str) -> (&str, bool) {
    let kept = &text[..text.floor_char_boundary(TEXT_LIMIT)];
    (kept, kept.len() < text.len())
}

/// Whether an error can keep all of a venue text. For an identity, which must not be cut.
pub(crate) fn fits_in_error(text: &str) -> bool {
    text.len() <= TEXT_LIMIT
}

/// Venue explanation retained for explicit inspection after a refusal: exact up to 4 KiB
/// (4,096 bytes), and cut at the last whole character within that when longer.
///
/// Venue text is untrusted and can contain secrets or signed URLs. Formatting an
/// error redacts it; only `expose_sensitive_text` reveals the original text.
#[derive(Clone, PartialEq, Eq)]
pub struct VenueMessage {
    text: Zeroizing<String>,
    truncated: bool,
}

impl VenueMessage {
    pub(crate) fn new(value: &str) -> Self {
        let (text, truncated) = retained(value);
        Self {
            text: Zeroizing::new(text.to_owned()),
            truncated,
        }
    }

    /// Explicitly access the venue's message, exact unless [`Self::is_truncated`]. Callers own
    /// its use and must not automatically log or persist this potentially sensitive text.
    #[must_use]
    pub fn expose_sensitive_text(&self) -> &str {
        &self.text
    }

    /// Whether the venue sent a longer text than the 4 KiB kept here.
    #[must_use]
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }
}

impl std::fmt::Debug for VenueMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_text_past_the_bound_is_cut_and_never_inside_a_character() {
        for (text, kept) in [
            (String::new(), 0),
            ("m".repeat(TEXT_LIMIT), TEXT_LIMIT),
            ("m".repeat(TEXT_LIMIT + 1), TEXT_LIMIT),
            // Three-byte characters: 4096 is one byte into the 1,366th.
            ("订".repeat(1366), 1365 * 3),
        ] {
            let message = VenueMessage::new(&text);
            assert_eq!(message.expose_sensitive_text(), &text[..kept]);
            assert_eq!(message.is_truncated(), kept < text.len());
        }
    }
}
