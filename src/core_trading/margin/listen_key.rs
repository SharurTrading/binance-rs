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
use crate::{Error, Response, SensitiveString};
use std::time::Duration;
use tokio::time::Instant;

/// "Each successful request extends the listen key validity for 1 hour."
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/user-data-stream#keepalive-user-data-stream-v2>
const RENEWAL: Duration = Duration::from_hours(1);

/// A Margin v2 user-data listen key; redacted in diagnostics and zeroized on drop.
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

/// Evidence of one accepted `PUT /sapi/v2/margin/listen-key`.
///
/// The request names no key and the reply names none either: this proves the
/// account's current key was extended, not which key that was. Give it to the stream
/// of the same account with
/// [`UserDataStream::record_renewal`](super::UserDataStream::record_renewal).
#[derive(Clone, Debug, PartialEq)]
pub struct ListenKeyRenewal {
    receipt: KeepaliveUserDataStreamV2Response,
    requested_at: Instant,
    valid_until: Instant,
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
    pub fn valid_until(&self) -> Instant {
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
    /// The latest recorded renewal covers the key until this instant.
    Until(Instant),
    /// The recorded validity passed at this instant without another renewal.
    Lapsed(Instant),
    /// The generation ended for another reason.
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
                received_at: Some(self.monotonic_now()),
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
        let requested_at = self.monotonic_now();
        let valid_until = requested_at
            .checked_add(RENEWAL)
            .ok_or(Error::Configuration("Margin listen-key validity range"))?;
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
