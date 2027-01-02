// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{Error, RateEvidence};
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::Duration,
};
use tokio::time::Instant;

type WindowCharge = (&'static str, u64, u64, u64);

#[cfg(test)]
#[path = "admission_bench.rs"]
mod admission_bench;

/// Venue-sourced initial rate limits; validated exchange information, API response
/// and account-query statements replace the fallback. The strictest subsequent
/// statement of each counted window binds.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct BudgetLimits {
    /// IP request weight per minute.
    pub weight_per_minute: u64,
    /// WebSocket API IP weight per minute, distinct from ordinary REST weight.
    pub ws_weight_per_minute: u64,
    /// Account order count per ten seconds.
    pub orders_per_ten_seconds: u64,
    /// Account order count per minute.
    pub orders_per_minute: u64,
    /// Optional account daily order limit; absent for Futures.
    pub orders_per_day: Option<u64>,
    /// Optional REST raw-request limit per five minutes.
    pub raw_requests_per_five_minutes: Option<u64>,
    /// Optional WebSocket connection-attempt limit per five minutes.
    pub connections_per_five_minutes: Option<u64>,
    /// Whether REST and WebSocket API request weight share one IP counter. When
    /// they do not, WebSocket API weight has a counter of its own; a client whose
    /// product counts it on the REST counter (COIN-M) charges REST weight instead.
    pub shared_request_weight: bool,
}
impl BudgetLimits {
    /// Binance's documented production USDⓈ-M limits (conservative schema baseline),
    /// with the WebSocket API weight counter apart from REST weight. The futures pool
    /// every USDⓈ-M and COIN-M `Config::new` draws on starts here.
    #[must_use]
    pub fn usdm() -> Self {
        Self {
            weight_per_minute: 2400,
            ws_weight_per_minute: 2400,
            orders_per_ten_seconds: 300,
            orders_per_minute: 1200,
            orders_per_day: None,
            raw_requests_per_five_minutes: None,
            connections_per_five_minutes: None,
            shared_request_weight: false,
        }
    }
    /// COIN-M's current shared UM/CM limits after the June 2026 integration, with
    /// WebSocket API weight counted on the REST counter.
    #[must_use]
    pub fn coinm() -> Self {
        Self {
            shared_request_weight: true,
            ..Self::usdm()
        }
    }
    /// The limits that production Options stated in its exchange information on 2027-01-02:
    /// 400 IP weight and 100 account orders per minute, and 30 orders per ten seconds.
    /// [General info](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info)
    /// makes that statement the authority, and the
    /// [definitions page](https://developers.binance.com/en/docs/products/derivatives-trading-options/common-definition)
    /// shows 2,400 and 1,200 per minute only to describe its format. No daily order,
    /// raw-request or connection ceiling is stated; an exchange information statement
    /// replaces or adds each window once read.
    #[must_use]
    pub fn options() -> Self {
        Self {
            weight_per_minute: 400,
            ws_weight_per_minute: 400,
            orders_per_ten_seconds: 30,
            orders_per_minute: 100,
            orders_per_day: None,
            raw_requests_per_five_minutes: None,
            connections_per_five_minutes: None,
            shared_request_weight: true,
        }
    }
    /// Portfolio Margin's independent PAPI budget: the explicit 6,000 IP weight
    /// and 1,200 account orders per minute in current General Info. This normative
    /// limit takes precedence over the older 2,400 common-definition example.
    /// <https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info>
    /// <https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/common-definition>
    #[must_use]
    pub fn portfolio_margin() -> Self {
        Self {
            weight_per_minute: 6000,
            ws_weight_per_minute: u64::MAX,
            orders_per_ten_seconds: u64::MAX,
            orders_per_minute: 1200,
            orders_per_day: None,
            raw_requests_per_five_minutes: None,
            connections_per_five_minutes: None,
            shared_request_weight: true,
        }
    }
    /// Alpha's public BAPI documentation states no numeric weight/order ceiling.
    /// No limit is invented; venue cooldowns still bind this independent pool.
    /// <https://developers.binance.com/en/docs/products/alpha/general-info>
    #[must_use]
    pub fn alpha() -> Self {
        Self::unpublished()
    }
    /// A host Binance publishes no limit for. None is invented; its own cooldowns and
    /// bans still bind.
    pub(crate) fn unpublished() -> Self {
        Self {
            weight_per_minute: u64::MAX,
            ws_weight_per_minute: u64::MAX,
            orders_per_ten_seconds: u64::MAX,
            orders_per_minute: u64::MAX,
            orders_per_day: None,
            raw_requests_per_five_minutes: None,
            connections_per_five_minutes: None,
            shared_request_weight: true,
        }
    }
    /// Spot's documented baseline; replace account limits with exchange evidence.
    /// Sources: Spot WebSocket rate limits and the March 2026 `RAW_REQUESTS` update.
    /// The order figures are the documented examples (50 per ten seconds, 160,000 a
    /// day); an exchange information statement replaces them once read.
    #[must_use]
    pub fn spot() -> Self {
        Self {
            weight_per_minute: 6000,
            ws_weight_per_minute: 6000,
            orders_per_ten_seconds: 50,
            orders_per_minute: u64::MAX,
            orders_per_day: Some(160_000),
            raw_requests_per_five_minutes: Some(300_000),
            connections_per_five_minutes: Some(300),
            shared_request_weight: true,
        }
    }
    /// Set a venue-reported IP minute weight limit.
    #[must_use]
    pub fn weight_per_minute(mut self, value: u64) -> Self {
        self.weight_per_minute = value;
        self
    }
    /// Set a venue-reported WebSocket API minute weight limit.
    #[must_use]
    pub fn ws_weight_per_minute(mut self, value: u64) -> Self {
        self.ws_weight_per_minute = value;
        self
    }
    /// Set venue-reported account order limits.
    #[must_use]
    pub fn orders(mut self, ten_seconds: u64, minute: u64) -> Self {
        self.orders_per_ten_seconds = ten_seconds;
        self.orders_per_minute = minute;
        self
    }
}

mod handshake;
mod quota;
mod refusal;
pub(crate) mod reserve;
mod retry;
mod rolling;
pub(crate) use handshake::HandshakeCharge;
pub(crate) use quota::{DownloadQuota, FundingQuota};
pub(crate) use refusal::Refusal;
pub use reserve::ExitReserve;
pub(crate) use retry::{RetryScope, RetryToken};
pub(crate) use rolling::RollingLimit;

