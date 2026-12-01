// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Holds of unknown length on an IP pool, and the observer told of them.
//!
//! A `418` ban without a usable `Retry-After`, retry timing this client cannot read,
//! or a failed receipt-time clock observation leaves the pool refusing every send
//! with [`Error::CooldownTimingUnknown`] until its caller releases it. The pool's
//! observer is told when such a hold is set, with its cause, and when the venue
//! answers a request without a ban, so the caller can time the release itself.
//! Every owner of the pool, account owners included, shares one observer.

use super::Budgets;
use crate::core::{Error, RateEvidence};
use std::sync::Arc;

/// Why a pool holds every send without knowing for how long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldCause {
    /// The venue answered `418`, an IP ban, without a usable `Retry-After`.
    Ban,
    /// The venue sent retry timing this client cannot use.
    UnusableRetryTiming,
    /// The client could not read its clock when a reply arrived, so the reply's
    /// counters and relative retry timing cannot be assigned to a window.
    ReceiptClock,
}

/// What a pool's [`HoldObserver`] is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldEvent {
    /// The pool now refuses every send, for this cause, until its caller releases it.
    Held(HoldCause),
    /// The venue answered a REST, SAPI or WebSocket API request on the pool without a
    /// ban. A `418` with the venue's own `Retry-After` is a ban, and is not reported;
    /// a stream handshake is never reported as an answer.
    Answered,
}

/// Told of an IP pool's holds of unknown length and of its answers without a ban.
///
/// The pool calls the observer with none of its locks held, so the observer may call
/// back into the pool, for example to release it. It is called on the task that set
/// the hold, received the reply or installed the observer, and should return
/// promptly. Replies are concurrent, so events can arrive out of state order: an
/// [`HoldEvent::Answered`] from a later reply may precede the
/// [`HoldEvent::Held`] of an earlier one.
pub trait HoldObserver: Send + Sync {
    /// Called when a hold is set, when a REST, SAPI or WebSocket API reply answers
    /// without a ban, and when an observer is installed while a hold already stands.
    /// That installation report means one hold can be reported more than once.
    fn observe(&self, event: HoldEvent);
}

