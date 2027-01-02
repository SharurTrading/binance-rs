// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! SAPI endpoint budgets: Wallet/Convert/Margin/Sub Account general-info defines independent
//! endpoint counters, IP 12,000/minute or UID 180,000/minute.
use super::{Budgets, Cost, Error, Operation, RateEvidence, WeightScope, rate::Refusal};
use std::time::Duration;
#[derive(Clone, Copy)]
pub(crate) struct SapiCost {
    pub(in crate::core) endpoint: &'static str,
    pub(in crate::core) weight: SapiWeight,
    pub(in crate::core) requests_per_second: Option<u64>,
    /// Additional per-IP request cap, independent of the endpoint weight scope.
    pub(in crate::core) requests_per_minute: Option<u64>,
}

/// The documented scopes one request is charged to. Binance documents some
/// endpoints with an IP weight and a UID weight at once.
#[derive(Clone, Copy)]
pub(in crate::core) enum SapiWeight {
    /// Charged to the IP scope alone.
    Ip(u64),
    /// Charged to the account scope alone.
    Uid(u64),
    /// Charged to both scopes, or to neither when either refuses.
    IpAndUid { ip: u64, uid: u64 },
}

impl SapiWeight {
    fn in_scope(self, uid: bool) -> Option<u64> {
        match (self, uid) {
            (Self::Ip(weight) | Self::IpAndUid { ip: weight, .. }, false)
            | (Self::Uid(weight) | Self::IpAndUid { uid: weight, .. }, true) => Some(weight),
            (Self::Ip(_), true) | (Self::Uid(_), false) => None,
        }
    }
}

impl SapiCost {
    /// The charge of `weight`, which a product may vary with the parameters. Its scope is the
    /// operation's own, so a product cannot state another one.
    pub(crate) fn new(op: &Operation, weight: u64) -> Result<Self, Error> {
        if weight == 0 {
            return Err(Error::Configuration("missing SAPI endpoint weight"));
        }
        Ok(Self {
            endpoint: op.path,
            weight: match op.scope {
                WeightScope::Ip => SapiWeight::Ip(weight),
                WeightScope::Uid => SapiWeight::Uid(weight),
                WeightScope::IpAndUid { uid } => SapiWeight::IpAndUid { ip: weight, uid },
            },
            requests_per_second: op.requests_per_second,
            requests_per_minute: op.requests_per_minute,
        })
    }

    /// One scope's `(window, limit, amount)` charges; empty when the scope is not drawn on.
    fn windows(self, uid: bool) -> impl Iterator<Item = (u64, u64, u64)> {
        let weight = self
            .weight
            .in_scope(uid)
            .map(|weight| (60_000, if uid { 180_000 } else { 12_000 }, weight));
        // A per-second cap is counted once, by account wherever the request has a UID
        // weight. Its window is one 1000 ms bucket, the pinned unit of the provider's
        // `x-requests-per-second` annotation.
        let capped = uid == self.weight.in_scope(true).is_some();
        let requests = self
            .requests_per_second
            .filter(|_| capped)
            .map(|limit| (1000, limit, 1));
        weight.into_iter().chain(requests)
    }
}

fn check_endpoint_scope(
    state: &super::rate::State,
    cost: SapiCost,
    uid: bool,
    exit: bool,
    now: u64,
    refusal: &mut Refusal,
) {
    if cost.weight.in_scope(uid).is_none() {
        return;
    }
    if let Some(&until) = state.endpoint_cooldown.get(cost.endpoint)
        && now < until
    {
        refusal.add_millis(until - now);
    }
    for (window, limit, amount) in cost.windows(uid) {
        let (bucket, count) = state
            .endpoints
            .get(&(cost.endpoint, window))
            .copied()
            .unwrap_or_default();
        let count = if bucket == now / window { count } else { 0 };
        let reserve = if window == 60_000 {
            state.exit_reserve.sapi_weight
        } else {
            state.exit_reserve.sapi_requests
        };
        let limit = super::rate::reserve::admission_limit(limit, reserve, exit);
        if amount > 0 && count.checked_add(amount).is_none_or(|v| v > limit) {
            refusal.add_window(window, now);
        }
    }
}

