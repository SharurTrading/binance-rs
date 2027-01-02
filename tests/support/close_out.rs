// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What a probe still holds on Demo, and the cleanup that succeeds only once the venue
//! has shown that nothing is left.
//!
//! An amount, or a row, that the venue did not state is never taken for zero. The probes refuse
//! to start on one, and the cleanup fails on one.

use binance_client::{Decimal, Error};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Duration;

/// What the venue shows for the probed symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct Holdings {
    pub orders: usize,
    pub algo_orders: usize,
    /// One amount per position row; `None` where the venue stated none.
    pub positions: Vec<Option<Decimal>>,
}

impl Holdings {
    /// An amount the venue did not state is not proof of a flat position.
    pub fn nothing(&self) -> bool {
        self.orders == 0
            && self.algo_orders == 0
            && self
                .positions
                .iter()
                .all(|amount| *amount == Some(Decimal::ZERO))
    }
}

/// How long the cleanup of a probe waits between two reads.
pub const PAUSE: Duration = Duration::from_millis(500);

/// Closes the position a probe still holds, and succeeds only once the venue shows
/// nothing left. Otherwise the error says what remains, so the operator can act.
///
/// The close is sent once, and only when no order rests, since an open order can still
/// change the position. The venue must show nothing twice in a row, because the position
/// read can lag: both Futures markets' position pages send readers who need timeliness to the
/// user data stream. A probe waits [`PAUSE`] between the reads.
pub async fn close_out(
    pause: Duration,
    read: impl AsyncFn() -> Result<Holdings, Error>,
    close: impl AsyncFn(Decimal) -> Result<(), Error>,
) -> Result<(), String> {
    let mut closed = None;
    let mut last = None;
    let mut empty_reads = 0;
    for _ in 0..20 {
        let seen = read().await;
        empty_reads = match &seen {
            Ok(holdings) if holdings.nothing() => empty_reads + 1,
            _ => 0,
        };
        if empty_reads == 2 {
            return Ok(());
        }
        if let Ok(holdings) = &seen
            && holdings.orders == 0
            && closed.is_none()
            && let Some(amount) = holdings
                .positions
                .iter()
                .flatten()
                .copied()
                .find(|amount| *amount > Decimal::ZERO)
        {
            closed = Some(close(amount).await);
        }
        last = Some(seen);
        tokio::time::sleep(pause).await;
    }
    Err(format!(
        "not proven empty: last read {last:?}, close {closed:?}"
    ))
}

pub fn holding(orders: usize, algo_orders: usize, positions: &[Option<Decimal>]) -> Holdings {
    Holdings {
        orders,
        algo_orders,
        positions: positions.to_vec(),
    }
}

/// Runs [`close_out`] over scripted reads, the last one repeating, and returns its
/// answer with the amounts it closed.
async fn scripted(reads: Vec<Result<Holdings, Error>>) -> (Result<(), String>, Vec<Decimal>) {
    let reads = RefCell::new(VecDeque::from(reads));
    let closes = RefCell::new(Vec::new());
    let answer = close_out(
        PAUSE,
        async || {
            let mut reads = reads.borrow_mut();
            match reads.front() {
                Some(Ok(last)) if reads.len() == 1 => Ok(last.clone()),
                _ => reads.pop_front().unwrap(),
            }
        },
        async |amount| {
            closes.borrow_mut().push(amount);
            Ok(())
        },
    )
    .await;
    (answer, closes.into_inner())
}

#[tokio::test(start_paused = true)]
async fn cleanup_closes_a_resting_order_that_filled_instead() {
    let two = Some(Decimal::TWO);
    let flat = Some(Decimal::ZERO);
    let (answer, closes) = scripted(vec![
        // The fill is not final while the order is still open.
        Ok(holding(1, 0, &[Some(Decimal::ONE)])),
        Err(Error::Closed),
        Ok(holding(0, 0, &[two])),
        // The close fills later; it is not sent again.
        Ok(holding(0, 0, &[two])),
        Ok(holding(0, 0, &[flat])),
    ])
    .await;
    assert_eq!(answer, Ok(()));
    assert_eq!(closes, [Decimal::TWO]);
}

#[tokio::test(start_paused = true)]
async fn cleanup_closes_a_fill_that_reaches_the_position_read_late() {
    let flat = Some(Decimal::ZERO);
    let (answer, closes) = scripted(vec![
        Ok(holding(0, 0, &[flat])),
        Ok(holding(0, 0, &[Some(Decimal::ONE)])),
        Ok(holding(0, 0, &[flat])),
    ])
    .await;
    assert_eq!(answer, Ok(()));
    assert_eq!(closes, [Decimal::ONE]);
}

/// Neither a position nor a failed read may stand between the two empty reads.
#[tokio::test(start_paused = true)]
async fn cleanup_needs_two_empty_reads_in_a_row() {
    let empty = || Ok(holding(0, 0, &[Some(Decimal::ZERO)]));
    let held = || Ok(holding(0, 0, &[Some(Decimal::ONE)]));
    for between in [held(), Err(Error::Closed)] {
        let case = format!("{between:?}");
        let (answer, closes) = scripted(vec![empty(), between, empty(), held()]).await;
        assert!(answer.is_err(), "{case}");
        assert_eq!(closes, [Decimal::ONE], "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn cleanup_fails_while_the_venue_has_not_shown_it_empty() {
    let flat = Some(Decimal::ZERO);
    for left in [
        holding(0, 0, &[None]),
        holding(0, 0, &[flat, None]),
        holding(1, 0, &[flat]),
        holding(0, 1, &[flat]),
        // A short is not something a probe opened.
        holding(0, 0, &[Some(Decimal::NEGATIVE_ONE)]),
    ] {
        let (answer, closes) = scripted(vec![Ok(left.clone())]).await;
        assert!(answer.unwrap_err().contains(&format!("{left:?}")));
        assert_eq!(closes, [], "{left:?}");
    }
}