impl Budgets {
    /// Install the observer of this IP pool's holds of unknown length, replacing any
    /// earlier one, for every owner of the pool. A hold already in place is reported to
    /// it at once, so that hold can reach one observer more than once: here, and again
    /// should a concurrent reply set it anew. Events from concurrent replies can arrive
    /// out of state order.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn set_hold_observer(&self, observer: Arc<dyn HoldObserver>) -> Result<(), Error> {
        let (held, observer) = {
            let mut ip = self
                .ip
                .lock()
                .map_err(|_| Error::Configuration("IP budget poisoned"))?;
            ip.hold_observer = Some(observer);
            (ip.cooldown_timing_unknown, ip.hold_observer.clone())
        };
        if let (Some(cause), Some(observer)) = (held, observer) {
            observer.observe(HoldEvent::Held(cause));
        }
        Ok(())
    }

    /// Clear an unknown rate-timing hold for every owner of this IP pool.
    ///
    /// A `418` ban without a usable `Retry-After`, or retry timing this client cannot
    /// read, leaves the pool refusing every send with [`Error::CooldownTimingUnknown`]:
    /// Binance documents such a ban as lasting from two minutes to three days and offers
    /// no signal that one has ended, so no reply can clear it. The caller decides when
    /// the ban has ended and calls this; sends are admitted again, and the venue answers
    /// afresh. A failed receipt-time clock observation also holds the pool: native
    /// counters and relative retry timing cannot safely be assigned to a window.
    /// Restore valid time and resolve that received evidence before releasing it.
    /// A cooldown with a known `Retry-After` is the venue's own timing and holds
    /// until it expires. Releasing a pool with nothing to clear changes nothing, and
    /// releasing one too early makes the venue answer with a ban again. The pool's
    /// [`HoldObserver`] learns each hold as it is set.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_unknown_ban(&self) -> Result<(), Error> {
        self.ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?
            .cooldown_timing_unknown = None;
        Ok(())
    }

    pub(crate) fn hold_unknown_rate_timing(&self, cause: HoldCause) -> Result<(), Error> {
        let observer = {
            let mut ip = self
                .ip
                .lock()
                .map_err(|_| Error::Configuration("IP budget poisoned"))?;
            ip.cooldown_timing_unknown = Some(cause);
            ip.hold_observer.clone()
        };
        if let Some(observer) = observer {
            observer.observe(HoldEvent::Held(cause));
        }
        Ok(())
    }

    /// Hold the pool without timing when one received answer is a `418` ban, or
    /// carries venue retry timing this client cannot use, both without a usable
    /// `Retry-After`. Reports no answer: a stream handshake observes its evidence
    /// through here, and a handshake is never an answer. Returns whether the answer
    /// held the pool.
    pub(crate) fn hold_unknown_ban(
        &self,
        status: u16,
        evidence: &RateEvidence,
    ) -> Result<bool, Error> {
        // A ban, or any venue retry timing this client cannot use, leaves the owner
        // without an expiry. Refuse every send rather than invent one.
        if evidence.retry_after.is_none() && (status == 418 || evidence.retry_after_unusable) {
            let cause = if status == 418 {
                HoldCause::Ban
            } else {
                HoldCause::UnusableRetryTiming
            };
            self.hold_unknown_rate_timing(cause)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Apply what one received answer says about a ban: a `418`, or any venue retry
    /// timing this client cannot use, without a `Retry-After` holds the pool; any
    /// other status but `418` is an answer without a ban.
    pub(crate) fn observe_ban(&self, status: u16, evidence: &RateEvidence) -> Result<(), Error> {
        if self.hold_unknown_ban(status, evidence)? {
            return Ok(());
        }
        if status != 418 {
            let observer = self
                .ip
                .lock()
                .map_err(|_| Error::Configuration("IP budget poisoned"))?
                .hold_observer
                .clone();
            if let Some(observer) = observer {
                observer.observe(HoldEvent::Answered);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{BudgetLimits, Cost};
    use std::sync::Mutex;
    use std::time::Duration;

    /// Records every event, and releases the pool from inside the callback when asked.
    #[derive(Default)]
    struct Recorder {
        events: Mutex<Vec<HoldEvent>>,
        release: Mutex<Option<Budgets>>,
    }

    impl HoldObserver for Recorder {
        fn observe(&self, event: HoldEvent) {
            self.events.lock().unwrap().push(event);
            if let Some(budgets) = self.release.lock().unwrap().as_ref() {
                budgets.release_unknown_ban().unwrap();
            }
        }
    }

    fn observed() -> (Budgets, Arc<Recorder>) {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let recorder = Arc::new(Recorder::default());
        budgets.set_hold_observer(recorder.clone()).unwrap();
        (budgets, recorder)
    }

    fn events(recorder: &Recorder) -> Vec<HoldEvent> {
        recorder.events.lock().unwrap().clone()
    }

    #[test]
    fn a_ban_without_retry_timing_is_reported_held_for_a_ban() {
        let (budgets, recorder) = observed();
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        assert_eq!(events(&recorder), [HoldEvent::Held(HoldCause::Ban)]);
        assert!(matches!(
            budgets.admit(Cost::default(), 1_000),
            Err(Error::CooldownTimingUnknown)
        ));
    }

    #[test]
    fn unusable_retry_timing_is_reported_held_for_its_cause() {
        let (budgets, recorder) = observed();
        let unusable = RateEvidence {
            retry_after_unusable: true,
            ..RateEvidence::default()
        };
        budgets.observe_ban(429, &unusable).unwrap();
        assert_eq!(
            events(&recorder),
            [HoldEvent::Held(HoldCause::UnusableRetryTiming)]
        );
    }

    #[test]
    fn an_answer_without_a_ban_is_reported_and_a_timed_ban_is_not() {
        let (budgets, recorder) = observed();
        let timed = RateEvidence {
            retry_after: Some(Duration::from_secs(30)),
            ..RateEvidence::default()
        };
        budgets.observe_ban(418, &timed).unwrap();
        budgets.observe_ban(400, &RateEvidence::default()).unwrap();
        budgets.observe_ban(200, &RateEvidence::default()).unwrap();
        assert_eq!(
            events(&recorder),
            [HoldEvent::Answered, HoldEvent::Answered]
        );
    }

    struct FailingClock;

    impl crate::core::Clock for FailingClock {
        fn now_millis(&self) -> Result<u64, Error> {
            Err(Error::Configuration("fixture clock failure"))
        }
    }

    #[test]
    fn a_failed_receipt_clock_is_reported_held_for_its_cause() {
        let (budgets, recorder) = observed();
        let meta = crate::core::ResponseMeta {
            time_unit: crate::core::TimeUnit::Milliseconds,
            client_order_ids: std::collections::BTreeMap::new(),
            status: 200,
            operation: "fixture",
            rates: RateEvidence::default(),
        };
        crate::core::response_rates::observe(
            &budgets,
            &FailingClock,
            &meta,
            crate::core::Outcome::ReadFailed,
            crate::core::response_rates::Transport::Http(Cost::default()),
        )
        .unwrap_err();
        assert_eq!(
            events(&recorder),
            [HoldEvent::Held(HoldCause::ReceiptClock)]
        );
    }

    #[test]
    fn every_owner_of_the_pool_reports_to_the_one_observer() {
        let (budgets, recorder) = observed();
        budgets
            .for_account()
            .observe_ban(418, &RateEvidence::default())
            .unwrap();
        assert_eq!(events(&recorder), [HoldEvent::Held(HoldCause::Ban)]);
    }

    #[test]
    fn an_observer_installed_during_a_hold_is_told_of_it_at_once() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        let recorder = Arc::new(Recorder::default());
        budgets.set_hold_observer(recorder.clone()).unwrap();
        assert_eq!(events(&recorder), [HoldEvent::Held(HoldCause::Ban)]);
    }

    #[test]
    fn an_observer_may_release_the_pool_from_its_callback() {
        let (budgets, recorder) = observed();
        *recorder.release.lock().unwrap() = Some(budgets.clone());
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        assert_eq!(events(&recorder), [HoldEvent::Held(HoldCause::Ban)]);
        budgets.admit(Cost::default(), 1_000).unwrap();
    }
}
