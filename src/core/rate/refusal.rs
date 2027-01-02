// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The one wait that an attempt is refused with when more than one budget refuses it.

use crate::core::Error;
use std::time::Duration;

/// What the budgets that one attempt has to fit say about it.
///
/// Every budget is asked before any is charged. The attempt needs room in all of them, so the
/// longest wait counts.
#[derive(Clone, Copy, Debug, Default)]
#[must_use = "a refusal stops an attempt only through `check`"]
pub(crate) struct Refusal(Option<Duration>);

impl Refusal {
    /// A budget that has no room for the attempt until `wait` has passed.
    pub(crate) fn add(&mut self, wait: Duration) {
        self.0 = self.0.max(Some(wait));
    }

    /// As [`Self::add`], in milliseconds.
    pub(crate) fn add_millis(&mut self, wait: u64) {
        self.add(Duration::from_millis(wait));
    }

    /// An epoch-aligned window of `interval` milliseconds that is full at `now`.
    pub(crate) fn add_window(&mut self, interval: u64, now: u64) {
        self.add_millis(interval - now % interval);
    }

    /// What both say together.
    pub(crate) fn and(self, other: Self) -> Self {
        Self(self.0.max(other.0))
    }

    /// Whether a budget has no room.
    pub(crate) fn is_refused(self) -> bool {
        self.0.is_some()
    }

    /// Whether every budget asked has room.
    ///
    /// # Errors
    /// Refuses with the longest wait that was added.
    pub(crate) fn check(self) -> Result<(), Error> {
        self.0
            .map_or(Ok(()), |retry_after| Err(Error::Admission { retry_after }))
    }
}
