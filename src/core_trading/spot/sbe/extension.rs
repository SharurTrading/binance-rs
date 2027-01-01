// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reading a message in a newer version of a pinned schema.
//!
//! Binance answers a deprecated schema version in the highest compatible one, and expects
//! [a decoder of the older version to read it][faq]: a change that such a decoder cannot
//! read gets a new schema ID instead. The [SBE extension rules][sbe] append new fields to
//! a block, whose length the message states, and new elements after the known ones.
//!
//! [faq]: https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support
//! [sbe]: https://github.com/FIXTradingCommunity/fix-simple-binary-encoding/blob/master/v1-0-STANDARD/doc/05SchemaExtensionMechanism.md#constraints

/// The version a message states, once it is known to be one the client reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Version {
    /// The pinned version, which the client knows completely.
    Pinned,
    /// A later version of the same schema, which may have added to any message.
    Newer,
}
impl Version {
    /// Compare `(id, version)` pairs. `None` is another schema, or a version older than
    /// the pinned one, which lacks fields the client reads.
    pub(super) fn compatible(pinned: (u16, u16), stated: (u16, u16)) -> Option<Self> {
        if stated.0 != pinned.0 {
            return None;
        }
        match stated.1.cmp(&pinned.1) {
            std::cmp::Ordering::Less => None,
            std::cmp::Ordering::Equal => Some(Self::Pinned),
            std::cmp::Ordering::Greater => Some(Self::Newer),
        }
    }
    /// Bytes to skip after a block's known fields. `None` when the stated length cannot
    /// hold them, or when the pinned version states any length but its own.
    pub(super) fn surplus(self, known: usize, stated: usize) -> Option<usize> {
        let surplus = stated.checked_sub(known)?;
        (self == Self::Newer || surplus == 0).then_some(surplus)
    }
}