#[derive(Clone, Copy, Default)]
pub(crate) struct Cost {
    pub rolling: Option<RollingLimit>,
    pub exit: reserve::ExitEligibility,
    /// Caller-retained venue authority, never serialized into the wire request.
    pub authority_expiry: Option<u64>,
    pub sapi: Option<super::sapi::SapiCost>,
    pub weight: u64,
    pub orders10: u64,
    pub orders60: u64,
    pub orders_day: u64,
    /// The venue still carries out the cancel of this request once the account has reached
    /// its order limit, so the wait of that limit does not refuse it.
    pub cancels_past_order_limit: bool,
    pub raw_requests: u64,
    pub connections: u64,
    pub ws_weight: u64,
    pub funding: Option<FundingQuota>,
    pub history: bool,
    pub quote: bool,
    pub download: Option<DownloadQuota>,
}
impl Cost {
    /// An attempt that places `orders` orders and costs nothing else here.
    pub(crate) fn placing(orders: u64) -> Self {
        Self {
            orders10: orders,
            orders60: orders,
            orders_day: orders,
            ..Self::default()
        }
    }
    pub(crate) fn validate_authority(self, operation: &'static str, now: u64) -> Result<(), Error> {
        if self.authority_expiry.is_some_and(|expiry| now >= expiry) {
            return Err(Error::Expired(operation));
        }
        Ok(())
    }
    /// The weight this cost charges a pool's minute weight window.
    /// REST uses `weight`; WebSocket API uses `ws_weight`.
    pub(crate) fn request_weight(&self) -> u64 {
        self.weight.max(self.ws_weight)
    }
    /// The orders this request places, in every window that counts them. Only a product whose
    /// page counts orders for each account states any.
    pub(crate) fn placements(&self) -> u64 {
        self.orders10.max(self.orders60).max(self.orders_day)
    }
}

#[derive(Default)]
pub(super) struct State {
    rolling_requests: BTreeMap<&'static str, VecDeque<u64>>,
    pub(super) exit_reserve: ExitReserve,
    // Each counter is re-derivable: release it at the end of its aligned venue interval.
    counts: BTreeMap<&'static str, (u64, u64)>,
    /// The retry timing every request of this IP pool waits for.
    retry: retry::RetryWaits,
    /// The retry timing only the orders of this account wait for.
    order_retry: retry::RetryWaits,
    /// Independent receipt-clock and venue holds on this pool.
    pub(super) holds: HoldSnapshot,
    /// Told of every unknown-timing hold and every answer without a ban.
    pub(super) hold_observer: Option<Arc<dyn HoldObserver>>,
    observed_weight: (u64, u64),
    order_windows: BTreeMap<u64, (u64, u64, u64)>,
    /// Margin venue order quotas are distinct from Spot/Futures/FIX evidence.
    pub(super) sapi_order_windows: BTreeMap<u64, (u64, u64, u64)>,
    pub(super) endpoints: BTreeMap<(&'static str, u64), (u64, u64)>,
    pub(super) endpoint_ip_requests: BTreeMap<&'static str, (u64, u64)>,
    pub(super) endpoint_cooldown: BTreeMap<&'static str, u64>,
    // The strictest limits the venue stated for this pool; the baseline stands until then.
    stated_weight_per_minute: Option<u64>,
    stated_raw_requests_per_five_minutes: Option<u64>,
    // The IP state holds common exchange-information order limits. Account
    // state holds that owner's API response/query limits; the stricter applies.
    stated_orders_per_ten_seconds: Option<u64>,
    stated_orders_per_minute: Option<u64>,
    stated_orders_per_day: Option<u64>,
}
impl State {
    /// The count of `name` in the window of `window` milliseconds holding `now`.
    fn current(&self, name: &str, window: u64, now: u64) -> u64 {
        match self.counts.get(name) {
            Some(&(bucket, count)) if bucket == now / window => count,
            _ => 0,
        }
    }
    /// The windows that `costs` charges, each with the limit that this kind of attempt has.
    fn windows<'a>(
        &'a self,
        costs: &'a [Option<WindowCharge>],
        weight_reserve: u64,
        exit: bool,
        now: u64,
    ) -> impl Iterator<Item = Window> + 'a {
        costs
            .iter()
            .flatten()
            .filter(|(_, _, _, amount)| *amount > 0)
            .map(move |&(name, interval, limit, amount)| {
                let reserve = match name {
                    "weight" => weight_reserve,
                    "raw" => self.exit_reserve.raw_requests,
                    "orders10" | "orders60" | "ordersDay" => self.exit_reserve.orders,
                    _ => 0,
                };
                Window {
                    interval,
                    amount,
                    count: self.current(name, interval, now),
                    limit: reserve::admission_limit(limit, reserve, exit),
                }
            })
    }
    /// Add the wait of each window that has no room for one more attempt of `costs`.
    fn check_windows(
        &self,
        costs: &[Option<WindowCharge>],
        weight_reserve: u64,
        exit: bool,
        now: u64,
        refusal: &mut Refusal,
    ) {
        for window in self.windows(costs, weight_reserve, exit, now) {
            let next = window.count.checked_add(window.amount);
            if next.is_none_or(|count| count > window.limit) {
                refusal.add_window(window.interval, now);
            }
        }
    }
    /// A hold of unknown length is an error of its own; a venue cooldown states its wait.
    pub(super) fn check_cooldown(&mut self, now: u64, refusal: &mut Refusal) -> Result<(), Error> {
        if self.holds.venue().is_some() {
            return Err(Error::CooldownTimingUnknown);
        }
        if self.holds.receipt_clock().is_some() {
            return Err(Error::ReceiptClockHold);
        }
        self.retry.check(now, refusal)
    }
    /// Add the wait of an order of this account while the venue's order limit makes it wait.
    pub(super) fn check_order_wait(
        &mut self,
        cost: Cost,
        now: u64,
        refusal: &mut Refusal,
    ) -> Result<(), Error> {
        if cost.placements() == 0 {
            return Ok(());
        }
        // The check also forgets ended waits, which every request that can add one has to do.
        let mut wait = Refusal::default();
        let checked = self.order_retry.check(now, &mut wait);
        if cost.cancels_past_order_limit {
            return Ok(());
        }
        *refusal = refusal.and(wait);
        checked
    }
}

/// One aligned window that an attempt is charged to.
struct Window {
    interval: u64,
    amount: u64,
    count: u64,
    limit: u64,
}

/// FIX connection attempts one IP scope has admitted, per role window. Binance
/// checks the Spot FIX connection limits per account and per IP address
/// independently, and FIX shares them with FIX SBE
/// (<https://github.com/binance/binance-spot-api-docs/blob/master/fix-api.md#connection-limits>,
/// 2025-04-21 changelog notice).
#[derive(Default)]
struct FixAttempts {
    windows: BTreeMap<u8, VecDeque<Instant>>,
}

