// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A precharged transport attempt remains valid only in its original native quota windows.

use crate::Error;
use crate::core::rate::{Budgets, Cost, Refusal, State, WindowCharge, reserve};
use std::collections::BTreeMap;

const ONE_CONNECTION: Cost = Cost {
    connections: 1,
    rolling: None,
    exit: reserve::ExitEligibility::Ordinary,
    authority_expiry: None,
    sapi: None,
    weight: 0,
    orders10: 0,
    orders60: 0,
    orders_day: 0,
    cancels_past_order_limit: false,
    raw_requests: 0,
    ws_weight: 0,
    funding: None,
    history: false,
    quote: false,
    download: None,
};

#[derive(PartialEq, Eq)]
struct ChargedWindow {
    name: &'static str,
    interval: u64,
    bucket: u64,
    amount: u64,
}

pub(crate) struct HandshakeCharge {
    cost: Cost,
    operation: &'static str,
    admitted_at: u64,
    ip: Vec<ChargedWindow>,
    websocket: Vec<ChargedWindow>,
    /// The attempt's place in another owner's connection window.
    other: Option<(Budgets, Vec<ChargedWindow>)>,
}

impl HandshakeCharge {
    fn new(cost: Cost, admitted_at: u64, operation: &'static str) -> Result<Self, Error> {
        let Cost {
            rolling: None,
            authority_expiry: None,
            sapi: None,
            orders10: 0,
            orders60: 0,
            orders_day: 0,
            cancels_past_order_limit: false,
            funding: None,
            history: false,
            quote: false,
            download: None,
            weight: _,
            ws_weight: _,
            raw_requests: _,
            connections: _,
            exit: _,
        } = cost
        else {
            return Err(Error::Configuration("unsupported WebSocket handshake cost"));
        };
        Ok(Self {
            cost,
            operation,
            admitted_at,
            ip: Vec::new(),
            websocket: Vec::new(),
            other: None,
        })
    }

    pub(super) fn record(
        &mut self,
        ip: &[Option<WindowCharge>],
        websocket: &[Option<WindowCharge>],
    ) {
        self.ip = charged(ip, self.admitted_at);
        self.websocket = charged(websocket, self.admitted_at);
    }

    fn invalid(&self) -> Error {
        Error::NotSent {
            client_order_ids: BTreeMap::new(),
            operation: self.operation,
            reason: if self.operation == "connect" {
                "handshake quota admission is no longer valid"
            } else {
                "native quota admission is no longer valid"
            },
        }
    }
}

fn charged(costs: &[Option<WindowCharge>], admitted_at: u64) -> Vec<ChargedWindow> {
    costs
        .iter()
        .flatten()
        .filter_map(|&(name, interval, _, amount)| {
            (amount > 0).then_some(ChargedWindow {
                name,
                interval,
                bucket: admitted_at / interval,
                amount,
            })
        })
        .collect()
}

impl Budgets {
    /// Charge one upgrade. `window` is another owner whose connection window also counts it.
    /// A refusal gives the longest wait over both owners, and charges neither.
    pub(crate) fn admit_handshake(
        &self,
        cost: Cost,
        now: u64,
        window: Option<&Self>,
    ) -> Result<HandshakeCharge, Error> {
        let mut refusal = Refusal::default();
        // The two owners are never locked together: a caller may give one owner for both.
        let other = match window {
            Some(owner) => owner
                .charge_connection_window(now, &mut refusal)?
                .map(|windows| (owner.clone(), windows)),
            None => None,
        };
        match (self.precharge(cost, now, "connect", refusal), other) {
            (Ok(charge), other) => Ok(HandshakeCharge { other, ..charge }),
            (Err(refused), Some((owner, windows))) => {
                owner.release_connection_window(&windows)?;
                Err(refused)
            }
            (Err(refused), None) => Err(refused),
        }
    }

    pub(crate) fn admit_precharged(
        &self,
        cost: Cost,
        now: u64,
        operation: &'static str,
    ) -> Result<HandshakeCharge, Error> {
        self.precharge(cost, now, operation, Refusal::default())
    }

    fn precharge(
        &self,
        cost: Cost,
        now: u64,
        operation: &'static str,
        refusal: Refusal,
    ) -> Result<HandshakeCharge, Error> {
        let mut charge = HandshakeCharge::new(cost, now, operation)?;
        self.admit_native(cost, now, Some(&mut charge), refusal)?;
        Ok(charge)
    }