fn charge_endpoint_scope(
    state: &mut super::rate::State,
    cost: SapiCost,
    uid: bool,
    now: u64,
) -> Result<(), Error> {
    for (window, _, amount) in cost.windows(uid) {
        let current = state.endpoints.entry((cost.endpoint, window)).or_default();
        if current.0 != now / window {
            *current = (now / window, 0);
        }
        current.1 = current
            .1
            .checked_add(amount)
            .ok_or(Error::Configuration("SAPI budget overflow"))?;
    }
    Ok(())
}

fn check_order_admission(
    account: &super::rate::State,
    placements: u64,
    now: u64,
    exit: bool,
    refusal: &mut Refusal,
) -> Result<(), Error> {
    if placements > 0 && account.sapi_order_windows.is_empty() {
        return Err(Error::Configuration(
            "Margin order quota authority required",
        ));
    }
    for (&window, &(bucket, count, limit)) in &account.sapi_order_windows {
        let count = if bucket == now / window { count } else { 0 };
        let limit = super::rate::reserve::admission_limit(limit, account.exit_reserve.orders, exit);
        if placements > 0 && count.checked_add(placements).is_none_or(|v| v > limit) {
            refusal.add_window(window, now);
        }
    }
    Ok(())
}

fn check_endpoint_ip_requests(
    ip: &super::rate::State,
    cost: SapiCost,
    exit: bool,
    now: u64,
    refusal: &mut Refusal,
) -> Result<(), Error> {
    if let Some(limit) = cost.requests_per_minute {
        if limit == 0 {
            return Err(Error::Configuration("zero SAPI request cap"));
        }
        let (bucket, count) = ip
            .endpoint_ip_requests
            .get(cost.endpoint)
            .copied()
            .unwrap_or_default();
        let limit =
            super::rate::reserve::admission_limit(limit, ip.exit_reserve.sapi_requests, exit);
        let count = if bucket == now / 60_000 { count } else { 0 };
        if count >= limit {
            refusal.add_window(60_000, now);
        }
    }
    Ok(())
}