/// Shared venue budgets. Clones share both IP and account evidence.
///
/// Keep one IP owner per venue budget scope and derive account owners with
/// `for_account`; constructing independent budgets on the same IP undercounts traffic.
#[derive(Clone)]
pub struct Budgets {
    pub(super) ip: Arc<Mutex<State>>,
    ws_ip: Arc<Mutex<State>>,
    fix_ip: Arc<Mutex<FixAttempts>>,
    pub(super) account: Arc<Mutex<State>>,
    limits: Arc<BudgetLimits>,
    key: Option<PoolKey>,
    // This client's WebSocket API weight and evidence belong to the REST counter.
    ws_on_rest: bool,
}
impl std::fmt::Debug for Budgets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Budgets(shared IP/account)")
    }
}
impl Budgets {
    /// Construct an explicit venue budget scope. It belongs to no registry, so a
    /// configuration given it reports no [`PoolKey`].
    ///
    /// # Errors
    /// Refuses zero budgets.
    pub fn new(limits: BudgetLimits) -> Result<Self, Error> {
        if limits.ws_weight_per_minute == 0
            || limits.weight_per_minute == 0
            || limits.orders_per_ten_seconds == 0
            || limits.orders_per_minute == 0
            || limits.orders_per_day == Some(0)
            || limits.raw_requests_per_five_minutes == Some(0)
            || limits.connections_per_five_minutes == Some(0)
        {
            return Err(Error::Configuration("zero rate budget"));
        }
        Ok(Self {
            ip: Arc::default(),
            ws_ip: Arc::default(),
            fix_ip: Arc::default(),
            account: Arc::default(),
            ws_on_rest: limits.shared_request_weight,
            limits: Arc::new(limits),
            key: None,
        })
    }
    /// A distinct account sharing this IP budget. Reuse this returned owner for
    /// every client and credential that accesses that same account.
    #[must_use]
    pub fn for_account(&self) -> Self {
        Self {
            ip: self.ip.clone(),
            ws_ip: self.ws_ip.clone(),
            fix_ip: self.fix_ip.clone(),
            account: Arc::default(),
            limits: self.limits.clone(),
            key: self.key,
            ws_on_rest: self.ws_on_rest,
        }
    }
    /// This owner for a client whose WebSocket API weight the venue counts on the
    /// REST weight counter: that weight, its refunds and its `rateLimits` evidence
    /// go to REST weight. Where the pool also keeps a WebSocket API counter, that
    /// counter is still charged.
    pub(crate) fn websocket_weight_on_rest(mut self) -> Self {
        self.ws_on_rest = true;
        self
    }
    /// Lock the IP state and then the account state, the order every path keeps.
    fn ip_and_account(&self) -> Result<(MutexGuard<'_, State>, MutexGuard<'_, State>), Error> {
        let ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        let account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        Ok((ip, account))
    }
    /// The venue pool this owner was drawn from; `None` for an explicit owner.
    pub(crate) fn pool_key(&self) -> Option<PoolKey> {
        self.key
    }
    fn ip_cost(&self, ip: &State, c: Cost) -> [Option<WindowCharge>; 5] {
        let weight = if self.ws_on_rest {
            c.request_weight()
        } else {
            c.weight
        };
        let (weight_limit, _) = self.weight_limit(ip);
        [
            Some(("weight", 60_000, weight_limit, weight)),
            self.raw_request_limit(ip)
                .map(|(limit, _)| ("raw", 300_000, limit, c.raw_requests)),
            self.limits
                .connections_per_five_minutes
                .map(|limit| ("connections", 300_000, limit, c.connections)),
            c.funding.map(FundingQuota::window),
            c.history.then_some(("history", 300_000, 1000, 1)),
        ]
    }
    fn ws_cost(&self, ws: &State, c: Cost) -> [Option<WindowCharge>; 1] {
        [Some((
            "weight",
            60_000,
            self.ws_weight_limit(ws).0,
            if self.limits.shared_request_weight {
                0
            } else {
                c.ws_weight
            },
        ))]
    }
    /// Charge one attempt to every budget that counts it.
    ///
    /// # Errors
    /// Refuses with the longest wait that any of them needs, and then charges none.
    pub(crate) fn admit(&self, c: Cost, now: u64) -> Result<(), Error> {
        match c.sapi {
            Some(cost) => self.admit_sapi(cost, c, now),
            None => self.admit_native(c, now, None, Refusal::default()),
        }
    }
    /// Count the orders of `cost` that another transport sends. `refusal` is what its own
    /// budgets say of the same attempt; if they refuse it, nothing is charged here either.
    pub(crate) fn admit_placements(
        &self,
        cost: Cost,
        now: u64,
        refusal: Refusal,
    ) -> Result<(), Error> {
        self.admit_native(cost, now, None, refusal)
    }
    fn admit_native(
        &self,
        c: Cost,
        now: u64,
        handshake: Option<&mut HandshakeCharge>,
        mut refusal: Refusal,
    ) -> Result<(), Error> {
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        let mut ws_ip = self
            .ws_ip
            .lock()
            .map_err(|_| Error::Configuration("WS IP budget poisoned"))?;
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        ip.check_cooldown(now, &mut refusal)?;
        account.check_order_wait(c, now, &mut refusal)?;
        account.check_rolling(c.rolling, now, &mut refusal)?;
        let ip_cost = self.ip_cost(&ip, c);
        let ws_cost = self.ws_cost(&ws_ip, c);
        let [orders10, orders60, orders_day] = self.order_limits(&ip, &account);
        let placements = c.placements();
        // Count placements in every aligned window, including a window whose
        // ceiling the venue may state later. Product request costs identify the
        // placement count; they do not determine which stated windows apply.
        let account_cost = [
            Some(("orders10", 10_000, orders10.0, placements)),
            Some(("orders60", 60_000, orders60.0, placements)),
            Some(("ordersDay", 86_400_000, orders_day.0, placements)),
            c.quote.then_some(("quoteHour", 3_600_000, 360, 1)),
            c.quote.then_some(("quoteDay", 86_400_000, 500, 1)),
        ];
        let exit = c.exit.is_eligible();
        check_order_windows(&account, placements, now, exit, &mut refusal)?;
        let monthly = monthly_download(&account, c.download, now, &mut refusal)?;
        for (state, costs, weight_reserve) in [
            (&ip, ip_cost.as_slice(), ip.exit_reserve.request_weight),
            (
                &ws_ip,
                ws_cost.as_slice(),
                ws_ip.exit_reserve.websocket_weight,
            ),
            (&account, account_cost.as_slice(), 0),
        ] {
            state.check_windows(costs, weight_reserve, exit, now, &mut refusal);
        }
        refusal.check()?;
        for (state, costs) in [
            (&mut ip, ip_cost.as_slice()),
            (&mut ws_ip, ws_cost.as_slice()),
            (&mut account, account_cost.as_slice()),
        ] {
            for &(name, window, _, amount) in costs.iter().flatten() {
                let counter = state.counts.entry(name).or_default();
                if counter.0 != now / window {
                    *counter = (now / window, 0);
                }
                counter.1 = counter
                    .1
                    .checked_add(amount)
                    .ok_or(Error::Configuration("budget overflow"))?;
            }
        }
        charge_order_windows(&mut account, placements, now)?;
        if let Some((key, bucket)) = monthly {
            let current = account.counts.entry(key).or_default();
            if current.0 != bucket {
                *current = (bucket, 0);
            }
            current.1 = current
                .1
                .checked_add(1)
                .ok_or(Error::Configuration("budget overflow"))?;
        }
        account.charge_rolling(c.rolling, now);
        if let Some(handshake) = handshake {
            handshake.record(&ip_cost, &ws_cost);
        }
        Ok(())
    }
    /// Count one FIX connection attempt against the IP window shared by every
    /// FIX scope of this owner's pool, per role. The venue checks this window
    /// independently of the account's own; a refused attempt charges nothing
    /// here and the account windows stay the caller's.
    ///
    /// Lock order: callers hold their account `State` and then this `fix_ip`
    /// window; nothing acquires an account `State` while holding `fix_ip`.
    ///
    /// `refusal` is what the account's own windows say of the same attempt.
    ///
    /// # Errors
    /// Refuses with [`Error::Admission`] and the longest wait once the documented IP attempt
    /// count is reached or the account refuses.
    pub(crate) fn admit_fix_connection(
        &self,
        role: u8,
        attempts: usize,
        interval: Duration,
        now: Instant,
        mut refusal: Refusal,
    ) -> Result<(), Error> {
        let mut ip = self
            .fix_ip
            .lock()
            .map_err(|_| Error::Configuration("FIX IP budget poisoned"))?;
        let recent = ip.windows.entry(role).or_default();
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
        refusal.check()?;
        recent.push_back(now);
        Ok(())
    }
    // FIX LimitResponse uses explicit interval/count/max, independently of HTTP headers.
    // Hold a counter floor for a full interval after observation: no reset origin is guessed.
    pub(crate) fn observe_order_window(
        &self,
        window: u64,
        count: u64,
        limit: u64,
        now: u64,
    ) -> Result<(), Error> {
        if window == 0 {
            return Err(Error::Gap("FIX order limit interval is zero"));
        }
        let until = now
            .checked_add(window)
            .ok_or(Error::Gap("FIX order limit interval overflow"))?;
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        let previous = account
            .order_windows
            .get(&window)
            .filter(|(expiry, _, _)| *expiry > now)
            .map_or(0, |(_, count, _)| *count);
        account
            .order_windows
            .insert(window, (until, count.max(previous), limit));
        Ok(())
    }
    // Refund only venue-documented successful zero-weight operations, never below evidence.
    pub(crate) fn refund_weight(
        &self,
        amount: u64,
        now: u64,
        websocket: bool,
    ) -> Result<(), Error> {
        let owner = if websocket && !self.ws_on_rest {
            &self.ws_ip
        } else {
            &self.ip
        };
        let mut state = owner
            .lock()
            .map_err(|_| Error::Configuration("weight owner poisoned"))?;
        let bucket = now / 60_000;
        let floor = if state.observed_weight.0 == bucket {
            state.observed_weight.1
        } else {
            0
        };
        if let Some(current) = state.counts.get_mut("weight")
            && current.0 == bucket
        {
            current.1 = current.1.saturating_sub(amount).max(floor);
        }
        Ok(())
    }
    pub(crate) fn observe(&self, e: &RateEvidence, now: u64, websocket: bool) -> Result<(), Error> {
        self.observe_scoped(e, now, websocket, RetryScope::Address)
            .map(drop)
    }
    /// Apply a reply's counters, and hold whoever `scope` names for its retry timing. The token
    /// names that wait.
    pub(crate) fn observe_scoped(
        &self,
        e: &RateEvidence,
        now: u64,
        websocket: bool,
        scope: RetryScope,
    ) -> Result<Option<RetryToken>, Error> {
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        // The pool is shared, so its wait does not depend on the other owners' state.
        let mut wait = None;
        if let (Some(delay), RetryScope::Address) = (e.retry_after, scope) {
            wait = Some(ip.retry.add_dated(now, delay));
        }
        let mut ws_ip = self
            .ws_ip
            .lock()
            .map_err(|_| Error::Configuration("WS IP budget poisoned"))?;
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        if let (Some(delay), RetryScope::AccountOrders) = (e.retry_after, scope) {
            wait = Some(account.order_retry.add_dated(now, delay));
        }
        for (name, count) in &e.counters {
            let (state, key, window) = match name.as_str() {
                "x-mbx-used-weight-1m" => (
                    if websocket && !self.ws_on_rest {
                        &mut ws_ip
                    } else {
                        &mut ip
                    },
                    "weight",
                    60_000,
                ),
                "x-mbx-order-count-10s" => (&mut account, "orders10", 10_000),
                "x-mbx-order-count-1m" => (&mut account, "orders60", 60_000),
                "x-mbx-order-count-1d" => (&mut account, "ordersDay", 86_400_000),
                _ => continue,
            };
            if key == "weight" {
                if state.observed_weight.0 != now / window {
                    state.observed_weight = (now / window, 0);
                }
                state.observed_weight.1 = state.observed_weight.1.max(*count);
            }
            let current = state.counts.entry(key).or_default();
            if current.0 != now / window {
                *current = (now / window, 0);
            }
            current.1 = current.1.max(*count);
        }
        if let Some(stated) = e.stated_weight_per_minute {
            // A WebSocket reply's `rateLimits` states its window's limit alongside
            // the count. Like exchange information, two statements leave the
            // stricter one standing, and the same REST/WS routing applies.
            let state = if websocket && !self.ws_on_rest {
                &mut ws_ip
            } else {
                &mut ip
            };
            state.stated_weight_per_minute = Some(
                state
                    .stated_weight_per_minute
                    .map_or(stated, |current: u64| current.min(stated)),
            );
        }
        Ok(wait)
    }
}

