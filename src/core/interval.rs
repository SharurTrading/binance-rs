// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What a history read may select, where its catalog page limits it: the longest time it may
//! span, and whether an id may stand beside a time range.

use super::ParameterView;
use crate::Error;
use serde_json::Value;

pub(crate) const HOUR: i64 = 3_600_000;
pub(crate) const DAY: i64 = 86_400_000;
/// The longest calendar year: Binance says "1 year" and does not say how many days that is.
pub(crate) const YEAR: i64 = 366 * DAY;

/// Refuse an id to start from, or an order, beside either bound of a time range. For the reads
/// whose page rules the two out together.
pub(crate) fn id_excludes_times(p: &impl ParameterView, ids: &[&str]) -> Result<(), Error> {
    if ids.iter().any(|id| p.contains_key(id))
        && (p.contains_key("startTime") || p.contains_key("endTime"))
    {
        return Err(Error::Validation("history id conflicts with time range"));
    }
    Ok(())
}

/// A documented limit on the time between `startTime` and `endTime`, in the unit of both: which is
/// milliseconds, except where a Spot caller sends microseconds. Every other product documents
/// milliseconds for its time fields.
#[derive(Clone, Copy)]
pub(crate) enum Interval {
    /// "Cannot be longer than": the stated length itself is allowed.
    AtMost(i64),
    /// "Must be less than": the stated length itself is refused.
    Under(i64),
}

impl Interval {
    /// Refuse a request whose two bounds are further apart than documented, or reversed. With
    /// one bound the venue fills in the other, so there is nothing to compare.
    pub(crate) fn check(self, p: &impl ParameterView) -> Result<(), Error> {
        let time = |name| p.get(name).and_then(Value::as_i64);
        let (Some(start), Some(end)) = (time("startTime"), time("endTime")) else {
            return Ok(());
        };
        let span = end
            .checked_sub(start)
            .filter(|span| *span >= 0)
            .ok_or(Error::Validation("history time range"))?;
        let allowed = match self {
            Self::AtMost(longest) => span <= longest,
            Self::Under(limit) => span < limit,
        };
        if allowed {
            Ok(())
        } else {
            Err(Error::Validation("documented history time range"))
        }
    }
}
