// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reading a message in a newer version of a pinned schema.
//!
//! Binance answers a deprecated schema version in the highest compatible one, and expects
//! [a decoder of the older version to read it][faq]. Its policy is to give a change that
//! such a decoder cannot read a new schema ID. That policy is not a guarantee: [3:1][v1]
//! removed the first two fields of a `relatedOrders` entry of [3:0][v0] and appended four.
//!
//! The [SBE extension rules][sbe] allow new fields at the end of a block, a new group after
//! the existing groups, and new variable data after the existing data, both in a message and
//! in a group entry. So a new group stands before the known data. The standard lets a
//! decoder step over new elements by the counts of groups and data in the headers of
//! messages and groups. Binance's headers do not carry these counts: they state the length
//! of a block, and nothing about what follows it. This module skips by block length;
//! `docs/core-protocols.md` lists what goes undetected.
//!
//! [faq]: https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support
//! [v0]: https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_0.xml
//! [v1]: https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_1.xml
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
    /// hold them, or when the pinned version states any length but its own. A longer block
    /// whose known fields were moved is not told from one with fields appended.
    pub(super) fn surplus(self, known: usize, stated: usize) -> Option<usize> {
        let surplus = stated.checked_sub(known)?;
        (self == Self::Newer || surplus == 0).then_some(surplus)
    }
}