impl Budgets {
    pub(crate) fn admit_sapi(&self, cost: SapiCost, attempt: Cost, now: u64) -> Result<(), Error> {
        // Same lock order as aggregate admission. Validate both authorities before
        // charging either; a UID weight reservation cannot bypass an IP request cap.
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("SAPI budget poisoned"))?;
        let exit = attempt.exit.is_eligible();
        let mut refusal = Refusal::default();
        ip.check_cooldown(now, &mut refusal)?;
        account.check_order_wait(attempt, now, &mut refusal)?;
        account.check_rolling(attempt.rolling, now, &mut refusal)?;
        let placements = attempt.placements();
        check_order_admission(&account, placements, now, exit, &mut refusal)?;
        check_endpoint_ip_requests(&ip, cost, exit, now, &mut refusal)?;
        // Every scope is checked before any is charged.
        check_endpoint_scope(&ip, cost, false, exit, now, &mut refusal);
        check_endpoint_scope(&account, cost, true, exit, now, &mut refusal);
        refusal.check()?;
        charge_endpoint_scope(&mut ip, cost, false, now)?;
        charge_endpoint_scope(&mut account, cost, true, now)?;
        if cost.requests_per_minute.is_some() {
            let current = ip.endpoint_ip_requests.entry(cost.endpoint).or_default();
            if current.0 != now / 60_000 {
                *current = (now / 60_000, 0);
            }
            current.1 = current
                .1
                .checked_add(1)
                .ok_or(Error::Configuration("SAPI request budget overflow"))?;
        }
        if placements > 0 {
            for (&window, current) in &mut account.sapi_order_windows {
                if current.0 != now / window {
                    current.0 = now / window;
                    current.1 = 0;
                }
                current.1 = current
                    .1
                    .checked_add(placements)
                    .ok_or(Error::Configuration("Margin order budget overflow"))?;
            }
        }
        account.charge_rolling(attempt.rolling, now);
        Ok(())
    }
    /// Install native Margin order quotas only after validating the entire observation.
    pub(crate) fn observe_sapi_order_windows(
        &self,
        windows: &[(u64, u64, u64)],
        now: u64,
    ) -> Result<(), Error> {
        if windows.is_empty()
            || windows
                .iter()
                .any(|(window, _, limit)| *window == 0 || *limit == 0)
        {
            return Err(Error::Validation("missing Margin order quota evidence"));
        }
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        let mut observed = std::collections::BTreeMap::<u64, (u64, u64)>::new();
        for &(window, count, limit) in windows {
            let entry = observed.entry(window).or_insert((count, limit));
            entry.0 = entry.0.max(count);
            entry.1 = entry.1.min(limit);
        }
        for (window, (count, limit)) in observed {
            let previous = account
                .sapi_order_windows
                .get(&window)
                .filter(|(bucket, _, _)| *bucket == now / window)
                .map_or(0, |(_, count, _)| *count);
            account
                .sapi_order_windows
                .insert(window, (now / window, count.max(previous), limit));
        }
        Ok(())
    }
    pub(crate) fn observe_cost(
        &self,
        cost: Cost,
        e: &RateEvidence,
        now: u64,
        status: u16,
    ) -> Result<Option<super::rate::RetryToken>, Error> {
        self.observe_ban(status, e)?;
        let address = super::rate::RetryScope::Address;
        let Some(cost) = cost.sapi else {
            return self.observe_scoped(e, now, false, address);
        };
        if status == 418 {
            self.observe(e, now, false)?;
        }
        for (uid, owner) in [(false, &self.ip), (true, &self.account)] {
            let mut state = owner
                .lock()
                .map_err(|_| Error::Configuration("SAPI budget poisoned"))?;
            let header = if uid {
                "x-sapi-used-uid-weight-1m"
            } else {
                "x-sapi-used-ip-weight-1m"
            };
            if let Some(&count) = e.counters.get(header) {
                let current = state.endpoints.entry((cost.endpoint, 60_000)).or_default();
                if current.0 != now / 60_000 {
                    *current = (now / 60_000, 0);
                }
                current.1 = current.1.max(count);
            }
            // The reply does not say which scope of a two-scope request it ran out of.
            if cost.weight.in_scope(uid).is_some()
                && let Some(delay) = e.retry_after
            {
                // Venue retry timing is never dropped and never narrowed. An
                // unrepresentable delay saturates at the widest one; erroring here
                // would discard an answer the venue has already sent.
                let delay = u64::try_from(delay.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX);
                let until = now.saturating_add(delay);
                let current = state.endpoint_cooldown.entry(cost.endpoint).or_default();
                *current = (*current).max(until);
            }
        }
        let mut account = self
            .account
            .lock()
            .map_err(|_| Error::Configuration("account budget poisoned"))?;
        for (name, &count) in &e.counters {
            let Some(interval) = name.strip_prefix("x-mbx-order-count-") else {
                continue;
            };
            let unit = match interval.as_bytes().last() {
                Some(b's') => 1000_u64,
                Some(b'm') => 60_000,
                Some(b'h') => 3_600_000,
                Some(b'd') => 86_400_000,
                _ => continue, // Unknown header evidence remains in ResponseMeta.
            };
            let Some(window) = interval
                .get(..interval.len().saturating_sub(1))
                .and_then(|n| n.parse::<u64>().ok())
                .and_then(|n| n.checked_mul(unit))
                .filter(|window| *window > 0)
            else {
                continue;
            };
            if let Some(current) = account.sapi_order_windows.get_mut(&window) {
                if current.0 != now / window {
                    current.0 = now / window;
                    current.1 = 0;
                }
                current.1 = current.1.max(count);
            }
        }
        Ok(None)
    }
}

