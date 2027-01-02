// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{CompId, Role};
use crate::{
    AccountKey, Budgets, Error, PoolEnvironment, WeightPools, core::rate::Refusal,
    spot::Environment,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

/// The account scope shared by every FIX session of one account: its FIX
/// connection limits, and the Spot account owner its orders count against.
///
/// Binance counts a Spot account's unfilled orders across all API keys and APIs, FIX
/// included, so the Spot owner should be the one the account's REST and WebSocket API
/// clients use. [`Self::new`] takes that owner explicitly;
/// [`Self::with_pools_for_account`] draws it for an [`AccountKey`], the owner every
/// Spot configuration given that key shares. Clone a scope to share it.
///
/// Connection attempts count against this scope's account windows and against the
/// IP window every FIX scope of the Spot owner's pool shares, because the venue
/// checks both independently.
#[derive(Clone)]
pub struct AccountBudgets {
    pub(super) spot: Budgets,
    state: Arc<Mutex<State>>,
}
impl std::fmt::Debug for AccountBudgets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountBudgets(shared FIX/Spot)")
    }
}
#[derive(Default)]
struct State {
    attempts: BTreeMap<u8, VecDeque<Instant>>,
    leases: BTreeMap<u64, Slot>,
    next_lease: u64,
}
struct Slot {
    component: String,
    role: u8,
    closed: Option<Instant>,
    component_until: Option<Instant>,
}
pub(super) struct Lease {
    owner: AccountBudgets,
    ticket: u64,
    heartbeat: Duration,
}
impl AccountBudgets {
    /// Create one explicit FIX account scope using the account's existing Spot budget.
    #[must_use]
    pub fn new(spot: Budgets) -> Self {
        Self {
            spot,
            state: Arc::default(),
        }
    }
    /// The FIX account scope the process's registry keeps for `account` in the
    /// Spot pool of `environment`; see [`Self::with_pools_for_account`].
    ///
    /// # Errors
    /// Returns a configuration error if the registry's lock is poisoned.
    pub fn new_for_account(environment: Environment, account: &AccountKey) -> Result<Self, Error> {
        Self::with_pools_for_account(environment, WeightPools::process(), account)
    }
    /// The FIX account scope `pools` keeps for `account` in the Spot pool of
    /// `environment`.
    ///
    /// Its orders count against the account owner that
    /// [`spot::Config::with_pools_for_account`](crate::spot::Config::with_pools_for_account)
    /// draws for the same registry, environment and key: FIX, REST and WebSocket API
    /// orders share one count, and `LimitResponse` order limits a session observes
    /// hold the key's Spot clients too. It keeps the pool's shared IP state. Every
    /// scope drawn for the key shares one set of FIX connection limits. Choose the
    /// environment of the endpoint the sessions connect to.
    ///
    /// # Errors
    /// Returns a configuration error if the registry's lock is poisoned.
    pub fn with_pools_for_account(
        environment: Environment,
        pools: &WeightPools,
        account: &AccountKey,
    ) -> Result<Self, Error> {
        let pool = match environment {
            Environment::Demo => PoolEnvironment::Demo,
            Environment::Production => PoolEnvironment::Production,
        };
        pools.draw_fix(pool, account)
    }
    pub(super) fn connect(
        &self,
        role: Role,
        component: &CompId,
        heartbeat: Duration,
    ) -> Result<Lease, Error> {
        let key = role_key(role);
        // Documented per role, checked per account and per IP address; FIX and
        // FIX SBE share them. Concurrent connections remain per account.
        // <https://github.com/binance/binance-spot-api-docs/blob/master/fix-api.md#connection-limits>
        let (attempts, interval, concurrent) = match role {
            Role::OrderEntry | Role::DropCopy => (15, Duration::from_secs(30), 10),
            Role::MarketData => (300, Duration::from_mins(5), 100),
        };
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .map_err(|_| Error::Configuration("FIX account budget poisoned"))?;
        state.leases.retain(|_, slot| {
            slot.closed.is_none_or(|until| until > now)
                || slot.component_until.is_some_and(|until| until > now)
        });
        if state.leases.values().any(|slot| {
            slot.component == component.as_str()
                && (slot.closed.is_none() || slot.component_until.is_some_and(|until| until > now))
        }) {
            return Err(Error::Validation("FIX component identity still in use"));
        }
        let mut refusal = Refusal::default();
        let counted = || {
            let of_role = state.leases.values().filter(|slot| slot.role == key);
            of_role.filter(|slot| slot.closed.is_none_or(|until| until > now))
        };
        if counted().count() >= concurrent {
            // A closed session still counts for two of its heartbeats. If none has closed, one
            // has to close first, and then it counts for that long.
            let freed = counted().filter_map(|slot| slot.closed).min();
            refusal.add(freed.map_or(heartbeat * 2, |until| until.saturating_duration_since(now)));
        }
        {
            let recent = state.attempts.entry(key).or_default();
            while recent
                .front()
                .is_some_and(|at| now.duration_since(*at) >= interval)
            {
                recent.pop_front();
            }
            if recent.len() >= attempts {
                refusal.add(recent.front().map_or(interval, |at| {
                    interval.saturating_sub(now.duration_since(*at))
                }));
            }
        }
        // Reserve the lease identity before any window is charged: once the pool's
        // IP window admits, every remaining step is infallible, so no failure can
        // leave a charged attempt without its lease.
        let ticket = state.next_lease;
        let next_lease = ticket
            .checked_add(1)
            .ok_or(Error::Configuration("FIX lease identity overflow"))?;
        // The venue checks FIX connection attempts per account and per IP address
        // independently, so this attempt must also clear the pool's IP window —
        // locked after this account `State` (see `admit_fix_connection`). A
        // refusal is unsent and consumes no account attempt.
        self.spot
            .admit_fix_connection(key, attempts, interval, now, refusal)?;
        state.attempts.entry(key).or_default().push_back(now);
        state.next_lease = next_lease;
        state.leases.insert(
            ticket,
            Slot {
                component: component.as_str().into(),
                role: key,
                closed: None,
                component_until: None,
            },
        );
        Ok(Lease {
            owner: self.clone(),
            ticket,
            heartbeat,
        })
    }
}
fn role_key(role: Role) -> u8 {
    match role {
        Role::OrderEntry => 0,
        Role::DropCopy => 1,
        Role::MarketData => 2,
    }
}
impl Lease {
    pub(super) fn retire(&mut self, clean: bool) -> Result<(), Error> {
        let mut state = self
            .owner
            .state
            .lock()
            .map_err(|_| Error::Configuration("FIX account budget poisoned"))?;
        if let Some(slot) = state.leases.get_mut(&self.ticket)
            && slot.closed.is_none()
        {
            let until = Instant::now()
                .checked_add(self.heartbeat * 2)
                .ok_or(Error::Configuration("FIX lease timer range"))?;
            slot.closed = Some(until);
            slot.component_until = if clean { None } else { Some(until) };
        }
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.retire(false);
    }
}

