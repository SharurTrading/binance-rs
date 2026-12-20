// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::Error;
use std::{
    future::Future,
    pin::Pin,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

/// Explicit units for provider timestamps; receive windows remain milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimeUnit {
    /// Binance's default JSON timestamp units.
    #[default]
    Milliseconds,
    /// Explicit Spot microsecond timestamp mode.
    Microseconds,
}
impl TimeUnit {
    pub(crate) fn timestamp(self, clock: &dyn Clock) -> Result<u64, Error> {
        match self {
            Self::Milliseconds => clock.now_millis(),
            Self::Microseconds => clock.now_micros(),
        }
    }
}

/// Time source for request signing, aligned venue budget windows and REST/WebSocket transport deadlines.
pub trait Clock: Send + Sync {
    /// UTC milliseconds since the Unix epoch.
    ///
    /// # Errors
    /// Return an error when a valid venue timestamp cannot be produced.
    fn now_millis(&self) -> Result<u64, Error>;

    /// A monotonic instant in the coordinate used by this clock's transport deadlines.
    /// The default uses Tokio's runtime clock. Caller-supplied deadlines must use
    /// this same coordinate. Override together with [`Self::wait_until`].
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }

    /// Wake once the monotonic clock reaches `deadline`. Dropping the future
    /// cancels the wait. The default uses Tokio's runtime timer. Override together
    /// with [`Self::monotonic_now`].
    fn wait_until(&self, deadline: Instant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(tokio::time::sleep_until(deadline))
    }

    /// UTC microseconds. The default preserves a millisecond clock's resolution.
    ///
    /// # Errors
    /// Returns the clock error or checked conversion overflow.
    fn now_micros(&self) -> Result<u64, Error> {
        self.now_millis()?
            .checked_mul(1000)
            .ok_or(Error::Configuration("clock overflow"))
    }
}

/// Wrap an in-flight operation in the caller's monotonic wait source.
/// Completed evidence wins over an elapsed timer when both are ready, as with
/// Tokio's timeout. Admission to a new send must check the deadline separately.
pub(crate) fn timeout_at<'a, T>(
    clock: &'a dyn Clock,
    deadline: Instant,
    future: impl Future<Output = T> + 'a,
) -> impl Future<Output = Result<T, DeadlineElapsed>> + 'a {
    // TLS handshakes carry substantial state. Pin their operation once rather
    // than embedding it again in every enclosing transport future.
    let mut future = Box::pin(future);
    let mut wait = clock.wait_until(deadline);
    std::future::poll_fn(move |context| {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(context) {
            return std::task::Poll::Ready(Ok(value));
        }
        // The operation may have exhausted Tokio's cooperative budget. Read
        // the deadline before polling a wait that might yield to that budget.
        if clock.monotonic_now() >= deadline {
            return std::task::Poll::Ready(Err(DeadlineElapsed));
        }
        wait.as_mut().poll(context).map(|()| Err(DeadlineElapsed))
    })
}

pub(crate) struct DeadlineElapsed;

/// Wall-clock implementation; deterministic tests inject their own clock.
#[derive(Debug, Default)]
pub struct SystemClock;
impl Clock for SystemClock {
    fn now_micros(&self) -> Result<u64, Error> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Configuration("clock before Unix epoch"))?;
        u64::try_from(elapsed.as_micros()).map_err(|_| Error::Configuration("clock overflow"))
    }
    fn now_millis(&self) -> Result<u64, Error> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Configuration("clock before Unix epoch"))?;
        u64::try_from(elapsed.as_millis()).map_err(|_| Error::Configuration("clock overflow"))
    }
}

pub(crate) fn validate_url(value: &str, websocket: bool) -> Result<url::Url, Error> {
    let url = url::Url::parse(value).map_err(|_| Error::Configuration("invalid endpoint URL"))?;
    let secure = if websocket { "wss" } else { "https" };
    let fixture = if websocket { "ws" } else { "http" };
    let loopback = matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    );
    if (url.scheme() != secure && !(loopback && url.scheme() == fixture))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err(Error::Configuration(
            "endpoint requires TLS without URL credentials, query, or fragment",
        ));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt as _;

    #[tokio::test(start_paused = true)]
    async fn the_expired_timer_wins_after_an_operation_exhausts_the_cooperative_budget() {
        let operation = async {
            for _ in 0..1024 {
                tokio::task::consume_budget().await;
            }
            std::future::pending::<()>().await;
        };
        let result = timeout_at(&SystemClock, Instant::now(), operation).now_or_never();
        assert!(matches!(result, Some(Err(DeadlineElapsed))));
    }

    #[tokio::test]
    async fn evidence_already_ready_at_the_deadline_is_preserved() {
        let result = timeout_at(&SystemClock, Instant::now(), std::future::ready(17)).await;
        assert_eq!(result.ok(), Some(17));
    }
}