/// One `rateLimits` entry of a venue's exchange information, as stated.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StatedLimit<'a> {
    pub kind: Option<&'a str>,
    pub interval: Option<&'a str>,
    pub interval_num: Option<i64>,
    pub limit: Option<i64>,
}

impl Budgets {
    /// Adopt the minute request weight, five-minute raw-request and ten-second,
    /// minute and daily `ORDERS` limits a venue reply states, for every client of this
    /// IP owner. An `ORDERS` figure is the venue's per-account limit: every account
    /// owner of the pool, keyed or not, counts its own orders against it. The stricter of successive or duplicate
    /// statements binds. Other
    /// windows are not counted here and are not adopted.
    ///
    /// # Errors
    /// A counted window stated without a positive limit is refused as a gap and
    /// leaves the owner's limits unchanged.
    pub(crate) fn adopt_stated<'a>(
        &self,
        stated: impl IntoIterator<Item = StatedLimit<'a>>,
    ) -> Result<(), Error> {
        self.adopt_stated_transport(stated, false, OrderLimitScope::Pool)
    }

    fn adopt_stated_transport<'a>(
        &self,
        stated: impl IntoIterator<Item = StatedLimit<'a>>,
        websocket: bool,
        orders_scope: OrderLimitScope,
    ) -> Result<(), Error> {
        let mut weight = None;
        let mut raw = None;
        let mut orders10 = None;
        let mut orders60 = None;
        let mut orders_day = None;
        for entry in stated {
            let slot = match (entry.kind, entry.interval, entry.interval_num) {
                (Some("REQUEST_WEIGHT"), Some("MINUTE"), Some(1)) => &mut weight,
                (Some("RAW_REQUESTS"), Some("MINUTE"), Some(5)) => &mut raw,
                (Some("ORDERS"), Some("SECOND"), Some(10)) => &mut orders10,
                (Some("ORDERS"), Some("MINUTE"), Some(1)) => &mut orders60,
                (Some("ORDERS"), Some("DAY"), Some(1)) => &mut orders_day,
                _ => continue,
            };
            let limit = entry
                .limit
                .and_then(|limit| u64::try_from(limit).ok())
                .filter(|limit| *limit > 0)
                .ok_or(Error::Gap("stated rate limit without a positive limit"))?;
            // Two statements of one window: the stricter binds.
            *slot = Some(slot.map_or(limit, |current: u64| current.min(limit)));
        }
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        let mut ws_ip = self
            .ws_ip
            .lock()
            .map_err(|_| Error::Configuration("WS IP budget poisoned"))?;
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        let weight_owner = if websocket && !self.ws_on_rest {
            &mut *ws_ip
        } else {
            &mut *ip
        };
        merge_limit(&mut weight_owner.stated_weight_per_minute, weight);
        merge_limit(&mut ip.stated_raw_requests_per_five_minutes, raw);
        let orders_owner = match orders_scope {
            OrderLimitScope::Pool => &mut *ip,
            OrderLimitScope::Account => &mut *account,
        };
        for (statement, current) in [
            (orders10, &mut orders_owner.stated_orders_per_ten_seconds),
            (orders60, &mut orders_owner.stated_orders_per_minute),
            (orders_day, &mut orders_owner.stated_orders_per_day),
        ] {
            merge_limit(current, statement);
        }
        Ok(())
    }
}

