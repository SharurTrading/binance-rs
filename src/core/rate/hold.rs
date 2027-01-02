// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Holds of unknown length on an IP pool, and the observer told of them.
//!
//! A `418` ban without a usable `Retry-After`, retry timing this client cannot read,
//! or a failed receipt-time clock observation leaves the pool refusing every send
//! until its caller releases the hold. The pool's observer is told when a hold is
//! set, with its cause, and when the venue
//! answers a request without a ban, so the caller can time the release itself.
//! Every owner of the pool, account owners included, shares one observer.

use super::{
    Budgets, State,
    retry::{RetryScope, RetryToken, Wait},
};
use crate::core::{Clock, Error, RateEvidence};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Why a pool holds every send without knowing for how long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldCause {
    /// The venue answered `418`, an IP ban, without a usable `Retry-After`.
    Ban,
    /// The venue sent retry timing this client cannot use, or an SBE `429` whose retry
    /// timing could not be read. Such a reply may have had none.
    UnusableRetryTiming,
    /// The client could not read its clock when a reply arrived, so the reply's
    /// counters and relative retry timing cannot be assigned to a window.
    ReceiptClock,
}

/// What a pool's [`HoldObserver`] is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldEvent {
    /// The pool observed a hold for this cause. It may have changed before delivery.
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
/// [`HoldEvent::Held`] of an earlier one. Use [`HoldControl::snapshot`] on a pool
/// with a control handle to read current evidence before acting on a callback.
pub trait HoldObserver: Send + Sync {
    /// Called when a hold is set, when a REST, SAPI or WebSocket API reply answers
    /// without a ban, and when an observer is installed while a hold already stands.
    /// That installation report means one hold can be reported more than once.
    fn observe(&self, event: HoldEvent);
}

/// The exact evidence for one clock or venue hold on one IP pool.
#[derive(Clone, Debug)]
pub struct HoldToken {
    cause: Arc<HoldCause>,
    episode: Option<Arc<HoldCause>>,
}

impl HoldToken {
    fn new(cause: HoldCause, previous: Option<&Self>) -> Self {
        Self {
            cause: Arc::new(cause),
            episode: previous.map(|hold| Arc::clone(hold.episode())),
        }
    }

    /// The cause of this receipt or venue observation.
    #[must_use]
    pub fn cause(&self) -> HoldCause {
        *self.cause
    }

    /// Whether both observations belong to the same uninterrupted hold on that pool.
    /// New evidence can refresh a hold's token without starting a new episode.
    #[must_use]
    pub fn same_episode(&self, other: &Self) -> bool {
        Arc::ptr_eq(self.episode(), other.episode())
    }

    fn episode(&self) -> &Arc<HoldCause> {
        self.episode.as_ref().unwrap_or(&self.cause)
    }
}

impl PartialEq for HoldToken {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cause, &other.cause)
    }
}

impl Eq for HoldToken {}

/// The active unknown-timing obligations and venue evidence read under one pool lock.
#[derive(Clone, Debug, Default)]
pub struct HoldSnapshot {
    clock: Option<HoldToken>,
    venue: Option<HoldToken>,
    venue_holds_in_run: usize,
}

impl HoldSnapshot {
    /// The current hold for a failed receipt clock, if any.
    #[must_use]
    pub fn receipt_clock(&self) -> Option<&HoldToken> {
        self.clock.as_ref()
    }

    /// The current venue hold for absent or unusable retry timing, if any.
    #[must_use]
    pub fn venue(&self) -> Option<&HoldToken> {
        self.venue.as_ref()
    }

    /// Venue hold episodes since the last non-ban answer observed while neither hold
    /// was active. Additional evidence during an episode does not increment it.
    #[must_use]
    pub fn venue_holds_in_run(&self) -> usize {
        self.venue_holds_in_run
    }

    pub(super) fn is_held(&self) -> bool {
        self.clock.is_some() || self.venue.is_some()
    }

    fn install(&mut self, cause: HoldCause) {
        let slot = if cause == HoldCause::ReceiptClock {
            &mut self.clock
        } else {
            if self.venue.is_none() {
                self.venue_holds_in_run = self.venue_holds_in_run.saturating_add(1);
            }
            &mut self.venue
        };
        *slot = Some(HoldToken::new(cause, slot.as_ref()));
    }
}