/// Configuration for production SAPI REST products; no documented demo fallback.
/// Callers own credentials, time, IP/account budget scopes, and the async runtime.
#[derive(Clone)]
pub struct Config {
    pub(crate) rest: url::Url,
    pub(crate) credentials: Option<super::Credentials>,
    pub(crate) clock: std::sync::Arc<dyn super::Clock>,
    pub(crate) budgets: Budgets,
    pub(crate) timeout: Duration,
    pub(crate) proxy: Option<reqwest::Proxy>,
}
impl Config {
    /// Configure the documented production SAPI host without network I/O.
    /// Uses the process SAPI IP pool with a distinct account owner; use
    /// [`Config::new_for_account`] to share the same account across clients.
    ///
    /// # Errors
    /// Returns invalid endpoint or budget configuration errors.
    pub fn new() -> Result<Self, Error> {
        Self::with_pools(super::WeightPools::process())
    }
    /// Select an explicit SAPI IP pool registry, keeping a distinct account owner.
    ///
    /// # Errors
    /// Returns endpoint or budget configuration failures.
    pub fn with_pools(pools: &super::WeightPools) -> Result<Self, Error> {
        Self::drawn(pools, None)
    }
    /// Configure the production SAPI host like [`Config::new`], with the account
    /// owner the process's registry keeps for `account` in the SAPI pool: every
    /// Wallet, Convert, Margin and Sub Account configuration given an equal key shares its UID
    /// weight and Margin order windows, while the IP scopes stay the pool's.
    ///
    /// # Errors
    /// Returns invalid endpoint or budget configuration errors.
    pub fn new_for_account(account: &super::AccountKey) -> Result<Self, Error> {
        Self::with_pools_for_account(super::WeightPools::process(), account)
    }
    /// Configure like [`Config::new_for_account`], drawing both the IP scopes and the
    /// keyed account owner from `pools` instead of the process's registry.
    ///
    /// # Errors
    /// Returns endpoint or budget configuration failures.
    pub fn with_pools_for_account(
        pools: &super::WeightPools,
        account: &super::AccountKey,
    ) -> Result<Self, Error> {
        Self::drawn(pools, Some(account))
    }
    fn drawn(
        pools: &super::WeightPools,
        account: Option<&super::AccountKey>,
    ) -> Result<Self, Error> {
        Ok(Self {
            rest: super::validate_url("https://api.binance.com", false)?,
            credentials: None,
            clock: std::sync::Arc::new(super::SystemClock),
            budgets: pools.draw(
                super::VenuePool::Sapi,
                super::PoolEnvironment::Production,
                account,
            )?,
            timeout: Duration::from_secs(10),
            proxy: None,
        })
    }
    /// Attach caller-acquired signing credentials.
    #[must_use]
    pub fn credentials(mut self, value: super::Credentials) -> Self {
        self.credentials = Some(value);
        self
    }
    /// Inject a millisecond clock for signing, expiry and endpoint quotas.
    ///
    /// Clients sharing one [`WeightPools`](crate::WeightPools) registry must share one
    /// clock (the same `Arc<dyn Clock>`, or wall time for all): each charges the pool's
    /// fixed, aligned windows at the instant its own clock reports.
    #[must_use]
    pub fn clock(mut self, value: std::sync::Arc<dyn super::Clock>) -> Self {
        self.clock = value;
        self
    }
    /// The venue pool this configuration's clients draw on, the production SAPI
    /// pool; `None` once [`Config::budgets`] replaces it with an explicit owner.
    #[must_use]
    pub fn pool_key(&self) -> Option<super::PoolKey> {
        self.budgets.pool_key()
    }
    /// Clear an IP ban the venue gave no timing for, on the SAPI pool this
    /// configuration's clients draw on. Every Wallet, Convert, Margin and Sub Account client of the
    /// pool is admitted again; a known `Retry-After` cooldown still holds. See
    /// [`Budgets::release_unknown_ban`].
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn release_unknown_ban(&self) -> Result<(), Error> {
        self.budgets.release_unknown_ban()
    }
    /// Get a credential-free handle for this configuration's IP pool holds.
    #[must_use]
    pub fn hold_control(&self) -> crate::HoldControl {
        self.budgets.hold_control()
    }