/// Public exchange information describes common limits; authenticated statements
/// describe the account owner whose order usage they report.
#[derive(Clone, Copy)]
enum OrderLimitScope {
    Pool,
    Account,
}

/// Keep the stricter venue statement; the documented fallback is replaced once.
fn merge_limit(current: &mut Option<u64>, statement: Option<u64>) {
    if let Some(stated) = statement {
        *current = Some(current.map_or(stated, |previous| previous.min(stated)));
    }
}

impl Budgets {
    /// Validate the complete response's counted limits before adopting any.
    /// Account query counts are handled separately, on the requesting owner only.
    pub(crate) fn adopt_response_limits(
        &self,
        envelope: Option<&serde_json::Value>,
        account_query: Option<&serde_json::Value>,
        websocket: bool,
    ) -> Result<(), Error> {
        let mut entries = Vec::new();
        for value in [envelope, account_query].into_iter().flatten() {
            entries.extend(response_limit_statements(value, true)?);
        }
        self.adopt_stated_transport(entries, websocket, OrderLimitScope::Account)
    }
    /// PAPI account rate-limit queries state limits without Spot's count field.
    pub(crate) fn adopt_portfolio_order_limits(
        &self,
        value: &serde_json::Value,
    ) -> Result<(), Error> {
        let entries = response_limit_statements(value, false)?;
        if entries.iter().any(|entry| {
            entry.kind != Some("ORDERS")
                || entry.interval != Some("MINUTE")
                || entry.interval_num != Some(1)
        }) {
            return Err(Error::Gap("Portfolio Margin order-limit kind required"));
        }
        self.adopt_stated_transport(entries, false, OrderLimitScope::Account)
    }
}

fn response_limit_statements(
    value: &serde_json::Value,
    counted: bool,
) -> Result<Vec<StatedLimit<'_>>, Error> {
    let array = value
        .as_array()
        .ok_or(Error::Gap("rate limits array required"))?;
    array
        .iter()
        .filter(|entry| {
            // The venue's uncounted sentinel (`limit: -1, count: -1`, recorded
            // on COIN-M WebSocket API replies in
            // tests/fixtures/demo-coinm-ws-order-echo-2026-12-12.json) states
            // that this window does not count the request; it is not a
            // malformed statement and adopts nothing.
            !(entry.get("limit").and_then(serde_json::Value::as_i64) == Some(-1)
                && entry.get("count").and_then(serde_json::Value::as_i64) == Some(-1))
        })
        .map(|entry| {
            let statement = StatedLimit {
                kind: entry
                    .get("rateLimitType")
                    .and_then(serde_json::Value::as_str),
                interval: entry.get("interval").and_then(serde_json::Value::as_str),
                interval_num: entry.get("intervalNum").and_then(serde_json::Value::as_i64),
                limit: entry.get("limit").and_then(serde_json::Value::as_i64),
            };
            if statement.kind.is_none()
                || statement.interval.is_none()
                || statement.interval_num.is_none_or(|number| number <= 0)
            {
                return Err(Error::Gap("rate limit window identity required"));
            }
            if counted
                && entry
                    .get("count")
                    .and_then(serde_json::Value::as_u64)
                    .is_none()
            {
                return Err(Error::Gap("rate limit count required"));
            }
            Ok(statement)
        })
        .collect()
}

/// The venue IP limit a client's requests count against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum VenuePool {
    /// Portfolio Margin's independent PAPI limits.
    PortfolioMargin,
    /// Alpha's public BAPI routes, independent of signed trading products.
    Alpha,
    /// Spot's own IP limits, which Margin's WebSocket API also counts against
    /// (<https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#ip-limits>).
    Spot,
    /// SAPI's independent endpoint IP scopes, shared by Wallet, Convert, Margin
    /// and Sub Account REST (<https://developers.binance.com/en/docs/products/wallet/general-info>).
    Sapi,
    /// USDⓈ-M and COIN-M, which share one IP weight limit and one
    /// `X-MBX-USED-WEIGHT-1M` counter
    /// (<https://developers.binance.info/docs/derivatives/coin-margined-futures/Important-CM-UM-Integration-Notice>, A.3).
    /// Its holds also govern Margin's v2 user-data stream, which the USDⓈ-M stream host serves.
    Futures,
    /// Options' EAPI IP limit, independent of Spot, SAPI and Futures
    /// (<https://developers.binance.com/en/docs/products/derivatives-trading-options/common-definition>).
    Options,
    /// The Margin risk stream host, `margin-stream.binance.com`. Binance does not publish
    /// which limit covers it, or that it shares one with another host, so only that
    /// host's own refusals hold this pool
    /// (<https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream>).
    MarginRisk,
}

/// The environment whose venue hosts count a pool's traffic.
///
/// Demo and production are served by distinct hosts with their own counters, so
/// they never share a pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum PoolEnvironment {
    /// The venue's demo environment.
    Demo,
    /// The venue's production environment.
    Production,
}

/// Which venue IP limit a client draws on: one pool of one environment.
///
/// Clients reporting equal keys count against the same venue limit, so a caller
/// pacing several clients can group them by key. A configuration given an explicit
/// [`Budgets`] owner reports no key: that owner is not a venue pool's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub struct PoolKey {
    /// The venue limit counted.
    pub pool: VenuePool,
    /// The environment counted.
    pub environment: PoolEnvironment,
}
impl PoolKey {
    /// Name the pool `pool` in `environment`.
    #[must_use]
    pub const fn new(pool: VenuePool, environment: PoolEnvironment) -> Self {
        Self { pool, environment }
    }
}

