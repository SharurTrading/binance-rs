// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Margin v2 listen keys and the evidence that one was renewed.
//!
//! Binance publishes the three key operations in the
//! [Margin REST schema](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/user-data-stream)
//! (checked 2026-12-22). `PUT` and `DELETE` take no parameters, so both act on the
//! account's key rather than on a named one.

use super::rest_models::{KeepaliveUserDataStreamV2Response, StartUserDataStreamV2Response};
use super::rest_requests::{KeepaliveUserDataStreamV2, StartUserDataStreamV2};
use crate::{Clock, Error, Response, SensitiveString};
use std::time::Duration;
use tokio::time::Instant;

/// "Each successful request extends the listen key validity for 1 hour."
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/user-data-stream#keepalive-user-data-stream-v2>
/// "有效期延长至本次调用后1小时。": the validity runs until one hour after this call.
const RENEWAL: Duration = Duration::from_hours(1);

/// A Margin v2 user-data listen key, redacted and zeroized as a [`SensitiveString`] is.
///
/// It is a different type from the v1 risk key, whose route and contract differ.
/// Binance does not publish how long a newly created key is valid, nor whether a
/// second `POST` returns the same key, so this type states neither. Renew the key
/// to obtain a documented validity.
#[derive(Clone, Debug, PartialEq)]
pub struct UserDataListenKey {
    receipt: StartUserDataStreamV2Response,
    received_at: Option<Instant>,
}

impl UserDataListenKey {
    /// Accept a v2 key issued elsewhere, without any claim about when.
    ///
    /// # Errors
    /// Refuses an empty key or one that cannot name a single path segment.
    pub fn new(key: SensitiveString) -> Result<Self, Error> {
        if !super::wire::usable_listen_key(key.as_str()) {
            return Err(Error::Validation("Margin user-data listen key"));
        }
        Ok(Self {
            receipt: StartUserDataStreamV2Response {
                listen_key: key,
                extra: serde_json::Value::Object(serde_json::Map::new()).into(),
            },
            received_at: None,
        })
    }

    /// The secret itself, for an explicit handover; never log the result.
    #[must_use]
    pub fn secret(&self) -> &SensitiveString {
        &self.receipt.listen_key
    }

    /// The venue's reply, including any future fields.
    #[must_use]
    pub fn receipt(&self) -> &StartUserDataStreamV2Response {
        &self.receipt
    }

    /// Whether `renewal` was requested before this key was received, and so may
    /// have extended an earlier key.
    pub(super) fn postdates(&self, renewal: &ListenKeyRenewal) -> bool {
        self.received_at
            .is_some_and(|received| renewal.requested_at < received)
    }
}

/// The end of a documented validity, on both of a [`Clock`](crate::Clock)'s readings.
///
/// The monotonic reading does not advance while Linux or macOS sleeps, but the
/// venue's hour does. The key counts as lapsed as soon as either reading passes, so
/// a key slept through is not reported as valid, and a wall clock set back cannot
/// extend one. A wall clock set forward ends it early.
///
/// Values order by the monotonic reading first, then by the wall reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValidUntil {
    instant: Instant,
    unix_millis: u64,
}

impl ValidUntil {
    fn after(clock: &dyn Clock, validity: Duration) -> Result<Self, Error> {
        let range = || Error::Configuration("Margin listen-key validity range");
        let millis = u64::try_from(validity.as_millis()).map_err(|_| range())?;
        Ok(Self {
            instant: clock
                .monotonic_now()
                .checked_add(validity)
                .ok_or_else(range)?,
            unix_millis: clock.now_millis()?.checked_add(millis).ok_or_else(range)?,
        })
    }

    /// The end on the monotonic clock, which stands still during system sleep.
    #[must_use]
    pub fn instant(&self) -> Instant {
        self.instant
    }

    /// The end in UTC milliseconds since the Unix epoch.
    #[must_use]
    pub fn unix_millis(&self) -> u64 {
        self.unix_millis
    }

    /// Whether either reading has passed. An unreadable wall clock leaves the
    /// monotonic reading to decide.
    pub(super) fn has_passed(&self, clock: &dyn Clock) -> bool {
        clock.monotonic_now() >= self.instant
            || clock.now_millis().is_ok_and(|now| now >= self.unix_millis)
    }
}

/// Evidence of one accepted `PUT /sapi/v2/margin/listen-key`.
///
/// The request names no key and the reply names none either: this proves the
/// account's current key was extended, not which key that was. It is void for a
/// stream's key once a newer key may have been issued for the account, by any
/// process, because the renewal may then concern the newer key. Give it to the
/// stream of the same account with
/// [`UserDataStream::record_renewal`](super::UserDataStream::record_renewal).
#[derive(Clone, Debug, PartialEq)]
pub struct ListenKeyRenewal {
    receipt: KeepaliveUserDataStreamV2Response,
    requested_at: Instant,
    valid_until: ValidUntil,
}

impl ListenKeyRenewal {
    /// When the request was made, on the REST client's monotonic clock.
    #[must_use]
    pub fn requested_at(&self) -> Instant {
        self.requested_at
    }

    /// One documented hour after the request was made. Counting from the request
    /// rather than from its reply never overstates the validity of a delayed reply.
    #[must_use]
    pub fn valid_until(&self) -> ValidUntil {
        self.valid_until
    }

    /// The venue's reply; no body is documented, and any future fields are kept.
    #[must_use]
    pub fn receipt(&self) -> &KeepaliveUserDataStreamV2Response {
        &self.receipt
    }
}

/// How long a stream's key is known to be valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyValidity {
    /// No renewal is recorded, and Binance does not state a new key's validity.
    Unstated,
    /// The latest recorded renewal runs until then. This is void once a newer key may
    /// have been issued for the account: `PUT` names no key, so a renewal made after
    /// a second `POST` may concern the newer key and say nothing of this stream's.
    Until(ValidUntil),
    /// The recorded validity ran out then, without another recorded renewal.
    Lapsed(ValidUntil),
    /// The key or generation ended for another reason, or its driver was dropped.
    Ended,
}

impl super::RestClient {
    /// Issue the account's key once and note when its reply was received.
    pub(super) async fn issue_user_data_key(
        &self,
        request: &StartUserDataStreamV2,
        deadline: Instant,
    ) -> Result<Response<UserDataListenKey>, Error> {
        let response = self.inner.execute(request, deadline).await?;
        Ok(Response {
            data: UserDataListenKey {
                receipt: response.data,
                received_at: Some(self.clock().monotonic_now()),
            },
            meta: response.meta,
        })
    }

    /// Extend the account's key once, measuring its validity from before the send.
    pub(super) async fn renew_user_data_key(
        &self,
        request: &KeepaliveUserDataStreamV2,
        deadline: Instant,
    ) -> Result<Response<ListenKeyRenewal>, Error> {
        let requested_at = self.clock().monotonic_now();
        let valid_until = ValidUntil::after(self.clock(), RENEWAL)?;
        let response = self.inner.execute(request, deadline).await?;
        Ok(Response {
            data: ListenKeyRenewal {
                receipt: response.data,
                requested_at,
                valid_until,
            },
            meta: response.meta,
        })
    }
}