    /// Install the observer of holds of unknown length on the pool this
    /// configuration's clients draw on; see [`Budgets::set_hold_observer`](crate::Budgets::set_hold_observer).
    ///
    /// # Errors
    /// Returns a configuration error if the pool's lock is poisoned.
    pub fn set_hold_observer(
        &self,
        observer: std::sync::Arc<dyn crate::HoldObserver>,
    ) -> Result<(), Error> {
        self.budgets.set_hold_observer(observer)
    }
    /// Replace reserve policy on the shared SAPI IP and account owners.
    ///
    /// Default configuration construction never resets this policy.
    /// See [`Budgets::set_exit_reserve`] for quota units and sharing semantics.
    ///
    /// # Errors
    /// Returns a configuration error if a budget mutex is poisoned.
    pub fn set_exit_reserve(&self, reserve: crate::ExitReserve) -> Result<(), Error> {
        self.budgets.set_exit_reserve(reserve)
    }

    /// Share IP/UID scopes across every Wallet/Convert/Margin/Sub Account client for this account.
    #[must_use]
    pub fn budgets(mut self, value: Budgets) -> Self {
        self.budgets = value;
        self
    }
    /// Set the single-attempt transport timeout.
    ///
    /// # Errors
    /// Refuses a zero or unrepresentable timeout.
    pub fn timeout(mut self, value: Duration) -> Result<Self, Error> {
        if value.is_zero() || self.clock.monotonic_now().checked_add(value).is_none() {
            return Err(Error::Configuration("zero or unrepresentable timeout"));
        }
        self.timeout = value;
        Ok(self)
    }
    /// Override the endpoint with TLS or an exact loopback fixture host.
    ///
    /// # Errors
    /// Refuses insecure remote hosts and URL credentials.
    pub fn rest_url(mut self, value: &str) -> Result<Self, Error> {
        self.rest = super::validate_url(value, false)?;
        Ok(self)
    }
    /// Use an explicit proxy; ambient proxy settings are ignored.
    #[must_use]
    pub fn http_proxy(mut self, value: reqwest::Proxy) -> Self {
        self.proxy = Some(value);
        self
    }
}
impl Budgets {
    /// Create SAPI endpoint scopes. Endpoint contracts govern every admission;
    /// legacy Spot/Futures aggregate counters are not charged by SAPI requests.
    /// `for_account` preserves the shared IP owner and creates a distinct UID owner.
    ///
    /// # Errors
    /// Returns configuration errors when constructing the shared owners.
    pub fn sapi() -> Result<Self, Error> {
        Self::new(super::BudgetLimits {
            weight_per_minute: u64::MAX,
            ws_weight_per_minute: u64::MAX,
            orders_per_ten_seconds: u64::MAX,
            orders_per_minute: u64::MAX,
            orders_per_day: None,
            raw_requests_per_five_minutes: None,
            connections_per_five_minutes: None,
            // SAPI has no WebSocket API, so no separate WebSocket window exists
            // to report; like Options, this owner has one request-weight window.
            shared_request_weight: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sapi_orders_require_authority_and_refuse_without_partial_weight_charge() {
        let budgets = Budgets::sapi().unwrap();
        let cost = SapiCost {
            endpoint: "/sapi/v1/margin/order",
            weight: SapiWeight::Uid(6),
            requests_per_second: None,
            requests_per_minute: None,
        };
        let order = Cost {
            orders10: 1,
            ..Cost::default()
        };
        assert!(matches!(
            budgets.admit_sapi(cost, order, 120_000),
            Err(Error::Configuration(_))
        ));
        assert!(budgets.account.lock().unwrap().endpoints.is_empty());
        budgets
            .observe_sapi_order_windows(&[(10_000, 0, 1)], 120_000)
            .unwrap();
        budgets.admit_sapi(cost, order, 120_001).unwrap();
        let clone = budgets.clone();
        assert!(matches!(
            clone.admit_sapi(cost, order, 120_002),
            Err(Error::Admission { .. })
        ));
        assert_eq!(
            budgets.account.lock().unwrap().endpoints[&(cost.endpoint, 60_000)].1,
            6
        );
        let other = budgets.for_account();
        assert!(matches!(
            other.admit_sapi(cost, order, 120_002),
            Err(Error::Configuration(_))
        ));
        // Invalid observations never replace valid evidence or partly install quotas.
        for unusable in [&[][..], &[(60_000, 0, 100), (0, 0, 1)], &[(60_000, 0, 0)]] {
            assert!(matches!(
                budgets.observe_sapi_order_windows(unusable, 120_003),
                Err(Error::Validation(_))
            ));
        }
        assert_eq!(budgets.account.lock().unwrap().sapi_order_windows.len(), 1);
        let evidence = RateEvidence {
            counters: [("x-mbx-order-count-10s".into(), 1)].into(),
            ..RateEvidence::default()
        };
        budgets.admit_sapi(cost, order, 130_000).unwrap();
        budgets
            .observe_cost(
                Cost {
                    sapi: Some(cost),
                    ..order
                },
                &evidence,
                140_000,
                200,
            )
            .unwrap();
        assert!(matches!(
            budgets.admit_sapi(cost, order, 140_001),
            Err(Error::Admission { .. })
        ));
    }

    #[test]
    fn uid_weight_and_ip_request_cap_are_independent_and_atomic() {
        let budgets = Budgets::sapi().unwrap();
        let cost = SapiCost {
            endpoint: "/sapi/v1/margin/max-leverage",
            weight: SapiWeight::Uid(3000),
            requests_per_second: None,
            requests_per_minute: Some(1),
        };
        budgets.admit_sapi(cost, Cost::default(), 120_000).unwrap();
        let other_account = budgets.for_account();
        assert!(matches!(
            other_account.admit_sapi(cost, Cost::default(), 120_001),
            Err(Error::Admission { .. })
        ));
        assert!(other_account.account.lock().unwrap().endpoints.is_empty());
        let account = budgets.account.lock().unwrap();
        assert_eq!(account.endpoints[&(cost.endpoint, 60_000)].1, 3000);
        drop(account);
        budgets.admit_sapi(cost, Cost::default(), 180_000).unwrap();
    }
    #[test]
    fn runtime_reserve_sapi_replacement_preserves_uid_weight_and_shared_request_usage() {
        let budgets = Budgets::sapi().unwrap();
        let sibling = budgets.clone();
        let other = budgets.for_account();
        let cost = SapiCost {
            endpoint: "synthetic-runtime",
            weight: SapiWeight::Uid(1),
            requests_per_second: Some(4),
            requests_per_minute: Some(4),
        };
        budgets.admit_sapi(cost, Cost::default(), 0).unwrap();
        budgets
            .set_exit_reserve(
                crate::ExitReserve::default()
                    .sapi_weight(179_999)
                    .sapi_requests(3),
            )
            .unwrap();
        assert!(matches!(
            sibling.admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        assert!(matches!(
            other.admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        other
            .admit_sapi(
                SapiCost {
                    requests_per_minute: None,
                    ..cost
                },
                Cost::default(),
                0,
            )
            .unwrap();
        sibling
            .set_exit_reserve(
                crate::ExitReserve::default()
                    .sapi_weight(179_998)
                    .sapi_requests(2),
            )
            .unwrap();
        budgets.admit_sapi(cost, Cost::default(), 0).unwrap();
        assert!(matches!(
            sibling.admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        budgets
            .set_exit_reserve(crate::ExitReserve::default())
            .unwrap();
        sibling.admit_sapi(cost, Cost::default(), 0).unwrap();
        sibling.admit_sapi(cost, Cost::default(), 0).unwrap();
        assert!(matches!(
            budgets.admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        assert!(matches!(
            other.admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        assert!(matches!(
            budgets.admit_sapi(
                SapiCost {
                    requests_per_second: None,
                    requests_per_minute: None,
                    weight: SapiWeight::Uid(179_997),
                    ..cost
                },
                Cost::default(),
                0
            ),
            Err(Error::Admission { .. })
        ));
    }

    #[test]
    fn endpoint_reserve_uses_native_ip_uid_scopes_and_preserves_atomic_order_admission() {
        let budgets = Budgets::sapi().unwrap();
        budgets
            .set_exit_reserve(crate::ExitReserve {
                sapi_weight: 1,
                orders: 1,
                ..crate::ExitReserve::default()
            })
            .unwrap();
        let cost = SapiCost {
            endpoint: "/sapi/v1/margin/order",
            weight: SapiWeight::Ip(11_999),
            requests_per_second: None,
            requests_per_minute: None,
        };
        budgets.admit_sapi(cost, Cost::default(), 0).unwrap();
        let one = SapiCost {
            weight: SapiWeight::Ip(1),
            ..cost
        };
        assert!(matches!(
            budgets.for_account().admit_sapi(one, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        // Same endpoint text in the UID scope remains an independent counter.
        budgets
            .admit_sapi(
                SapiCost {
                    weight: SapiWeight::Uid(11_999),
                    ..cost
                },
                Cost::default(),
                0,
            )
            .unwrap();
        budgets
            .admit_sapi(
                one,
                Cost {
                    exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                    ..Cost::default()
                },
                0,
            )
            .unwrap();
        assert!(matches!(
            budgets.admit_sapi(
                one,
                Cost {
                    exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                    ..Cost::default()
                },
                0
            ),
            Err(Error::Admission { .. })
        ));
        budgets
            .observe_sapi_order_windows(&[(2000, 0, 2)], 0)
            .unwrap();
        let order = Cost {
            orders10: 1,
            ..Cost::default()
        };
        let uid = SapiCost {
            weight: SapiWeight::Uid(1),
            ..one
        };
        budgets.admit_sapi(uid, order, 0).unwrap();
        let before = budgets.account.lock().unwrap().endpoints[&(cost.endpoint, 60_000)].1;
        assert!(matches!(
            budgets.admit_sapi(uid, order, 0),
            Err(Error::Admission { .. })
        ));
        assert_eq!(
            budgets.account.lock().unwrap().endpoints[&(cost.endpoint, 60_000)].1,
            before
        );
        // Zero-order cancellation isn't blocked by the spent ordinary order quota.
        budgets
            .admit_sapi(
                uid,
                Cost {
                    exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                    ..Cost::default()
                },
                0,
            )
            .unwrap();
    }

    #[test]
    fn endpoint_request_reserve_and_cooldown_remain_shared_and_counted() {
        let budgets = Budgets::sapi().unwrap();
        budgets
            .set_exit_reserve(crate::ExitReserve {
                sapi_requests: 1,
                ..crate::ExitReserve::default()
            })
            .unwrap();
        let cost = SapiCost {
            endpoint: "synthetic-shared",
            weight: SapiWeight::Uid(1),
            requests_per_second: Some(2),
            requests_per_minute: Some(2),
        };
        budgets.admit_sapi(cost, Cost::default(), 0).unwrap();
        assert!(matches!(
            budgets.clone().admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        // IP minute request cap applies to a distinct UID owner too.
        assert!(matches!(
            budgets.for_account().admit_sapi(cost, Cost::default(), 0),
            Err(Error::Admission { .. })
        ));
        budgets
            .admit_sapi(
                cost,
                Cost {
                    exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                    ..Cost::default()
                },
                0,
            )
            .unwrap();
        assert!(matches!(
            budgets.admit_sapi(
                cost,
                Cost {
                    exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                    ..Cost::default()
                },
                0
            ),
            Err(Error::Admission { .. })
        ));
        budgets
            .observe(
                &RateEvidence {
                    retry_after: Some(Duration::from_millis(1)),
                    ..RateEvidence::default()
                },
                60_000,
                false,
            )
            .unwrap();
        assert!(matches!(
            budgets.admit_sapi(
                cost,
                Cost {
                    exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                    ..Cost::default()
                },
                60_000
            ),
            Err(Error::Admission { .. })
        ));
        budgets.admit_sapi(cost, Cost::default(), 60_001).unwrap();
    }

    const BOTH_SCOPES: SapiCost = SapiCost {
        endpoint: "synthetic-both-scopes",
        weight: SapiWeight::IpAndUid { ip: 1, uid: 360 },
        requests_per_second: None,
        requests_per_minute: None,
    };

    /// The weight spent in the current minute, as `(IP, account)`.
    fn spent(budgets: &Budgets) -> (u64, u64) {
        let key = (BOTH_SCOPES.endpoint, 60_000);
        let count = |state: &std::sync::Mutex<crate::core::rate::State>| {
            state
                .lock()
                .unwrap()
                .endpoints
                .get(&key)
                .map_or(0, |(_, count)| *count)
        };
        (count(&budgets.ip), count(&budgets.account))
    }

    #[test]
    fn a_two_scope_request_spends_neither_scope_when_the_account_is_exhausted() {
        let budgets = Budgets::sapi().unwrap();
        for _ in 0..500 {
            budgets.admit_sapi(BOTH_SCOPES, Cost::default(), 0).unwrap();
        }
        assert_eq!(spent(&budgets), (500, 180_000));
        assert!(matches!(
            budgets.admit_sapi(BOTH_SCOPES, Cost::default(), 0),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(60)
        ));
        assert_eq!(spent(&budgets), (500, 180_000));
        // Another account on the same address still has its own weight.
        budgets
            .for_account()
            .admit_sapi(BOTH_SCOPES, Cost::default(), 0)
            .unwrap();
        assert_eq!(spent(&budgets), (501, 180_000));
    }

    #[test]
    fn a_two_scope_request_spends_neither_scope_when_the_address_is_exhausted() {
        let budgets = Budgets::sapi().unwrap();
        let address = SapiCost {
            weight: SapiWeight::Ip(12_000),
            ..BOTH_SCOPES
        };
        budgets.admit_sapi(address, Cost::default(), 0).unwrap();
        assert!(matches!(
            budgets.admit_sapi(BOTH_SCOPES, Cost::default(), 0),
            Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(60)
        ));
        assert_eq!(spent(&budgets), (12_000, 0));
        budgets
            .admit_sapi(BOTH_SCOPES, Cost::default(), 60_000)
            .unwrap();
        assert_eq!(spent(&budgets), (1, 360));
    }

    #[test]
    fn a_two_scope_refusal_holds_both_scopes_until_the_stated_retry() {
        let budgets = Budgets::sapi().unwrap();
        let attempt = Cost {
            sapi: Some(BOTH_SCOPES),
            ..Cost::default()
        };
        let refusal = RateEvidence {
            retry_after: Some(Duration::from_secs(5)),
            ..RateEvidence::default()
        };
        budgets.observe_cost(attempt, &refusal, 0, 429).unwrap();
        for weight in [SapiWeight::Ip(1), SapiWeight::Uid(1)] {
            let single = SapiCost {
                weight,
                ..BOTH_SCOPES
            };
            assert!(matches!(
                budgets.admit_sapi(single, Cost::default(), 4_999),
                Err(Error::Admission { retry_after }) if retry_after == Duration::from_millis(1)
            ));
            budgets.admit_sapi(single, Cost::default(), 5_000).unwrap();
        }
    }

    #[test]
    fn a_refusal_waits_for_the_longest_of_the_endpoint_order_and_cooldown_limits() {
        let budgets = Budgets::sapi().unwrap();
        let cost = SapiCost {
            requests_per_second: Some(1),
            requests_per_minute: Some(1),
            ..BOTH_SCOPES
        };
        let order = Cost {
            orders10: 1,
            sapi: Some(cost),
            ..Cost::default()
        };
        let wait = |now| match budgets.admit(order, now) {
            Err(Error::Admission { retry_after }) => Some(retry_after),
            Ok(()) => None,
            Err(error) => panic!("{error:?}"),
        };
        budgets
            .observe_sapi_order_windows(&[(10_000, 0, 1), (86_400_000, 0, 2)], 0)
            .unwrap();
        assert_eq!(wait(0), None);
        // The second, the minute and the 10 s of orders are all spent.
        assert_eq!(wait(500), Some(Duration::from_millis(59_500)));
        assert_eq!(wait(60_000), None);
        // So is the day now. A cooldown counts only while it lasts longer.
        assert_eq!(wait(60_500), Some(Duration::from_millis(86_339_500)));
        for seconds in [5, 90_000] {
            let evidence = RateEvidence {
                retry_after: Some(Duration::from_secs(seconds)),
                ..RateEvidence::default()
            };
            budgets.observe_cost(order, &evidence, 60_500, 429).unwrap();
            let expected = Duration::from_millis(86_339_500).max(Duration::from_secs(seconds));
            assert_eq!(wait(60_500), Some(expected));
        }
        assert_eq!(wait(90_060_500), None);
    }
}