/// One IP weight pool per venue pool and environment: Spot, Options, USDⓈ-M with
/// COIN-M together, SAPI endpoint scopes, and the holds of the Margin risk stream host.
/// `Config::new` draws on the process's registry; a registry built here is independent
/// of it and of every other.
///
/// The registry also keeps one account owner per venue pool, environment and
/// [`AccountKey`] for configurations drawn with a key; an unkeyed configuration gets
/// an account owner of its own. A Spot FIX account scope drawn with a key is kept
/// the same way and is built on that key's Spot account owner.
///
/// A registry owns no clock. Clients drawn from one registry must be given one clock:
/// the same `Arc<dyn Clock>`, or wall time for all. Each client charges the pool's
/// fixed, aligned venue windows at the instant its own `Config::clock` reports, so
/// clients with different clocks charge different windows of one pool.
#[derive(Default)]
pub struct WeightPools {
    pools: Mutex<Registry>,
}
#[derive(Default)]
struct Registry {
    ip: BTreeMap<PoolKey, Budgets>,
    accounts: BTreeMap<(PoolKey, AccountKey), Budgets>,
    fix: BTreeMap<(PoolKey, AccountKey), crate::spot::fix::AccountBudgets>,
}
impl std::fmt::Debug for WeightPools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WeightPools")
    }
}
impl WeightPools {
    /// An empty registry, independent of the process's.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn process() -> &'static Self {
        static PROCESS: OnceLock<WeightPools> = OnceLock::new();
        PROCESS.get_or_init(Self::new)
    }
    /// A budget counting IP traffic against `pool` in `environment`. Its account
    /// owner is the one this registry keeps for `account` in that pool, or its own
    /// when no key is given. The pool starts at its [`BudgetLimits`] baseline.
    pub(crate) fn draw(
        &self,
        pool: VenuePool,
        environment: PoolEnvironment,
        account: Option<&AccountKey>,
    ) -> Result<Budgets, Error> {
        let mut registry = self
            .pools
            .lock()
            .map_err(|_| Error::Configuration("weight pools poisoned"))?;
        let key = PoolKey::new(pool, environment);
        let root = if let Some(root) = registry.ip.get(&key) {
            root.clone()
        } else {
            let mut root = match pool {
                VenuePool::Spot => Budgets::new(BudgetLimits::spot())?,
                VenuePool::Futures => Budgets::new(BudgetLimits::usdm())?,
                VenuePool::Sapi => Budgets::sapi()?,
                VenuePool::Options => Budgets::new(BudgetLimits::options())?,
                VenuePool::PortfolioMargin => Budgets::new(BudgetLimits::portfolio_margin())?,
                VenuePool::Alpha => Budgets::new(BudgetLimits::alpha())?,
                VenuePool::MarginRisk => Budgets::new(BudgetLimits::unpublished())?,
            };
            root.key = Some(key);
            registry.ip.insert(key, root.clone());
            root
        };
        let Some(account) = account else {
            return Ok(root.for_account());
        };
        Ok(registry
            .accounts
            .entry((key, account.clone()))
            .or_insert_with(|| root.for_account())
            .clone())
    }
    /// The Spot FIX account scope this registry keeps for `account` in
    /// `environment`. It is built on the Spot account owner [`Self::draw`] returns
    /// for that key, so its sessions share order counts with the key's Spot clients
    /// and the pool's IP state, and every scope drawn for the key shares one set of
    /// FIX connection limits.
    pub(crate) fn draw_fix(
        &self,
        environment: PoolEnvironment,
        account: &AccountKey,
    ) -> Result<crate::spot::fix::AccountBudgets, Error> {
        let spot = self.draw(VenuePool::Spot, environment, Some(account))?;
        let mut registry = self
            .pools
            .lock()
            .map_err(|_| Error::Configuration("weight pools poisoned"))?;
        Ok(registry
            .fix
            .entry((PoolKey::new(VenuePool::Spot, environment), account.clone()))
            .or_insert_with(|| crate::spot::fix::AccountBudgets::new(spot))
            .clone())
    }
}

/// An observed order window at `now`: when it ends, and its count. One that has ended starts
/// again at the next order, because the venue's own reset is not known.
fn order_window(
    window: u64,
    (until, count, _): (u64, u64, u64),
    now: u64,
) -> Result<(u64, u64), Error> {
    if until > now {
        return Ok((until, count));
    }
    now.checked_add(window)
        .map(|until| (until, 0))
        .ok_or(Error::Configuration("order window overflow"))
}

fn check_order_windows(
    account: &State,
    amount: u64,
    now: u64,
    exit: bool,
    refusal: &mut Refusal,
) -> Result<(), Error> {
    if amount == 0 {
        return Ok(());
    }
    for (&window, &counter) in &account.order_windows {
        let (until, count) = order_window(window, counter, now)?;
        let limit = reserve::admission_limit(counter.2, account.exit_reserve.orders, exit);
        if count.checked_add(amount).is_none_or(|next| next > limit) {
            refusal.add_millis(until - now);
        }
    }
    Ok(())
}

fn charge_order_windows(account: &mut State, amount: u64, now: u64) -> Result<(), Error> {
    if amount == 0 {
        return Ok(());
    }
    for (&window, counter) in &mut account.order_windows {
        let (until, count) = order_window(window, *counter, now)?;
        let next = count
            .checked_add(amount)
            .ok_or(Error::Configuration("order window overflow"))?;
        *counter = (until, next, counter.2);
    }
    Ok(())
}

fn monthly_download(
    account: &State,
    quota: Option<DownloadQuota>,
    now: u64,
    refusal: &mut Refusal,
) -> Result<Option<(&'static str, u64)>, Error> {
    let Some(quota) = quota else {
        return Ok(None);
    };
    let seconds =
        i64::try_from(now / 1000).map_err(|_| Error::Configuration("calendar timestamp"))?;
    let date = Timestamp::from_second(seconds)
        .map_err(|_| Error::Configuration("calendar timestamp"))?
        .to_zoned_datetime(TimeZone::UTC)
        .date();
    let month = u64::try_from(date.month()).map_err(|_| Error::Configuration("calendar month"))?;
    let bucket = u64::try_from(date.year())
        .map_err(|_| Error::Configuration("calendar year"))?
        .checked_mul(12)
        .and_then(|v| v.checked_add(month))
        .ok_or(Error::Configuration("calendar overflow"))?;
    let (key, limit) = quota.per_month();
    let current = account.counts.get(key).copied().unwrap_or_default();
    if current.0 == bucket && current.1 >= limit {
        let next = date
            .first_of_month()
            .checked_add(1.month())
            .and_then(|date| date.to_zoned_datetime(TimeZone::UTC))
            .map_err(|_| Error::Configuration("calendar"))?
            .timestamp()
            .as_second();
        let delay = u64::try_from(
            next.checked_sub(seconds)
                .ok_or(Error::Configuration("calendar overflow"))?,
        )
        .map_err(|_| Error::Configuration("calendar overflow"))?;
        refusal.add(Duration::from_secs(delay));
    }
    Ok(Some((key, bucket)))
}

