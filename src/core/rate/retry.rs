// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Retry timing that replies stated, and whose requests wait for it.
//!
//! Timing holds the whole IP pool unless its reply refused an order for the account's order
//! limit. Such a reply says nothing about the address, so only the orders of that account
//! wait. A REST reply states its timing in a header and its code in the body, so its timing
//! holds the pool until the code is read, and stays there when it never is.

use super::{Budgets, retry_delay_millis};
use crate::core::Error;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

/// The venue code for too many new orders. Each product whose orders this client counts lists
/// it, and states that the limit is counted for each account:
/// [Spot REST](https://developers.binance.com/en/docs/products/spot/rest-api#unfilled-order-count),
/// [Spot WebSocket API](https://developers.binance.com/en/docs/products/spot/web-socket-api#unfilled-order-count),
/// [USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/general-info),
/// [COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/general-info),
/// [Options](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info),
/// [Portfolio Margin](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info)
/// and [Margin](https://developers.binance.com/en/docs/products/margin-trading/general-info).
const TOO_MANY_ORDERS: i64 = -1015;
/// The venue code for too many requests, which are counted for the address.
const TOO_MANY_REQUESTS: i64 = -1003;

/// Whose requests wait for the retry timing of a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetryScope {
    /// Every request of every client on the IP pool.
    Address,
    /// The orders of one account. Its cancels and reads, and other accounts, do not wait.
    AccountOrders,
}

impl RetryScope {
    /// Read the scope from the error of a reply to a request that `places_orders`.
    ///
    /// A Spot cancel-replace that may still cancel answers `409` and states the order limit in
    /// the leg of the new order. A `418` is a ban of the address whatever its code.
    pub(crate) fn of_error(places_orders: bool, status: u16, error: &Value) -> Self {
        let code = |value: &Value| value.get("code").and_then(Value::as_i64);
        let leg = |name| error.pointer(name).and_then(code);
        let codes = [
            code(error),
            leg("/data/newOrderResponse"),
            leg("/data/cancelResponse"),
        ];
        if places_orders
            && status != 418
            && codes.contains(&Some(TOO_MANY_ORDERS))
            && !codes.contains(&Some(TOO_MANY_REQUESTS))
        {
            Self::AccountOrders
        } else {
            Self::Address
        }
    }
}

/// Names one wait of the IP pool, so that it can be moved without touching any other.
#[derive(Clone)]
pub(crate) struct RetryToken(Arc<()>);

#[derive(Clone, Copy)]
pub(super) enum Wait {
    Until(u64),
    /// Measured from a receipt time that could not be read. It starts at the next reading.
    After(Duration),
}

/// Every wait one owner has accepted. The longest binds.
#[derive(Default)]
pub(super) struct RetryWaits {
    /// The latest end of the waits no longer kept one by one.
    past: u64,
    waits: Vec<(RetryToken, Wait)>,
}

impl RetryWaits {
    pub(super) fn add(&mut self, wait: Wait) -> RetryToken {
        let token = RetryToken(Arc::new(()));
        self.waits.push((token.clone(), wait));
        token
    }

    /// Add a wait of `delay` from `now`. An end beyond the representable range saturates at the
    /// widest one, which refuses longer than the venue asked.
    pub(super) fn add_dated(&mut self, now: u64, delay: Duration) -> RetryToken {
        let past = &mut self.past;
        self.waits.retain(|(_, wait)| match wait {
            Wait::Until(end) if *end <= now => {
                *past = (*past).max(*end);
                false
            }
            _ => true,
        });
        self.add(Wait::Until(now.saturating_add(retry_delay_millis(delay))))
    }

    fn take(&mut self, token: &RetryToken) -> Option<Wait> {
        let held = |(kept, _): &(RetryToken, Wait)| Arc::ptr_eq(&kept.0, &token.0);
        let index = self.waits.iter().position(held)?;
        Some(self.waits.swap_remove(index).1)
    }

    fn undated(&self) -> impl Iterator<Item = &RetryToken> {
        self.waits
            .iter()
            .filter(|(_, wait)| matches!(wait, Wait::After(_)))
            .map(|(token, _)| token)
    }

    /// Start the waits named in `tokens` at `now`. A wait added since they were read keeps
    /// waiting for a reading of its own.
    fn date(&mut self, tokens: &[RetryToken], now: u64) {
        for (token, wait) in &mut self.waits {
            if let Wait::After(delay) = *wait
                && tokens.iter().any(|named| Arc::ptr_eq(&named.0, &token.0))
            {
                *wait = Wait::Until(now.saturating_add(retry_delay_millis(delay)));
            }
        }
    }

    pub(super) fn check(&self, now: u64) -> Result<(), Error> {
        let mut end = self.past;
        for (_, wait) in &self.waits {
            match wait {
                Wait::Until(until) => end = end.max(*until),
                Wait::After(_) => return Err(Error::ReceiptClockHold),
            }
        }
        if now < end {
            return Err(Error::Admission {
                retry_after: Duration::from_millis(end - now),
            });
        }
        Ok(())
    }
}

/// The waits without a receipt time that one admission found.
pub(super) struct Undated {
    ip: Vec<RetryToken>,
    account: Vec<RetryToken>,
}

impl Budgets {
    /// Move one reply's wait from the IP pool to this account's orders, once its code has
    /// shown that it refused an order for the account's limit. Every other wait and hold of
    /// the pool stays.
    pub(crate) fn hold_orders_instead(&self, token: &RetryToken) -> Result<(), Error> {
        let (mut ip, mut account) = self.ip_and_account()?;
        if let Some(wait) = ip.retry.take(token) {
            account.order_retry.add(wait);
        }
        Ok(())
    }

    /// The waits that need a clock reading before they can end; `None` without any.
    pub(super) fn undated_waits(&self) -> Result<Option<Undated>, Error> {
        let (ip, account) = self.ip_and_account()?;
        let undated = Undated {
            ip: ip.retry.undated().cloned().collect(),
            account: account.order_retry.undated().cloned().collect(),
        };
        Ok((!undated.ip.is_empty() || !undated.account.is_empty()).then_some(undated))
    }

    pub(super) fn date_waits(&self, undated: &Undated, now: u64) -> Result<(), Error> {
        let (mut ip, mut account) = self.ip_and_account()?;
        ip.retry.date(&undated.ip, now);
        account.order_retry.date(&undated.account, now);
        Ok(())
    }
}