/// The messages one session may send, in every interval a limit is known for.
///
/// The role's [documented limit](https://developers.binance.com/en/docs/products/spot/fix-api#message-limits)
/// is in force from the start. A `LimitResponse <XLR>` adds the limits it states: one for the
/// same interval replaces the earlier one, and one for another interval holds beside it. A
/// message must fit all of them.
pub(super) struct MessageBudget {
    /// When each message was sent, for as long as the longest window counts it.
    sent: VecDeque<Instant>,
    windows: BTreeMap<Duration, MessageWindow>,
}
struct MessageWindow {
    limit: usize,
    /// The use the venue stated, with the messages sent since, until a full interval after
    /// the statement: when the venue's own count resets is unknown.
    observed: Option<(Instant, usize)>,
}
impl MessageWindow {
    /// How long a message must wait for this window, or `None` if it fits now.
    ///
    /// A stated count and the messages sent hold a message independently, so the longer wait
    /// counts. Once it has passed, the message fits this window, unless another was sent or a
    /// limit was stated in between. If `reserve` leaves no room at all, no wait is long enough,
    /// and a whole interval is given.
    fn refusal(
        &self,
        interval: Duration,
        sent: &VecDeque<Instant>,
        now: Instant,
        reserve: usize,
    ) -> Option<Duration> {
        let limit = self.limit.saturating_sub(reserve);
        let stated = self
            .observed
            .filter(|(until, count)| *until > now && *count >= limit)
            .map(|(until, _)| until.saturating_duration_since(now));
        // Room comes when fewer than `limit` messages are left in the window, so the newest
        // one that has to leave it decides, and not the oldest.
        let counted = sent.len() - expired(sent, interval, now);
        let sent = (counted >= limit).then(|| {
            sent.get(sent.len() - limit).map_or(interval, |at| {
                interval.saturating_sub(now.duration_since(*at))
            })
        });
        stated.max(sent)
    }
}
/// How many of the oldest `sent` messages no longer count in a window of `interval`.
fn expired(sent: &VecDeque<Instant>, interval: Duration, now: Instant) -> usize {
    sent.partition_point(|at| now.duration_since(*at) >= interval)
}
impl MessageBudget {
    pub(super) fn new(role: Role) -> Self {
        let (limit, seconds) = match role {
            Role::OrderEntry => (10_000, 10),
            Role::DropCopy => (60, 60),
            Role::MarketData => (2000, 60),
        };
        let documented = MessageWindow {
            limit,
            observed: None,
        };
        Self {
            sent: VecDeque::new(),
            windows: BTreeMap::from([(Duration::from_secs(seconds), documented)]),
        }
    }
    pub(super) fn observe(
        &mut self,
        interval: Duration,
        count: u64,
        limit: u64,
    ) -> Result<(), Error> {
        if interval.is_zero() {
            return Err(Error::Gap("FIX message limit interval is zero"));
        }
        let limit = usize::try_from(limit).map_err(|_| Error::Gap("FIX message limit overflow"))?;
        let count = usize::try_from(count).map_err(|_| Error::Gap("FIX message count overflow"))?;
        let now = Instant::now();
        let until = now
            .checked_add(interval)
            .ok_or(Error::Gap("FIX message interval range"))?;
        let sent = self.sent.len() - expired(&self.sent, interval, now);
        self.windows.insert(
            interval,
            MessageWindow {
                limit,
                observed: Some((until, count.max(sent))),
            },
        );
        Ok(())
    }
    pub(super) fn admit(&mut self) -> Result<(), Error> {
        self.admit_reserved(0, false)
    }