mod account;
mod hold;
mod usage;
pub use account::AccountKey;
pub(crate) use hold::ReceiptRetry;
pub use hold::{HoldCause, HoldControl, HoldEvent, HoldObserver, HoldSnapshot, HoldToken};
pub use usage::{AccountUsage, LimitSource, PoolUsage, WindowUsage};

fn retry_delay_millis(delay: Duration) -> u64 {
    u64::try_from(delay.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod capacity_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core_trading::spot;
    use crate::{
        Clock, Credentials, Decimal, Outcome, RateEvidence, ResponseMeta, Symbol, TimeUnit,
        TransportFailure,
    };
    use std::sync::Arc;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::oneshot,
        task::JoinHandle,
        time::Instant,
    };

    struct FixedClock;

    impl Clock for FixedClock {
        fn now_millis(&self) -> Result<u64, Error> {
            Ok(1_700_000_001_000)
        }
    }

    struct HeldHttp {
        url: String,
        seen: oneshot::Receiver<String>,
        headers: oneshot::Sender<()>,
        body: oneshot::Sender<()>,
        task: JoinHandle<()>,
    }

    async fn held_http_response() -> HeldHttp {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (seen_tx, seen) = oneshot::channel();
        let (headers, header_release) = oneshot::channel();
        let (body, body_release) = oneshot::channel();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                    let header = String::from_utf8(request[..end].to_vec()).unwrap();
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|value| value.parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            seen_tx.send(String::from_utf8(request).unwrap()).unwrap();
            header_release.await.unwrap();
            let payload = r#"{"orderId":7,"clientOrderId":"fixture-order"}"#;
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-MBX-USED-WEIGHT-1M: 42\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(headers.as_bytes()).await.unwrap();
            body_release.await.unwrap();
            let _ = stream.write_all(payload.as_bytes()).await;
        });
        HeldHttp {
            url,
            seen,
            headers,
            body,
            task,
        }
    }

    /// Make every later use of the IP budget fail.
    pub(crate) fn poison_ip(budgets: &Budgets) {
        let owner = budgets.ip.clone();
        let poisoned = std::thread::spawn(move || {
            let _guard = owner.lock().unwrap();
            panic!("synthetic poisoned rate owner");
        });
        assert!(poisoned.join().is_err());
    }

    fn spot_client(url: &str, budgets: &Budgets) -> spot::RestClient {
        let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(url)
            .unwrap()
            .clock(Arc::new(FixedClock))
            .budgets(budgets.clone())
            .credentials(Credentials::hmac("fixture-key", "fixture-secret").unwrap());
        spot::RestClient::new(config).unwrap()
    }

    fn new_order() -> spot::rest_requests::NewOrder {
        spot::rest_requests::NewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::new(1, 3))
            .new_client_order_id(spot::ClientOrderId::new("fixture-order").unwrap())
    }

    /// The venue has the order, whatever this client can still record. The owner that lost the
    /// evidence refuses every later request itself.
    fn assert_accepted_and_then_refused(
        answer: Result<crate::Response<spot::rest_models::NewOrderResponse>, Error>,
        budgets: &Budgets,
    ) {
        let answer = answer.unwrap();
        assert_eq!(answer.data.order_id, 7);
        assert_eq!(answer.meta.status, 200);
        assert_eq!(
            answer.meta.client_order_ids["newClientOrderId"],
            "fixture-order"
        );
        assert_eq!(answer.meta.rates.counters["x-mbx-used-weight-1m"], 42);
        assert!(matches!(
            budgets.admit(Cost::default(), 1_700_000_001_000),
            Err(Error::Configuration(_))
        ));
    }

    #[tokio::test]
    async fn a_rate_owner_poisoned_after_the_headers_does_not_replace_the_answer() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let fixture = held_http_response().await;
        let client = spot_client(&fixture.url, &budgets);
        let pending = tokio::spawn(async move {
            client
                .new_order(&new_order(), Instant::now() + Duration::from_secs(10))
                .await
        });
        let sent = fixture.seen.await.unwrap();
        assert!(sent.starts_with("POST /api/v3/order"));
        assert!(sent.contains("newClientOrderId=fixture-order"));
        fixture.headers.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if budgets
                    .usage(1_700_000_001_000)
                    .unwrap()
                    .request_weight
                    .used
                    >= 42
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("client must observe response headers");
        poison_ip(&budgets);
        fixture.body.send(()).unwrap();
        assert_accepted_and_then_refused(pending.await.unwrap(), &budgets);
        fixture.task.await.unwrap();
    }

    #[tokio::test]
    async fn a_rate_owner_poisoned_before_the_headers_does_not_replace_the_answer() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let fixture = held_http_response().await;
        let client = spot_client(&fixture.url, &budgets);
        let pending = tokio::spawn(async move {
            client
                .new_order(&new_order(), Instant::now() + Duration::from_secs(10))
                .await
        });
        let sent = fixture.seen.await.unwrap();
        assert!(sent.starts_with("POST /api/v3/order"));
        poison_ip(&budgets);
        fixture.headers.send(()).unwrap();
        fixture.body.send(()).unwrap();
        assert_accepted_and_then_refused(pending.await.unwrap(), &budgets);
        fixture.task.await.unwrap();
    }

    #[test]
    fn poisoned_rate_owner_on_order_query_tail_keeps_read_evidence() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let client = spot_client("http://127.0.0.1:1", &budgets);
        let meta = ResponseMeta {
            time_unit: TimeUnit::Milliseconds,
            client_order_ids: BTreeMap::new(),
            status: 200,
            operation: "rateLimitOrder",
            rates: RateEvidence {
                counters: BTreeMap::from([("x-mbx-order-count-10s".to_owned(), 7)]),
                ..RateEvidence::default()
            },
        };
        poison_ip(&budgets);
        let error = client
            .inner
            .observe_query_rates(&meta, 1_700_000_001_000)
            .unwrap_err();
        assert!(matches!(error, Error::Transport {
            operation: "rateLimitOrder",
            outcome: Outcome::ReadFailed,
            failure: Some(TransportFailure::RateEvidenceFailed),
            meta: Some(retained),
            ..
        } if *retained == meta));
    }

    #[test]
    fn fix_order_floor_is_shared_and_does_not_guess_the_venue_reset_origin() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        budgets.observe_order_window(10_000, 2, 2, 9000).unwrap();
        let order = Cost {
            orders10: 1,
            orders60: 1,
            orders_day: 1,
            ..Cost::default()
        };
        assert!(matches!(
            budgets.clone().admit(order, 10_001),
            Err(Error::Admission { .. })
        ));
        budgets.admit(order, 19_000).unwrap();
        budgets.admit(order, 19_000).unwrap();
        assert!(matches!(
            budgets.admit(order, 19_000),
            Err(Error::Admission { .. })
        ));
    }

    #[test]
    fn sub_millisecond_cooldown_cannot_authorize_an_early_attempt() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let evidence = RateEvidence {
            retry_after: Some(Duration::from_micros(1)),
            ..RateEvidence::default()
        };
        budgets.observe(&evidence, 1000, true).unwrap();
        assert!(matches!(
            budgets.admit(Cost::default(), 1000),
            Err(Error::Admission { .. })
        ));
        budgets.admit(Cost::default(), 1001).unwrap();
    }

    #[test]
    fn release_clears_the_unknown_timing_ban_and_keeps_a_known_cooldown() {
        let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
        let known = RateEvidence {
            retry_after: Some(Duration::from_mins(1)),
            ..RateEvidence::default()
        };
        budgets.observe(&known, 1000, false).unwrap();
        budgets.observe_ban(418, &RateEvidence::default()).unwrap();
        assert!(matches!(
            budgets.admit(Cost::default(), 2000),
            Err(Error::CooldownTimingUnknown)
        ));

        budgets.for_account().release_unknown_ban().unwrap();

        assert!(matches!(
            budgets.admit(Cost::default(), 2000),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(59)
        ));
        budgets.admit(Cost::default(), 61_000).unwrap();
    }

    #[test]
    fn rest_ws_ip_scopes_are_distinct_but_account_orders_are_shared() {
        let budget = Budgets::new(
            BudgetLimits::usdm()
                .weight_per_minute(1)
                .ws_weight_per_minute(1)
                .orders(1, 1),
        )
        .unwrap();
        budget
            .admit(
                Cost {
                    weight: 1,
                    ..Cost::default()
                },
                1000,
            )
            .unwrap();
        budget
            .admit(
                Cost {
                    ws_weight: 1,
                    ..Cost::default()
                },
                1000,
            )
            .unwrap();
        assert!(
            budget
                .admit(
                    Cost {
                        weight: 1,
                        ..Cost::default()
                    },
                    1000
                )
                .is_err()
        );
        // Refused combined admission consumes no account order slot.
        assert!(
            budget
                .admit(
                    Cost {
                        weight: 1,
                        orders10: 1,
                        orders60: 1,
                        ..Cost::default()
                    },
                    1000
                )
                .is_err()
        );
        budget
            .admit(
                Cost {
                    orders10: 1,
                    orders60: 1,
                    ..Cost::default()
                },
                1000,
            )
            .unwrap();
        assert!(
            budget
                .clone()
                .admit(
                    Cost {
                        orders10: 1,
                        ..Cost::default()
                    },
                    1000
                )
                .is_err()
        );
        budget
            .for_account()
            .admit(
                Cost {
                    orders10: 1,
                    orders60: 1,
                    ..Cost::default()
                },
                1000,
            )
            .unwrap();
        budget
            .admit(
                Cost {
                    weight: 1,
                    ws_weight: 1,
                    orders10: 1,
                    orders60: 1,
                    ..Cost::default()
                },
                60_000,
            )
            .unwrap();
    }

    #[test]
    fn portfolio_limit_adoption_is_atomic_and_keeps_existing_usage() {
        let budgets = WeightPools::new()
            .draw(
                VenuePool::PortfolioMargin,
                PoolEnvironment::Production,
                None,
            )
            .unwrap();
        let cost = Cost {
            orders60: 1,
            ..Cost::default()
        };
        budgets.admit(cost, 1_700_000_001_000).unwrap();
        assert!(
            budgets
                .adopt_portfolio_order_limits(&serde_json::json!([
                    {"rateLimitType":"ORDERS","interval":"MINUTE","intervalNum":1,"limit":1},
                    {"rateLimitType":"ORDERS","interval":"DAY","intervalNum":1,"limit":0}
                ]))
                .is_err()
        );
        budgets.admit(cost, 1_700_000_001_000).unwrap();
        budgets
            .adopt_portfolio_order_limits(&serde_json::json!([
                {"rateLimitType":"ORDERS","interval":"MINUTE","intervalNum":1,"limit":2}
            ]))
            .unwrap();
        assert!(matches!(
            budgets.admit(cost, 1_700_000_001_000),
            Err(Error::Admission { .. })
        ));
    }

    #[test]
    fn monthly_download_jobs_reset_at_calendar_month_not_elapsed_30_days() {
        let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
        let january = 1_769_817_600_000; // 2026-01-31T00:00:00Z
        let february = january + 86_400_000;
        for _ in 0..10 {
            budgets
                .admit(
                    Cost {
                        download: Some(DownloadQuota::Orders),
                        ..Cost::default()
                    },
                    january,
                )
                .unwrap();
        }
        assert!(
            matches!(budgets.admit(Cost {download: Some(DownloadQuota::Orders),..Cost::default()},january),Err(Error::Admission {retry_after}) if retry_after==Duration::from_hours(24))
        );
        budgets
            .admit(
                Cost {
                    download: Some(DownloadQuota::Orders),
                    ..Cost::default()
                },
                february,
            )
            .unwrap();
        for _ in 0..5 {
            budgets
                .admit(
                    Cost {
                        download: Some(DownloadQuota::Trades),
                        ..Cost::default()
                    },
                    february,
                )
                .unwrap();
        }
        assert!(
            budgets
                .admit(
                    Cost {
                        download: Some(DownloadQuota::Trades),
                        ..Cost::default()
                    },
                    february
                )
                .is_err()
        );
        budgets
            .admit(
                Cost {
                    download: Some(DownloadQuota::FuturesTransactions),
                    ..Cost::default()
                },
                february,
            )
            .unwrap();
    }

    #[test]
    fn funding_history_and_conversion_apply_their_additional_venue_limits() {
        let budgets = Budgets::new(BudgetLimits::usdm()).unwrap();
        for _ in 0..500 {
            budgets
                .admit(
                    Cost {
                        funding: Some(FundingQuota::Shared),
                        ..Cost::default()
                    },
                    1000,
                )
                .unwrap();
        }
        assert!(
            budgets
                .admit(
                    Cost {
                        funding: Some(FundingQuota::Shared),
                        ..Cost::default()
                    },
                    1000
                )
                .is_err()
        );
        budgets
            .admit(
                Cost {
                    funding: Some(FundingQuota::Shared),
                    ..Cost::default()
                },
                300_000,
            )
            .unwrap();
        for _ in 0..360 {
            budgets
                .admit(
                    Cost {
                        quote: true,
                        ..Cost::default()
                    },
                    1000,
                )
                .unwrap();
        }
        assert!(
            budgets
                .admit(
                    Cost {
                        quote: true,
                        ..Cost::default()
                    },
                    1000
                )
                .is_err()
        );
        budgets
            .admit(
                Cost {
                    quote: true,
                    ..Cost::default()
                },
                3_600_000,
            )
            .unwrap();
    }
}