/// A credential-free handle for reading and releasing one IP pool's holds.
#[derive(Clone)]
pub struct HoldControl(Arc<Mutex<State>>);

impl std::fmt::Debug for HoldControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HoldControl(shared IP)")
    }
}

impl HoldControl {
    /// Read the pool's current unknown-timing obligations and venue evidence.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn snapshot(&self) -> Result<HoldSnapshot, Error> {
        Ok(self.lock()?.holds.clone())
    }

    /// Clear the supplied hold only if the same evidence still holds the pool.
    /// A token from another pool, an earlier observation or a released hold returns
    /// false. Other holds and known venue cooldowns are unaffected.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_if_current(&self, expected: &HoldToken) -> Result<bool, Error> {
        let mut ip = self.lock()?;
        let slot = if expected.cause() == HoldCause::ReceiptClock {
            &mut ip.holds.clock
        } else {
            &mut ip.holds.venue
        };
        if slot.as_ref() != Some(expected) {
            return Ok(false);
        }
        *slot = None;
        Ok(true)
    }

    /// Clear all current unknown-timing holds explicitly. Known venue cooldowns remain
    /// in force. Use [`Self::release_if_current`] for a clock recovery or a timed probe.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_unknown_ban(&self) -> Result<(), Error> {
        self.release_all().map(drop)
    }

    /// Explicitly clear all unknown-timing holds, returning the snapshot this action
    /// cleared under the pool lock. Known venue cooldowns remain in force.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_all(&self) -> Result<HoldSnapshot, Error> {
        let mut ip = self.lock()?;
        let venue_holds_in_run = ip.holds.venue_holds_in_run;
        Ok(HoldSnapshot {
            clock: ip.holds.clock.take(),
            venue: ip.holds.venue.take(),
            venue_holds_in_run,
        })
    }

    /// Install the shared observer and report any current holds to it. The reports
    /// are wake hints. Use [`Self::snapshot`] to read current evidence.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn set_hold_observer(&self, observer: Arc<dyn HoldObserver>) -> Result<(), Error> {
        let reporting = Arc::clone(&observer);
        let (previous, held) = {
            let mut ip = self.lock()?;
            let previous = ip.hold_observer.replace(observer);
            let held = [
                ip.holds.receipt_clock().map(HoldToken::cause),
                ip.holds.venue().map(HoldToken::cause),
            ];
            (previous, held)
        };
        drop(previous);
        for cause in held.into_iter().flatten() {
            reporting.observe(HoldEvent::Held(cause));
        }
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.0
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))
    }
}

/// Timing evidence that is available before reading the receipt clock.
#[derive(Clone, Copy)]
pub(crate) enum ReceiptRetry {
    Absent,
    Unusable,
    Relative(Duration),
    DeadlineMillis(u64),
}

impl ReceiptRetry {
    /// Why a reply of this status, or of none that could be read, holds the pool.
    fn hold_cause(self, status: Option<u16>) -> Option<HoldCause> {
        match self {
            Self::Absent | Self::Unusable if status == Some(418) => Some(HoldCause::Ban),
            Self::Unusable => Some(HoldCause::UnusableRetryTiming),
            _ => None,
        }
    }
}

impl From<&RateEvidence> for ReceiptRetry {
    fn from(evidence: &RateEvidence) -> Self {
        if let Some(delay) = evidence.retry_after {
            Self::Relative(delay)
        } else if evidence.retry_after_unusable {
            Self::Unusable
        } else {
            Self::Absent
        }
    }
}

impl Budgets {
    /// Get a credential-free control handle for this budget's IP pool.
    #[must_use]
    pub fn hold_control(&self) -> HoldControl {
        HoldControl(Arc::clone(&self.ip))
    }