    pub(super) fn admit_reserved(&mut self, reserve: usize, exit: bool) -> Result<(), Error> {
        let mut refusal = Refusal::default();
        let message = self.check_reserved(reserve, exit, &mut refusal);
        refusal.check()?;
        message.commit();
        Ok(())
    }

    /// Check one message against every window, and add the wait of each that has no room. The
    /// message may be committed only once `refusal` has been checked.
    pub(super) fn check_reserved(
        &mut self,
        reserve: usize,
        exit: bool,
        refusal: &mut Refusal,
    ) -> MessageAdmission<'_> {
        let reserve = if exit { 0 } else { reserve };
        let now = Instant::now();
        // Expiring evidence is idempotent even if the account budget later refuses.
        while self.sent.front().is_some_and(|at| {
            let age = now.duration_since(*at);
            self.windows.keys().all(|interval| age >= *interval)
        }) {
            self.sent.pop_front();
        }
        for (interval, window) in &self.windows {
            if let Some(wait) = window.refusal(*interval, &self.sent, now, reserve) {
                refusal.add(wait);
            }
        }
        MessageAdmission {
            budget: self,
            at: now,
        }
    }
}

/// Holds the exclusive message owner until the other budget accepts or refuses.
/// Dropping an uncommitted admission retains only idempotent expiration pruning.
#[must_use = "commit only after every shared budget accepts"]
pub(super) struct MessageAdmission<'a> {
    budget: &'a mut MessageBudget,
    at: Instant,
}
impl MessageAdmission<'_> {
    pub(super) fn commit(self) {
        for window in self.budget.windows.values_mut() {
            if let Some((until, count)) = &mut window.observed
                && *until > self.at
            {
                // The admission found this count below a limit, so one more fits. A count at
                // the largest number would stay there, and admit nothing.
                *count = count.saturating_add(1);
            }
        }
        self.budget.sent.push_back(self.at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccountKey, BudgetLimits, spot::Environment};
    #[tokio::test(start_paused = true)]
    async fn dropped_admission_prunes_expired_evidence_without_spending_capacity() {
        let mut budget = MessageBudget::new(Role::OrderEntry);
        budget.observe(Duration::from_secs(10), 0, 1).unwrap();
        budget.admit().unwrap();
        tokio::time::advance(Duration::from_secs(10)).await;
        {
            let mut refusal = Refusal::default();
            let _uncommitted = budget.check_reserved(0, false, &mut refusal);
            refusal.check().unwrap();
        }
        assert!(budget.sent.is_empty());
        budget.admit().unwrap();
        assert_eq!(budget.sent.len(), 1);
        assert!(matches!(budget.admit(), Err(Error::Admission { .. })));
    }

    #[tokio::test(start_paused = true)]
    async fn reserve_keeps_messages_for_cancels_and_controls_without_increasing_total_limit() {
        let mut budget = MessageBudget::new(Role::OrderEntry);
        budget.observe(Duration::from_secs(10), 0, 3).unwrap();
        budget.admit_reserved(2, false).unwrap();
        assert!(matches!(
            budget.admit_reserved(2, false),
            Err(Error::Admission { .. })
        ));
        budget.admit_reserved(2, true).unwrap();
        budget.admit().unwrap();
        assert!(matches!(
            budget.admit_reserved(2, true),
            Err(Error::Admission { .. })
        ));
        assert!(matches!(budget.admit(), Err(Error::Admission { .. })));
        tokio::time::advance(Duration::from_secs(10)).await;
        budget.admit_reserved(2, false).unwrap();
        budget.observe(Duration::from_secs(10), 0, 1).unwrap();
        assert!(matches!(
            budget.admit_reserved(2, false),
            Err(Error::Admission { .. })
        ));
        assert!(matches!(
            budget.admit_reserved(2, true),
            Err(Error::Admission { .. })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn component_and_delayed_connection_count_remain_independent() {
        let budgets = AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap());
        let heartbeat = Duration::from_secs(5);
        let id = CompId::new("SAME").unwrap();
        let mut leases = vec![];
        for _ in 0..10 {
            let mut lease = budgets.connect(Role::OrderEntry, &id, heartbeat).unwrap();
            lease.retire(true).unwrap();
            leases.push(lease);
        }
        assert!(matches!(
            budgets.connect(Role::OrderEntry, &id, heartbeat),
            Err(Error::Admission { .. })
        ));
        tokio::time::advance(heartbeat * 2).await;
        let mut lease = budgets.connect(Role::OrderEntry, &id, heartbeat).unwrap();
        lease.retire(false).unwrap();
        assert!(matches!(
            budgets.connect(Role::OrderEntry, &id, heartbeat),
            Err(Error::Validation(_))
        ));
        tokio::time::advance(heartbeat * 2).await;
        budgets.connect(Role::OrderEntry, &id, heartbeat).unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn ip_attempt_window_spans_scopes_and_preserves_account_windows() {
        let ip = Budgets::new(BudgetLimits::spot()).unwrap();
        let first = AccountBudgets::new(ip.for_account());
        let second = AccountBudgets::new(ip.for_account());
        let heartbeat = Duration::from_secs(5);
        let mut leases = vec![];
        for n in 0..10_u8 {
            leases.push(
                first
                    .connect(
                        Role::OrderEntry,
                        &CompId::new(format!("ONE{n}")).unwrap(),
                        heartbeat,
                    )
                    .unwrap(),
            );
        }
        for n in 0..5_u8 {
            leases.push(
                second
                    .connect(
                        Role::OrderEntry,
                        &CompId::new(format!("TWO{n}")).unwrap(),
                        heartbeat,
                    )
                    .unwrap(),
            );
        }
        // Neither account's own windows are full: the shared IP window refuses.
        assert!(matches!(
            second.connect(Role::OrderEntry, &CompId::new("TW10").unwrap(), heartbeat),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(30)
        ));
        {
            let state = second.state.lock().unwrap();
            assert_eq!(state.attempts[&0].len(), 5);
        }
        tokio::time::advance(Duration::from_secs(30)).await;
        leases.push(
            second
                .connect(Role::OrderEntry, &CompId::new("TW11").unwrap(), heartbeat)
                .unwrap(),
        );
    }
    #[tokio::test(start_paused = true)]
    async fn registry_scopes_of_two_keys_share_one_ip_attempt_window() {
        let pools = WeightPools::new();
        let first = AccountBudgets::with_pools_for_account(
            Environment::Production,
            &pools,
            &AccountKey::new("account-one"),
        )
        .unwrap();
        let second = AccountBudgets::with_pools_for_account(
            Environment::Production,
            &pools,
            &AccountKey::new("account-two"),
        )
        .unwrap();
        let heartbeat = Duration::from_secs(5);
        let mut leases = vec![];
        for n in 0..10_u8 {
            leases.push(
                first
                    .connect(
                        Role::OrderEntry,
                        &CompId::new(format!("ONE{n}")).unwrap(),
                        heartbeat,
                    )
                    .unwrap(),
            );
        }
        for n in 0..5_u8 {
            leases.push(
                second
                    .connect(
                        Role::OrderEntry,
                        &CompId::new(format!("TWO{n}")).unwrap(),
                        heartbeat,
                    )
                    .unwrap(),
            );
        }
        assert!(matches!(
            second.connect(Role::OrderEntry, &CompId::new("TW10").unwrap(), heartbeat),
            Err(Error::Admission { .. })
        ));
    }
    #[tokio::test(start_paused = true)]
    async fn registries_keep_independent_ip_attempt_windows() {
        let mut leases = vec![];
        let mut scopes = vec![];
        for name in ["account-one", "account-two"] {
            scopes.push(
                AccountBudgets::with_pools_for_account(
                    Environment::Production,
                    &WeightPools::new(),
                    &AccountKey::new(name),
                )
                .unwrap(),
            );
        }
        let heartbeat = Duration::from_secs(5);
        for n in 0..10_u8 {
            leases.push(
                scopes[0]
                    .connect(
                        Role::OrderEntry,
                        &CompId::new(format!("ONE{n}")).unwrap(),
                        heartbeat,
                    )
                    .unwrap(),
            );
        }
        for n in 0..6_u8 {
            // The sixteenth attempt overall still passes: each registry counts
            // its own IP.
            leases.push(
                scopes[1]
                    .connect(
                        Role::OrderEntry,
                        &CompId::new(format!("TWO{n}")).unwrap(),
                        heartbeat,
                    )
                    .unwrap(),
            );
        }
    }
    #[tokio::test(start_paused = true)]
    async fn order_entry_pressure_never_consumes_drop_copy_windows() {
        let scope = AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap());
        let heartbeat = Duration::from_secs(5);
        let mut leases = vec![];
        for n in 0..10_u8 {
            let mut lease = scope
                .connect(
                    Role::OrderEntry,
                    &CompId::new(format!("OE-{n}")).unwrap(),
                    heartbeat,
                )
                .unwrap();
            lease.retire(true).unwrap();
            leases.push(lease);
        }
        // Retired concurrency slots expire after two heartbeats; the attempts
        // stay in the 30 s windows.
        tokio::time::advance(heartbeat * 2 + Duration::from_secs(1)).await;
        for n in 0..5_u8 {
            let mut lease = scope
                .connect(
                    Role::OrderEntry,
                    &CompId::new(format!("OK{n}")).unwrap(),
                    heartbeat,
                )
                .unwrap();
            lease.retire(true).unwrap();
            leases.push(lease);
        }
        // Order entry is full on both the account and the shared IP window...
        assert!(matches!(
            scope.connect(Role::OrderEntry, &CompId::new("OE-X").unwrap(), heartbeat),
            Err(Error::Admission { .. })
        ));
        // ...while drop copy's own windows still admit.
        leases.push(
            scope
                .connect(Role::DropCopy, &CompId::new("DC-0").unwrap(), heartbeat)
                .unwrap(),
        );
    }
    #[tokio::test(start_paused = true)]
    async fn observed_message_floor_charges_control_and_survives_local_bucket_reset() {
        let mut budget = MessageBudget::new(Role::OrderEntry);
        budget.observe(Duration::from_secs(10), 2, 3).unwrap();
        budget.admit().unwrap();
        assert!(matches!(budget.admit(), Err(Error::Admission { .. })));
        tokio::time::advance(Duration::from_secs(10)).await;
        budget.admit().unwrap();
    }
    /// Spend one message, and report whether the budget admitted it.
    fn admitted(budget: &mut MessageBudget) -> bool {
        match budget.admit() {
            Ok(()) => true,
            Err(Error::Admission { .. }) => false,
            Err(error) => panic!("{error:?}"),
        }
    }
    #[tokio::test(start_paused = true)]
    async fn every_message_window_holds_until_its_own_interval_passes() {
        let day = Duration::from_hours(24);
        let second = Duration::from_secs(1);
        for stated in [[(day, 3), (second, 2)], [(second, 2), (day, 3)]] {
            let mut budget = MessageBudget::new(Role::OrderEntry);
            for (interval, limit) in stated {
                budget.observe(interval, 0, limit).unwrap();
            }
            assert!(admitted(&mut budget));
            assert!(admitted(&mut budget));
            assert!(matches!(
                budget.admit(),
                Err(Error::Admission { retry_after }) if retry_after == second
            ));
            tokio::time::advance(second).await;
            assert!(admitted(&mut budget));
            // Both are used up again once the second one is stated as full, and the longer
            // wait is the one that counts.
            budget.observe(second, 2, 2).unwrap();
            assert!(matches!(
                budget.admit(),
                Err(Error::Admission { retry_after }) if retry_after == day.saturating_sub(second)
            ));
            tokio::time::advance(day).await;
            assert!(admitted(&mut budget));
        }
    }
    #[tokio::test(start_paused = true)]
    async fn a_stated_message_window_leaves_the_documented_one_in_force() {
        let mut budget = MessageBudget::new(Role::DropCopy);
        budget.observe(Duration::from_hours(1), 0, 1000).unwrap();
        for _ in 0..60 {
            assert!(admitted(&mut budget));
        }
        assert!(!admitted(&mut budget));
        tokio::time::advance(Duration::from_mins(1)).await;
        assert!(admitted(&mut budget));
        // The same interval is the same limit, so the stated maximum replaces it.
        budget.observe(Duration::from_mins(1), 0, 2).unwrap();
        assert!(admitted(&mut budget));
        assert!(!admitted(&mut budget));
    }
    #[tokio::test(start_paused = true)]
    async fn sent_messages_count_in_each_window_for_exactly_its_interval() {
        // The documented window of this role is 10 s, shorter than the stated one.
        let mut budget = MessageBudget::new(Role::OrderEntry);
        budget.observe(Duration::from_secs(20), 0, 2).unwrap();
        tokio::time::advance(Duration::from_secs(15)).await;
        assert!(admitted(&mut budget));
        tokio::time::advance(Duration::from_secs(6)).await;
        assert!(admitted(&mut budget));
        tokio::time::advance(Duration::from_secs(6)).await;
        assert!(matches!(
            budget.admit(),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(8)
        ));
        // No earlier send is inside the window of 5 s, and later only one is inside that of 10 s.
        budget.observe(Duration::from_secs(20), 0, 10).unwrap();
        budget.observe(Duration::from_secs(5), 0, 1).unwrap();
        assert!(admitted(&mut budget));
        tokio::time::advance(Duration::from_secs(5)).await;
        budget.observe(Duration::from_secs(5), 0, 10).unwrap();
        budget.observe(Duration::from_secs(10), 0, 2).unwrap();
        assert!(admitted(&mut budget));
        assert!(!admitted(&mut budget));
    }
    #[tokio::test(start_paused = true)]
    async fn a_stated_use_below_the_messages_sent_keeps_the_higher_count() {
        let interval = Duration::from_secs(10);
        let mut budget = MessageBudget::new(Role::OrderEntry);
        assert!(admitted(&mut budget));
        tokio::time::advance(Duration::from_secs(9)).await;
        budget.observe(interval, 0, 1).unwrap();
        // The message sent first has left the window, but the venue's may still count it.
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(matches!(
            budget.admit(),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(9)
        ));
        tokio::time::advance(Duration::from_secs(9)).await;
        assert!(admitted(&mut budget));
    }
    /// The budget refuses a message, states `expected` as the wait, and admits the message
    /// after exactly that long, not a millisecond earlier.
    async fn assert_admitted_after(budget: &mut MessageBudget, reserve: usize, expected: Duration) {
        let tick = Duration::from_millis(1);
        for (wait, passes) in [(expected, expected.saturating_sub(tick)), (tick, tick)] {
            let refused = budget.admit_reserved(reserve, false);
            assert!(
                matches!(refused, Err(Error::Admission { retry_after }) if retry_after == wait),
                "{wait:?}: {refused:?}"
            );
            tokio::time::advance(passes).await;
        }
        budget.admit_reserved(reserve, false).unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn a_refusal_outlasts_the_messages_sent_after_a_stated_count() {
        let mut budget = MessageBudget::new(Role::OrderEntry);
        budget.observe(Duration::from_secs(10), 0, 2).unwrap();
        tokio::time::advance(Duration::from_secs(5)).await;
        assert!(admitted(&mut budget));
        assert!(admitted(&mut budget));
        tokio::time::advance(Duration::from_secs(1)).await;
        // The stated count lapses in 4 s, and the messages sent leave the window in 9 s.
        assert_admitted_after(&mut budget, 0, Duration::from_secs(9)).await;
    }
    #[tokio::test(start_paused = true)]
    async fn a_refusal_outlasts_the_sent_messages_of_every_window() {
        let mut budget = MessageBudget::new(Role::OrderEntry);
        for seconds in [1, 10] {
            budget.observe(Duration::from_secs(seconds), 0, 2).unwrap();
        }
        tokio::time::advance(Duration::from_secs(9)).await;
        assert!(admitted(&mut budget));
        assert!(admitted(&mut budget));
        assert_admitted_after(&mut budget, 0, Duration::from_secs(10)).await;
    }
    #[tokio::test(start_paused = true)]
    async fn a_refusal_waits_for_as_many_messages_to_expire_as_the_reserve_needs() {
        // The documented limit of this role is 60 messages in 60 s.
        let mut budget = MessageBudget::new(Role::DropCopy);
        for _ in 0..3 {
            assert!(admitted(&mut budget));
            tokio::time::advance(Duration::from_secs(10)).await;
        }
        // One message fits beside the reserve, so all three have to leave the window.
        assert_admitted_after(&mut budget, 59, Duration::from_secs(50)).await;
    }
    #[tokio::test(start_paused = true)]
    async fn a_reserve_of_the_whole_limit_gives_a_whole_interval_as_the_wait() {
        let mut budget = MessageBudget::new(Role::DropCopy);
        assert!(admitted(&mut budget));
        tokio::time::advance(Duration::from_secs(30)).await;
        assert!(matches!(
            budget.admit_reserved(60, false),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_mins(1)
        ));
        budget.admit_reserved(60, true).unwrap();
    }

    /// The scope refuses a session, states `expected` as the wait, and admits the session
    /// after exactly that long, not a millisecond earlier.
    async fn assert_connects_after(
        scope: &AccountBudgets,
        heartbeat: Duration,
        expected: Duration,
    ) {
        let component = CompId::new("NEXT").unwrap();
        let tick = Duration::from_millis(1);
        for (wait, passes) in [(expected, expected.saturating_sub(tick)), (tick, tick)] {
            let refused = scope
                .connect(Role::OrderEntry, &component, heartbeat)
                .map(drop);
            assert!(
                matches!(refused, Err(Error::Admission { retry_after }) if retry_after == wait),
                "{wait:?}: {refused:?}"
            );
            tokio::time::advance(passes).await;
        }
        scope
            .connect(Role::OrderEntry, &component, heartbeat)
            .unwrap();
    }
    fn sessions(scope: &AccountBudgets, name: &str, count: u8, heartbeat: Duration) -> Vec<Lease> {
        let connect = |n| {
            let component = CompId::new(format!("{name}{n}")).unwrap();
            scope.connect(Role::OrderEntry, &component, heartbeat)
        };
        (0..count).map(|n| connect(n).unwrap()).collect()
    }
    #[tokio::test(start_paused = true)]
    async fn a_full_role_gives_the_wait_until_the_first_closed_session_stops_counting() {
        // Each session counts for two of its own heartbeats after it closes, not for two of the
        // heartbeat that the next session asks for.
        let scope = AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap());
        let mut open = sessions(&scope, "ONE", 10, Duration::from_secs(50));
        open[3].retire(true).unwrap();
        tokio::time::advance(Duration::from_secs(10)).await;
        open[7].retire(true).unwrap();
        assert_connects_after(&scope, Duration::from_secs(5), Duration::from_secs(90)).await;
    }
    #[tokio::test(start_paused = true)]
    async fn a_refused_session_waits_for_the_longest_of_its_connection_limits() {
        let heartbeat = Duration::from_secs(5);
        let pool = Budgets::new(BudgetLimits::spot()).unwrap();
        let scope = AccountBudgets::new(pool.for_account());
        for mut lease in sessions(&scope, "ONE", 10, heartbeat) {
            lease.retire(true).unwrap();
        }
        // The IP address has spent its 15 attempts of 30 s, and the account has 10 sessions
        // that count for 10 s more.
        let other = AccountBudgets::new(pool.for_account());
        let _open = sessions(&other, "TWO", 5, heartbeat);
        assert_connects_after(&scope, heartbeat, Duration::from_secs(30)).await;
    }
}
