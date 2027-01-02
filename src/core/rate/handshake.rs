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
    raw_requests: 0,
    ws_weight: 0,
    funding: None,
    history: false,
    quote: false,
    download: None,
};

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
    /// Charge one upgrade. `window` is another owner whose connection window also counts it:
    /// if that window is full, nothing is charged here, and the longest wait is given.
    pub(crate) fn admit_handshake(
        &self,
        cost: Cost,
        now: u64,
        window: Option<&Self>,
    ) -> Result<HandshakeCharge, Error> {
        let mut refusal = Refusal::default();
        if let Some(window) = window {
            let ip = window
                .ip
                .lock()
                .map_err(|_| Error::Configuration("IP budget poisoned"))?;
            window.check_connection_window(&ip, now, &mut refusal);
        }
        self.precharge(cost, now, "connect", refusal)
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

    /// Add the wait of this owner's connection window if it has no room for one attempt.
    fn check_connection_window(&self, ip: &State, now: u64, refusal: &mut Refusal) {
        for (name, interval, limit, amount) in
            self.ip_cost(ip, ONE_CONNECTION).into_iter().flatten()
        {
            let count = ip.current(name, interval, now);
            if amount > 0 && count.checked_add(amount).is_none_or(|count| count > limit) {
                refusal.add_window(interval, now);
            }
        }
    }

    /// Count one attempt in this owner's five-minute connection window alone. Its
    /// holds are neither checked nor changed: they concern another host.
    pub(crate) fn admit_connection_window(&self, now: u64) -> Result<HandshakeCharge, Error> {
        let mut charge = HandshakeCharge::new(ONE_CONNECTION, now, "connect")?;
        let mut refusal = Refusal::default();
        let mut ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        self.check_connection_window(&ip, now, &mut refusal);
        refusal.check()?;
        let costs = self.ip_cost(&ip, ONE_CONNECTION);
        for &(name, interval, _, amount) in costs.iter().flatten() {
            if amount == 0 {
                continue;
            }
            let count = ip
                .current(name, interval, now)
                .checked_add(amount)
                .ok_or(Error::Configuration("budget overflow"))?;
            ip.counts.insert(name, (now / interval, count));
        }
        charge.record(&costs, &[]);
        Ok(charge)
    }

    /// Recheck that a charged connection still counts in the current window.
    pub(crate) fn validate_connection_window(
        &self,
        charge: &HandshakeCharge,
        now: u64,
    ) -> Result<(), Error> {
        if now < charge.admitted_at {
            return Err(invalid_charge(charge.operation));
        }
        let ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        validate(
            charge.operation,
            &charge.ip,
            &self.ip_cost(&ip, charge.cost),
            &ip,
            0,
            false,
            now,
        )?
        .check()
    }

    pub(crate) fn validate_handshake_charge(
        &self,
        charge: &HandshakeCharge,
        now: u64,
    ) -> Result<(), Error> {
        if now < charge.admitted_at {
            return Err(invalid_charge(charge.operation));
        }
        let ip = self
            .ip
            .lock()
            .map_err(|_| Error::Configuration("IP budget poisoned"))?;
        let websocket = self
            .ws_ip
            .lock()
            .map_err(|_| Error::Configuration("WS IP budget poisoned"))?;
        let mut refusal = Refusal::default();
        ip.check_cooldown(now, &mut refusal)?;
        let exit = charge.cost.exit.is_eligible();
        let windows = validate(
            charge.operation,
            &charge.ip,
            &self.ip_cost(&ip, charge.cost),
            &ip,
            ip.exit_reserve.request_weight,
            exit,
            now,
        )
        .and_then(|shared| {
            let separate = validate(
                charge.operation,
                &charge.websocket,
                &self.ws_cost(&websocket, charge.cost),
                &websocket,
                websocket.exit_reserve.websocket_weight,
                exit,
                now,
            )?;
            Ok(shared.and(separate))
        });
        match windows {
            Ok(windows) => refusal.and(windows).check(),
            // A charge that no longer holds states no wait, and a cooldown does.
            Err(invalid) => refusal.check().and(Err(invalid)),
        }
    }
}

fn validate(
    operation: &'static str,
    charged: &[ChargedWindow],
    current: &[Option<WindowCharge>],
    state: &State,
    weight_reserve: u64,
    exit: bool,
    now: u64,
) -> Result<Refusal, Error> {
    let mut refusal = Refusal::default();
    for charge in charged {
        if now / charge.interval != charge.bucket
            || state.current(charge.name, charge.interval, now) < charge.amount
            || !current
                .iter()
                .flatten()
                .any(|&(name, interval, _, amount)| {
                    name == charge.name && interval == charge.interval && amount == charge.amount
                })
        {
            return Err(invalid_charge(operation));
        }
    }
    for &(name, interval, limit, amount) in current.iter().flatten() {
        if amount == 0 {
            continue;
        }
        let charge = charged
            .iter()
            .find(|charge| charge.name == name && charge.interval == interval)
            .ok_or_else(|| invalid_charge(operation))?;
        if now / interval != charge.bucket {
            return Err(invalid_charge(operation));
        }
        let count = state.current(name, interval, now);
        if count < charge.amount {
            return Err(invalid_charge(operation));
        }
        let retained = match name {
            "weight" => weight_reserve,
            "raw" => state.exit_reserve.raw_requests,
            _ => 0,
        };
        let limit = reserve::admission_limit(limit, retained, exit);
        if count > limit {
            refusal.add_window(interval, now);
        }
    }
    Ok(refusal)
}

fn invalid_charge(operation: &'static str) -> Error {
    Error::NotSent {
        client_order_ids: BTreeMap::new(),
        operation,
        reason: if operation == "connect" {
            "handshake quota admission is no longer valid"
        } else {
            "native quota admission is no longer valid"
        },
    }
}