    /// Count one attempt in this owner's five-minute connection window alone, or add that
    /// window's wait if it is full. The owner's holds are neither checked nor changed: they
    /// concern another host.
    fn charge_connection_window(
        &self,
        now: u64,
        refusal: &mut Refusal,
    ) -> Result<Option<Vec<ChargedWindow>>, Error> {
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        let costs = self.ip_cost(&ip, ONE_CONNECTION);
        let mut full = Refusal::default();
        ip.check_windows(&costs, 0, false, now, &mut full);
        if full.is_refused() {
            *refusal = refusal.and(full);
            return Ok(None);
        }
        let windows = charged(&costs, now);
        for window in &windows {
            let count = ip
                .current(window.name, window.interval, now)
                .checked_add(window.amount)
                .ok_or(Error::Configuration("budget overflow"))?;
            ip.counts.insert(window.name, (window.bucket, count));
        }
        Ok(Some(windows))
    }

    /// Take back an attempt that the other owner refused before any connection was opened.
    /// Binance states no connection count, so the window holds only what the client charged.
    fn release_connection_window(&self, windows: &[ChargedWindow]) -> Result<(), Error> {
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        for window in windows {
            if let Some((bucket, count)) = ip.counts.get_mut(window.name)
                && *bucket == window.bucket
            {
                *count = count.saturating_sub(window.amount);
            }
        }
        Ok(())
    }

    /// Check a charged attempt again, just before its first byte.
    ///
    /// A refused attempt keeps its charge: its connection to Binance is open by then, and what
    /// Binance counted for it is unknown. The wait is therefore that of a new attempt beside
    /// this one.
    ///
    /// # Errors
    /// Refuses with [`Error::Admission`] during a cooldown, or when a limit or an exit reserve
    /// has changed so that a charged window is over it. Without such a wait, a charge that no
    /// longer counts in the current windows is [`Error::NotSent`].
    pub(crate) fn validate_handshake_charge(
        &self,
        charge: &HandshakeCharge,
        now: u64,
    ) -> Result<(), Error> {
        if now < charge.admitted_at {
            return Err(charge.invalid());
        }
        let mut cooldown = Refusal::default();
        let mut recheck = Recheck::new(charge.admitted_at, now);
        {
            let mut ip = self
                .ip
                .lock()
                .map_err(|_| Error::Configuration("IP budget poisoned"))?;
            let websocket = self
                .ws_ip
                .lock()
                .map_err(|_| Error::Configuration("WS IP budget poisoned"))?;
            ip.check_cooldown(now, &mut cooldown)?;
            let exit = charge.cost.exit.is_eligible();
            recheck.windows(
                &ip,
                &charge.ip,
                &self.ip_cost(&ip, charge.cost),
                ip.exit_reserve.request_weight,
                exit,
            );
            recheck.windows(
                &websocket,
                &charge.websocket,
                &self.ws_cost(&websocket, charge.cost),
                websocket.exit_reserve.websocket_weight,
                exit,
            );
        }
        if let Some((owner, windows)) = &charge.other {
            let ip = owner
                .ip
                .lock()
                .map_err(|_| Error::Configuration("IP budget poisoned"))?;
            let costs = owner.ip_cost(&ip, ONE_CONNECTION);
            recheck.windows(&ip, windows, &costs, 0, false);
        }
        if cooldown.is_refused() || (recheck.counted && recheck.over_limit) {
            return cooldown.and(recheck.next_attempt).check();
        }
        if recheck.counted {
            Ok(())
        } else {
            Err(charge.invalid())
        }
    }
}

/// What the windows of every owner say about one charged attempt.
struct Recheck {
    admitted_at: u64,
    now: u64,
    /// Every charge still counts, in the windows that an attempt would be charged to now.
    counted: bool,
    /// A window holds more than its limit allows now.
    over_limit: bool,
    /// The wait of a new attempt with the same cost, beside this one.
    next_attempt: Refusal,
}

impl Recheck {
    fn new(admitted_at: u64, now: u64) -> Self {
        Self {
            admitted_at,
            now,
            counted: true,
            over_limit: false,
            next_attempt: Refusal::default(),
        }
    }

    fn windows(
        &mut self,
        state: &State,
        charges: &[ChargedWindow],
        costs: &[Option<WindowCharge>],
        weight_reserve: u64,
        exit: bool,
    ) {
        let now = self.now;
        self.counted &= charged(costs, self.admitted_at) == charges
            && charges.iter().all(|charge| {
                now / charge.interval == charge.bucket
                    && state.current(charge.name, charge.interval, now) >= charge.amount
            });
        self.over_limit |= state
            .windows(costs, weight_reserve, exit, now)
            .any(|window| window.count > window.limit);
        state.check_windows(costs, weight_reserve, exit, now, &mut self.next_attempt);
    }
}