    /// Install the shared observer of this pool's unknown-timing holds.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn set_hold_observer(&self, observer: Arc<dyn HoldObserver>) -> Result<(), Error> {
        self.hold_control().set_hold_observer(observer)
    }

    /// Explicitly clear the IP pool's unknown-timing holds.
    ///
    /// A 418 without a usable Retry-After, unusable retry timing, or a failed
    /// receipt clock holds every send until the caller releases it.
    /// A cooldown with known venue timing remains in force. Automatic release should
    /// use [`HoldControl::release_if_current`] to preserve newer evidence.
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_unknown_ban(&self) -> Result<(), Error> {
        self.hold_control().release_unknown_ban()
    }

    /// Preserve both kinds of evidence before notifying an observer. A relative delay
    /// without a valid receipt time must wait for a fresh sample before it can expire.
    /// The pool is held for the clock whatever `scope` the retry timing has.
    pub(crate) fn hold_after_receipt_failure(
        &self,
        status: Option<u16>,
        retry: ReceiptRetry,
        scope: RetryScope,
    ) -> Result<Option<RetryToken>, Error> {
        let cause = retry.hold_cause(status);
        let (token, observer) = {
            let control = self.hold_control();
            let mut ip = control.lock()?;
            ip.holds.install(HoldCause::ReceiptClock);
            if let Some(cause) = cause {
                ip.holds.install(cause);
            }
            let wait = match retry {
                ReceiptRetry::Relative(delay) => Some(Wait::After(delay)),
                ReceiptRetry::DeadlineMillis(deadline) => Some(Wait::Until(deadline)),
                ReceiptRetry::Absent | ReceiptRetry::Unusable => None,
            };
            let token = match (wait, scope) {
                (None, _) => None,
                (Some(wait), RetryScope::Address) => Some(ip.retry.add(wait)),
                (Some(wait), RetryScope::AccountOrders) => {
                    let mut account = self
                        .account
                        .lock()
                        .map_err(|_| Error::Configuration("account budget poisoned"))?;
                    Some(account.order_retry.add(wait))
                }
            };
            (token, ip.hold_observer.clone())
        };
        if let Some(observer) = observer {
            observer.observe(HoldEvent::Held(HoldCause::ReceiptClock));
            if let Some(cause) = cause {
                observer.observe(HoldEvent::Held(cause));
            }
        }
        Ok(token)
    }

    /// Run an admission check at `now`, which was read before this call.
    ///
    /// A failed receipt clock may leave a known relative delay without an anchor. Every
    /// admission of its owner starts such a delay, also one that does not wait for it: a cancel
    /// passes the order limit of its account, and the wait would otherwise last until the next
    /// order, however late that comes. The caller's clock is read again after the delays are
    /// identified, without holding a lock, because `now` may be older than they are.
    pub(crate) fn with_receipt_retry<T>(
        &self,
        clock: &dyn Clock,
        now: u64,
        check: impl Fn(u64) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let Some(undated) = self.undated_waits()? else {
            return check(now);
        };
        let Ok(fresh) = clock.now_millis() else {
            return check(now);
        };
        self.date_waits(&undated, fresh)?;
        check(fresh)
    }

    /// Install venue evidence from an untimed ban or unusable retry timing. Stream
    /// handshakes only call this method and do not count as non-ban answers.
    pub(crate) fn hold_unknown_ban(
        &self,
        status: Option<u16>,
        evidence: &RateEvidence,
    ) -> Result<bool, Error> {
        let Some(cause) = ReceiptRetry::from(evidence).hold_cause(status) else {
            return Ok(false);
        };
        let observer = {
            let control = self.hold_control();
            let mut ip = control.lock()?;
            ip.holds.install(cause);
            ip.hold_observer.clone()
        };
        if let Some(observer) = observer {
            observer.observe(HoldEvent::Held(cause));
        }
        Ok(true)
    }

    /// Apply venue hold evidence, or record a non-ban answer. The arrival at the pool
    /// decides whether it ends a run, even when observer delivery is delayed.
    pub(crate) fn observe_ban(&self, status: u16, evidence: &RateEvidence) -> Result<(), Error> {
        if self.hold_unknown_ban(Some(status), evidence)? || status == 418 {
            return Ok(());
        }
        let observer = {
            let control = self.hold_control();
            let mut ip = control.lock()?;
            if !ip.holds.is_held() {
                ip.holds.venue_holds_in_run = 0;
            }
            ip.hold_observer.clone()
        };
        if let Some(observer) = observer {
            observer.observe(HoldEvent::Answered);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{BudgetLimits, Cost};
    use std::sync::mpsc::{self, Receiver, Sender};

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
        crate::core::response_rates::observe_handshake(&budgets, &FailingClock, &meta).unwrap_err();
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

    struct DelayedObserver {
        event: HoldEvent,
        installed: Sender<()>,
        resume: Mutex<Receiver<()>>,
    }

    impl HoldObserver for DelayedObserver {
        fn observe(&self, event: HoldEvent) {
            if event == self.event {
                self.installed.send(()).unwrap();
                self.resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
        }
    }

    #[test]
    fn clock_recovery_keeps_a_ban_with_an_undelivered_observation() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let (installed, wait_for_ban) = mpsc::channel();
        let (resume, wait_for_release) = mpsc::channel();
        budgets
            .set_hold_observer(Arc::new(DelayedObserver {
                event: HoldEvent::Held(HoldCause::Ban),
                installed,
                resume: Mutex::new(wait_for_release),
            }))
            .unwrap();
        budgets
            .hold_after_receipt_failure(Some(200), ReceiptRetry::Absent, RetryScope::Address)
            .unwrap();
        let control = budgets.hold_control();
        let before = control.snapshot().unwrap();
        let clock = before.receipt_clock().unwrap();

        let (released, outcome) = std::thread::scope(|scope| {
            let response = scope.spawn(|| budgets.observe_ban(418, &RateEvidence::default()));
            let outcome = wait_for_ban.recv_timeout(Duration::from_secs(5)).map(|()| {
                let release = control.release_if_current(clock);
                let attempted = budgets.admit(Cost::default(), 1_000);
                (release, attempted)
            });
            resume.send(()).unwrap();
            response.join().unwrap().unwrap();
            let (released, attempted) = outcome.unwrap();
            (released.unwrap(), attempted)
        });

        assert!(released);
        assert!(matches!(outcome, Err(Error::CooldownTimingUnknown)));
        let current = control.snapshot().unwrap();
        assert!(current.receipt_clock().is_none());
        assert_eq!(current.venue().unwrap().cause(), HoldCause::Ban);
    }

    #[test]
    fn a_timer_for_older_ban_evidence_cannot_release_the_same_active_episode() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let control = budgets.hold_control();
        let evidence = RateEvidence::default();
        budgets.observe_ban(418, &evidence).unwrap();
        let first = control.snapshot().unwrap();
        let old = first.venue().unwrap();
        budgets.observe_ban(418, &evidence).unwrap();
        let refreshed = control.snapshot().unwrap();
        let current = refreshed.venue().unwrap();

        assert_ne!(old, current);
        assert!(old.same_episode(current));
        assert_eq!(refreshed.venue_holds_in_run(), 1);
        assert!(!control.release_if_current(old).unwrap());
        assert!(matches!(
            budgets.admit(Cost::default(), 1_000),
            Err(Error::CooldownTimingUnknown)
        ));
        assert!(control.release_if_current(current).unwrap());
        budgets.admit(Cost::default(), 1_000).unwrap();
    }

    #[test]
    fn a_ban_token_cannot_release_a_different_pool() {
        let first = Budgets::new(BudgetLimits::spot()).unwrap();
        let other = Budgets::new(BudgetLimits::spot()).unwrap();
        first.observe_ban(418, &RateEvidence::default()).unwrap();
        other.observe_ban(418, &RateEvidence::default()).unwrap();
        let snapshot = first.hold_control().snapshot().unwrap();

        assert!(
            !other
                .hold_control()
                .release_if_current(snapshot.venue().unwrap())
                .unwrap()
        );
        assert!(matches!(
            other.admit(Cost::default(), 1_000),
            Err(Error::CooldownTimingUnknown)
        ));
    }

    #[test]
    fn releasing_a_venue_hold_does_not_clear_a_receipt_clock_hold() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let control = budgets.hold_control();
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        budgets
            .hold_after_receipt_failure(Some(200), ReceiptRetry::Absent, RetryScope::Address)
            .unwrap();
        let held = control.snapshot().unwrap();

        assert!(control.release_if_current(held.venue().unwrap()).unwrap());
        assert_eq!(
            control.snapshot().unwrap().receipt_clock(),
            held.receipt_clock()
        );
        assert!(matches!(
            budgets.admit(Cost::default(), 1_000),
            Err(Error::ReceiptClockHold)
        ));
        assert!(
            control
                .release_if_current(held.receipt_clock().unwrap())
                .unwrap()
        );
        budgets.admit(Cost::default(), 1_000).unwrap();
    }

    #[test]
    fn a_delayed_answer_observed_during_a_hold_does_not_reset_the_next_episode() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let control = budgets.hold_control();
        let (installed, wait_for_answer) = mpsc::channel();
        let (resume, wait_for_release) = mpsc::channel();
        control
            .set_hold_observer(Arc::new(DelayedObserver {
                event: HoldEvent::Answered,
                installed,
                resume: Mutex::new(wait_for_release),
            }))
            .unwrap();
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        std::thread::scope(|scope| {
            let answer = scope.spawn(|| budgets.observe_ban(200, &RateEvidence::default()));
            let outcome = wait_for_answer
                .recv_timeout(Duration::from_secs(5))
                .map(|()| {
                    control.release_unknown_ban()?;
                    budgets.observe_ban(418, &RateEvidence::default())
                });
            resume.send(()).unwrap();
            answer.join().unwrap().unwrap();
            outcome.unwrap().unwrap();
        });

        let current = control.snapshot().unwrap();
        assert_eq!(current.venue_holds_in_run(), 2);
        assert_eq!(current.venue().unwrap().cause(), HoldCause::Ban);
    }

    #[test]
    fn an_answer_observed_outside_a_hold_resets_only_the_consecutive_episode_count() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let control = budgets.hold_control();
        let evidence = RateEvidence::default();
        budgets.observe_ban(418, &evidence).unwrap();
        let first = control.snapshot().unwrap();
        control.release_unknown_ban().unwrap();
        budgets.observe_ban(200, &evidence).unwrap();
        budgets.observe_ban(418, &evidence).unwrap();
        let second = control.snapshot().unwrap();

        assert_eq!(second.venue_holds_in_run(), 1);
        assert!(!first.venue().unwrap().same_episode(second.venue().unwrap()));
    }

    struct RecoverInCallback {
        control: HoldControl,
        admitted: Mutex<Option<Result<(), Error>>>,
        budgets: Budgets,
    }

    impl HoldObserver for RecoverInCallback {
        fn observe(&self, event: HoldEvent) {
            if event == HoldEvent::Held(HoldCause::ReceiptClock) {
                let snapshot = self.control.snapshot().unwrap();
                self.control
                    .release_if_current(snapshot.receipt_clock().unwrap())
                    .unwrap();
                *self.admitted.lock().unwrap() = Some(self.budgets.admit(Cost::default(), 1_000));
            }
        }
    }

    #[test]
    fn a_reentrant_observer_cannot_release_a_clock_before_its_ban_is_installed() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let control = budgets.hold_control();
        let observer = Arc::new(RecoverInCallback {
            control: control.clone(),
            admitted: Mutex::new(None),
            budgets: budgets.clone(),
        });
        control.set_hold_observer(observer.clone()).unwrap();
        budgets
            .hold_after_receipt_failure(Some(418), ReceiptRetry::Absent, RetryScope::Address)
            .unwrap();
        let attempted = observer.admitted.lock().unwrap().take().unwrap();

        assert!(matches!(attempted, Err(Error::CooldownTimingUnknown)));
        assert_eq!(
            control.snapshot().unwrap().venue().unwrap().cause(),
            HoldCause::Ban
        );
    }

    struct FixedClock(u64);

    impl Clock for FixedClock {
        fn now_millis(&self) -> Result<u64, Error> {
            Ok(self.0)
        }
    }

    #[test]
    fn a_preexisting_admission_sample_cannot_age_a_known_retry_delay() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let sampled_before_the_reply = 1_000;
        budgets
            .hold_after_receipt_failure(
                Some(429),
                ReceiptRetry::Relative(Duration::from_secs(2)),
                RetryScope::Address,
            )
            .unwrap();
        budgets.release_unknown_ban().unwrap();

        let result =
            budgets.with_receipt_retry(&FixedClock(20_000), sampled_before_the_reply, |now| {
                budgets.admit(Cost::default(), now)
            });

        assert!(matches!(result, Err(Error::Admission { retry_after })
                if retry_after == Duration::from_secs(2)));
        assert!(
            matches!(budgets.admit(Cost::default(), 21_999), Err(Error::Admission { retry_after })
                if retry_after == Duration::from_millis(1))
        );
        budgets.admit(Cost::default(), 22_000).unwrap();
    }

    struct DelayedClock {
        reading: Sender<()>,
        resume: Mutex<Receiver<()>>,
    }

    impl Clock for DelayedClock {
        fn now_millis(&self) -> Result<u64, Error> {
            self.reading.send(()).unwrap();
            self.resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(20_000)
        }
    }

    #[test]
    fn a_delayed_clock_sample_cannot_anchor_newer_retry_timing() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        budgets
            .hold_after_receipt_failure(
                Some(429),
                ReceiptRetry::Relative(Duration::from_secs(2)),
                RetryScope::Address,
            )
            .unwrap();
        budgets.release_unknown_ban().unwrap();
        let (reading, wait_for_sample) = mpsc::channel();
        let (resume, wait_for_retry) = mpsc::channel();
        let clock = DelayedClock {
            reading,
            resume: Mutex::new(wait_for_retry),
        };
        let attempt = std::thread::scope(|scope| {
            let pending = scope.spawn(|| {
                budgets.with_receipt_retry(&clock, 1_000, |now| budgets.admit(Cost::default(), now))
            });
            let replaced = wait_for_sample
                .recv_timeout(Duration::from_secs(5))
                .map(|()| {
                    budgets.hold_after_receipt_failure(
                        Some(429),
                        ReceiptRetry::Relative(Duration::from_secs(5)),
                        RetryScope::Address,
                    )?;
                    budgets.release_unknown_ban()
                });
            resume.send(()).unwrap();
            let result = pending.join().unwrap();
            replaced.unwrap().unwrap();
            result
        });

        assert!(matches!(attempt, Err(Error::ReceiptClockHold)));
        let next = budgets.with_receipt_retry(&FixedClock(40_000), 40_000, |now| {
            budgets.admit(Cost::default(), now)
        });
        assert!(matches!(next, Err(Error::Admission { retry_after })
                if retry_after == Duration::from_secs(5)));
    }

    #[test]
    fn admission_uses_the_fresh_sample_when_another_attempt_already_anchored_retry_timing() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        budgets
            .hold_after_receipt_failure(
                Some(429),
                ReceiptRetry::Relative(Duration::from_secs(2)),
                RetryScope::Address,
            )
            .unwrap();
        budgets.release_unknown_ban().unwrap();
        let (reading, wait_for_sample) = mpsc::channel();
        let (resume, wait_for_retry) = mpsc::channel();
        let clock = DelayedClock {
            reading,
            resume: Mutex::new(wait_for_retry),
        };

        let admission = std::thread::scope(|scope| {
            let pending = scope.spawn(|| {
                budgets.with_receipt_retry(&clock, 1_000, |now| {
                    budgets.admit(Cost::default(), now).map(|()| now)
                })
            });
            let anchored = wait_for_sample
                .recv_timeout(Duration::from_secs(5))
                .map(|()| {
                    budgets.with_receipt_retry(&FixedClock(4_000), 4_000, |now| {
                        budgets.admit(Cost::default(), now)
                    })
                });
            resume.send(()).unwrap();
            let admission = pending.join().unwrap();
            assert!(
                matches!(anchored.unwrap(), Err(Error::Admission { retry_after })
                if retry_after == Duration::from_secs(2))
            );
            admission
        });

        assert_eq!(admission.unwrap(), 20_000);
    }

    #[test]
    fn a_failed_optional_retry_clock_sample_preserves_the_venue_refusal_and_known_delay() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        budgets
            .hold_after_receipt_failure(
                Some(429),
                ReceiptRetry::Relative(Duration::from_secs(2)),
                RetryScope::Address,
            )
            .unwrap();

        let blocked = budgets.with_receipt_retry(&FailingClock, 1_000, |now| {
            budgets.admit(Cost::default(), now)
        });

        assert!(matches!(blocked, Err(Error::CooldownTimingUnknown)));
        budgets.release_unknown_ban().unwrap();
        let still_timed = budgets.with_receipt_retry(&FixedClock(40_000), 40_000, |now| {
            budgets.admit(Cost::default(), now)
        });
        assert!(matches!(still_timed, Err(Error::Admission { retry_after })
            if retry_after == Duration::from_secs(2)));
    }
}
