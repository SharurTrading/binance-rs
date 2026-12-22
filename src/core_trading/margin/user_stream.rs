// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The Margin v2 user-data stream, one caller-driven generation per connection.
//!
//! Route, events and account coverage come from the
//! [Margin change log](https://developers.binance.com/en/docs/products/margin-trading/change-log)
//! entries of 2026-09-25 and 2026-11-24 (checked 2026-12-22).

use super::event_payloads::{UnknownMessage, UserPayload, user_payload};
use super::websocket::{
    UNEXPECTED_BINARY, UnexpectedControl, WsConfig, socket_policy, stopped, unexpected_control,
};
use super::{KeyValidity, ListenKeyRenewal, UserDataListenKey, ValidUntil};
use crate::core::socket::{QueueStats, SocketDriver, SocketEvents, SocketPolicy};
use crate::core::{Cost, Socket, SocketEvent};
use crate::{Clock, Error, SensitiveString};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

/// Which margin account an event belongs to, as far as Binance states it.
///
/// One key delivers cross and isolated events together: "The Margin User Data Stream
/// v2 now also pushes isolated margin account events: Account Update, Balance Update
/// and Order Update use the same format as cross margin." No field of those events
/// names the account, so it is [`EventAccount::Unknown`]. Never read an unknown
/// account as cross, and never infer one from the event's symbol: the same pair
/// trades in both. Resolve an order or a balance with the account-scoped REST reads,
/// whose request selects cross or one isolated pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EventAccount {
    /// The cross margin account. Only `marginLevelChange` and `liabilityChange`
    /// qualify; Binance states they "are pushed for cross margin accounts only". One
    /// that carries any undocumented field is [`EventAccount::Unknown`]: the statement
    /// covers the documented shape, and the new field may name another account.
    Cross,
    /// Nothing Binance sends or documents says which margin account this is.
    Unknown,
}

impl EventAccount {
    fn of(payload: &UserPayload) -> Self {
        match payload {
            UserPayload::MarginLevelChange(event) if documented(&event.extra) => Self::Cross,
            UserPayload::LiabilityChange(event)
                if documented(&event.extra)
                    && event.upper_l.iter().all(|item| documented(&item.extra)) =>
            {
                Self::Cross
            }
            UserPayload::MarginLevelChange(_)
            | UserPayload::LiabilityChange(_)
            | UserPayload::MarginLevelStatusChange(_)
            | UserPayload::UserLiabilityChange(_)
            | UserPayload::BalanceUpdate(_)
            | UserPayload::OutboundAccountPosition(_)
            | UserPayload::ExecutionReport(_)
            | UserPayload::ListStatus(_)
            | UserPayload::ListenKeyExpired(_)
            | UserPayload::EventStreamTerminated { .. }
            | UserPayload::Unknown(_) => Self::Unknown,
        }
    }
}

/// Whether a payload carried no field beyond the documented ones.
fn documented(extra: &UnknownMessage) -> bool {
    extra
        .as_value()
        .as_object()
        .is_some_and(serde_json::Map::is_empty)
}

/// Why a stream's listen key stopped serving its generation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum KeyEnd {
    /// The venue sent `eventStreamTerminated`, documented to follow
    /// `DELETE /sapi/v2/margin/listen-key`.
    Terminated {
        /// Venue event time in milliseconds; `None` when the message stated no
        /// usable one, which `payload` still shows.
        event_time: Option<i64>,
        /// The complete message, redacted in diagnostics.
        payload: UnknownMessage,
    },
    /// The venue sent `listenKeyExpired`. Binance documents it for the older Margin
    /// key only and says nothing of it here, so its fields stay uninterpreted.
    Expired {
        /// The key the message named, when it named one as text.
        listen_key: Option<SensitiveString>,
        /// The rest of the message, redacted in diagnostics.
        payload: UnknownMessage,
    },
    /// The hour granted by the latest recorded renewal passed. This is the client's
    /// own evidence, not a venue statement: a renewal made elsewhere and never
    /// recorded here may have kept the key alive.
    RenewalLapsed {
        /// When the recorded validity ran out.
        valid_until: ValidUntil,
    },
}

/// Source-ordered evidence of one v2 user-data generation.
#[derive(Debug)]
#[non_exhaustive]
pub enum UserDataEvent {
    /// Socket established; this does not establish account state continuity.
    Established(u64),
    /// One account, balance, order, margin-level or liability event.
    Data {
        /// Source socket generation.
        generation: u64,
        /// The margin account Binance states for this event, usually unknown.
        account: EventAccount,
        /// Native payload; unknown kinds and fields are kept.
        payload: UserPayload,
    },
    /// The listen key ended, so this generation is retiring. Events accepted before
    /// retirement still arrive; continuing needs a key, a connection and account
    /// reads made by the caller.
    KeyEnded {
        /// Source socket generation.
        generation: u64,
        /// What ended the key.
        end: KeyEnd,
    },
    /// One complete message could not be decoded; the generation remains open.
    RecordLoss {
        /// Source socket generation.
        generation: u64,
        /// Safe typed cause, without raw message contents.
        error: Error,
    },
    /// Terminal transport, session or control failure; retirement follows.
    Gap {
        /// Source socket generation.
        generation: u64,
        /// Typed cause.
        error: Error,
    },
    /// Unexpected transport control evidence with an explicit typed failure.
    UnexpectedControl(UnexpectedControl),
    /// Terminal boundary after the accepted prefix.
    Retired(u64),
}

/// Validity of one generation's key, shared by its handle, driver and events.
/// Every transition is applied under the watch's own lock. Reading it first records a
/// lapse that has happened, so no reader reports a passed validity as current.
#[derive(Clone)]
struct KeyWatch {
    validity: Arc<watch::Sender<KeyValidity>>,
    clock: Arc<dyn Clock>,
}

impl KeyWatch {
    fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            validity: Arc::new(watch::Sender::new(KeyValidity::Unstated)),
            clock,
        }
    }

    fn get(&self) -> KeyValidity {
        self.validity.send_if_modified(|validity| match *validity {
            KeyValidity::Until(until) if until.has_passed(self.clock.as_ref()) => {
                *validity = KeyValidity::Lapsed(until);
                true
            }
            _ => false,
        });
        *self.validity.borrow()
    }

    /// Extend a live validity, never shortening it, and return the result.
    fn extend(&self, until: ValidUntil) -> KeyValidity {
        self.get();
        self.validity.send_if_modified(|validity| match *validity {
            KeyValidity::Until(current) if current >= until => false,
            KeyValidity::Unstated | KeyValidity::Until(_) => {
                *validity = KeyValidity::Until(until);
                true
            }
            KeyValidity::Lapsed(_) | KeyValidity::Ended => false,
        });
        self.get()
    }

    fn end(&self) {
        self.validity.send_if_modified(|validity| {
            let live = matches!(validity, KeyValidity::Unstated | KeyValidity::Until(_));
            if live {
                *validity = KeyValidity::Ended;
            }
            live
        });
    }
}

/// The driver's hold on the validity: a generation without a driver has no live key,
/// whether the driver finished, was aborted or never ran.
struct DrivenKey(KeyWatch);

impl Drop for DrivenKey {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Cloneable handle to one v2 user-data generation.
///
/// The library never creates, renews or closes a key by itself. Renew through
/// [`RestClient::keepalive_user_data_stream_v2`](super::RestClient::keepalive_user_data_stream_v2)
/// and record the evidence here; reconnecting makes a new generation and carries
/// nothing over. The key belongs to the account, so a `DELETE` made anywhere ends
/// every stream using it.
#[derive(Clone)]
pub struct UserDataStream {
    socket: Socket,
    key: UserDataListenKey,
    validity: KeyWatch,
}

impl UserDataStream {
    /// Connect one key without spawning tasks. Run the driver on the caller's runtime,
    /// drain the events through [`UserDataEvent::Retired`], then join the driver.
    ///
    /// The stream's host is the USDⓈ-M stream host, so the production Futures pool is
    /// checked before dialling and holds whatever refusal or ban the host answers.
    /// The documented Margin limit of 300 connections per five minutes per IP is
    /// counted in the connection window of [`WsConfig::budgets`], shared with the other
    /// Margin and Spot sockets, because Binance does not publish which counter it
    /// charges. No answer here holds Spot requests. Binance states no maximum connection
    /// age for this stream, so none is applied; a close by the venue is a
    /// [`UserDataEvent::Gap`].
    ///
    /// Give this configuration and the REST client the same clock: renewal evidence
    /// holds the REST client's wall and monotonic readings. Where the two clocks
    /// disagree, recording a renewal can end a healthy stream.
    ///
    /// # Errors
    /// Returns typed connection admission and transport errors.
    pub async fn connect(
        config: WsConfig,
        key: &UserDataListenKey,
    ) -> Result<(Self, UserDataEvents, UserDataDriver), Error> {
        let url = route(config.user_data, key)?;
        let clock = Arc::clone(&config.clock);
        let (socket, inner, driver) = Socket::connect_with_policy(
            url,
            None,
            config.clock,
            config.user_data_budgets,
            config.timeout,
            SocketPolicy {
                handshake: Cost::default(),
                connection_window: Some(config.budgets),
                max_generation_age: None,
                ..socket_policy(0)
            },
        )
        .await?;
        let validity = KeyWatch::new(clock);
        Ok((
            Self {
                socket: socket.clone(),
                key: key.clone(),
                validity: validity.clone(),
            },
            UserDataEvents {
                inner,
                validity: validity.clone(),
                key_ended: false,
                retired: None,
            },
            UserDataDriver {
                inner: driver,
                socket,
                key: DrivenKey(validity),
            },
        ))
    }

    /// Record a renewal of this account's key and return the resulting validity.
    ///
    /// From the first recorded renewal on, the generation ends with
    /// [`KeyEnd::RenewalLapsed`] if the validity passes without another. An older
    /// renewal never shortens it. The evidence names no key or account, so the caller
    /// must pass a renewal made with this stream's own account. The result is void once
    /// a newer key may have been issued for that account: the renewal may then have
    /// extended the newer key and not this stream's.
    ///
    /// # Errors
    /// Refuses a renewal requested before this stream's key was received. Returns
    /// [`Error::Closed`] once the key or generation has ended: a late renewal never
    /// revives it.
    pub fn record_renewal(&self, renewal: &ListenKeyRenewal) -> Result<KeyValidity, Error> {
        if self.key.postdates(renewal) {
            return Err(Error::Validation("renewal predates this Margin listen key"));
        }
        match self.validity.extend(renewal.valid_until()) {
            validity @ (KeyValidity::Unstated | KeyValidity::Until(_)) => Ok(validity),
            KeyValidity::Lapsed(_) | KeyValidity::Ended => Err(Error::Closed),
        }
    }

    /// What is currently known about the key's validity.
    ///
    /// A key end the venue sent shows here only once [`UserDataEvents::recv`] has
    /// returned it: while it waits in the queue, or if nobody reads, the previous
    /// validity stands. A finished, aborted or dropped driver ends it at once.
    #[must_use]
    pub fn key_validity(&self) -> KeyValidity {
        self.validity.get()
    }

    /// Request shutdown; drain events through retirement, then join the driver. The
    /// key itself stays open until it is deleted or lapses.
    ///
    /// # Errors
    /// Returns `Closed` for an already retired stream.
    pub async fn close(&self) -> Result<(), Error> {
        self.socket.close().await
    }

    /// Immutable source generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.socket.generation()
    }

    /// Observable ingress depth, oldest-item age and progress.
    ///
    /// # Errors
    /// Returns a synchronization error for failed metrics ownership.
    pub fn queue_stats(&self) -> Result<QueueStats, Error> {
        self.socket.stats()
    }
}

/// Move a textual key out of an expiry message into zeroizing storage.
fn take_key(message: &mut Value) -> Option<SensitiveString> {
    let fields = message.as_object_mut()?;
    match fields.remove("listenKey")? {
        Value::String(key) => Some(SensitiveString::new(key)),
        other => {
            fields.insert("listenKey".to_owned(), other);
            None
        }
    }
}

/// The documented `/private/ws/<listenKey>` route on `host`.
fn route(mut host: url::Url, key: &UserDataListenKey) -> Result<url::Url, Error> {
    host.path_segments_mut()
        .map_err(|()| Error::Configuration("Margin user-data URI path"))?
        .clear()
        .extend(["private", "ws", key.secret().as_str()]);
    host.set_query(None);
    Ok(host)
}

/// Caller-owned driver of one v2 user-data generation and its key's validity.
#[must_use = "the caller must run and join the Margin user-data driver"]
pub struct UserDataDriver {
    inner: SocketDriver,
    socket: Socket,
    key: DrivenKey,
}

impl UserDataDriver {
    /// Drive the generation until it closes, fails or its recorded validity lapses.
    /// The socket is closed and its accepted events are published before this returns.
    ///
    /// # Errors
    /// Returns lifecycle/consumer failures; transport loss is also a gap event.
    pub async fn run(self) -> Result<(), Error> {
        let Self { inner, socket, key } = self;
        let DrivenKey(watch) = &key;
        let mut changes = watch.validity.subscribe();
        let run = inner.run();
        tokio::pin!(run);
        loop {
            changes.mark_unchanged();
            let validity = watch.get();
            if matches!(validity, KeyValidity::Lapsed(_)) {
                socket.stop();
                return run.await;
            }
            tokio::select! {
                biased;
                result = &mut run => return result,
                // This driver holds a sender, so the channel cannot close here.
                _ = changes.changed() => {}
                () = recheck(watch.clock.as_ref(), validity) => {}
            }
        }
    }
}

/// How long a running driver goes without comparing the validity with the wall clock,
/// and so how late it can notice a lapse after the system slept.
const WALL_CHECK: Duration = Duration::from_mins(1);

/// Wait until a recorded validity should be looked at again; an unstated one never is.
async fn recheck(clock: &dyn Clock, validity: KeyValidity) {
    match validity {
        KeyValidity::Until(until) => {
            let next = clock
                .monotonic_now()
                .checked_add(WALL_CHECK)
                .map_or(until.instant(), |check| check.min(until.instant()));
            clock.wait_until(next).await;
        }
        KeyValidity::Unstated | KeyValidity::Lapsed(_) | KeyValidity::Ended => {
            std::future::pending::<()>().await;
        }
    }
}

/// Single consumer of every accepted event in source order.
pub struct UserDataEvents {
    inner: SocketEvents,
    validity: KeyWatch,
    key_ended: bool,
    retired: Option<u64>,
}

impl UserDataEvents {
    /// Receive the next event. Cancelling the call loses nothing. A key end stops the
    /// generation; keep receiving until [`UserDataEvent::Retired`].
    pub async fn recv(&mut self) -> Option<UserDataEvent> {
        if let Some(generation) = self.retired.take() {
            return Some(UserDataEvent::Retired(generation));
        }
        Some(match self.inner.recv().await? {
            SocketEvent::Established(generation) => UserDataEvent::Established(generation),
            SocketEvent::Data { generation, value } => self.data(generation, value),
            SocketEvent::RecordLoss { generation, error } => {
                UserDataEvent::RecordLoss { generation, error }
            }
            SocketEvent::Gap { generation, error } => UserDataEvent::Gap { generation, error },
            SocketEvent::Retired(generation) => self.retire(generation),
            SocketEvent::ControlLate {
                generation,
                control,
                streams,
                result,
            } => UserDataEvent::UnexpectedControl(unexpected_control(
                &self.inner,
                (generation, control, streams),
                result,
                "unexpected Margin user-data stream control answer",
            )),
            SocketEvent::NativeBinary { generation, .. } => UserDataEvent::Gap {
                generation,
                error: stopped(&self.inner, UNEXPECTED_BINARY),
            },
            SocketEvent::Late { generation, .. } => UserDataEvent::Gap {
                generation,
                error: stopped(
                    &self.inner,
                    Error::Gap("unexpected Margin user-data request answer"),
                ),
            },
        })
    }

    fn data(&mut self, generation: u64, mut value: Value) -> UserDataEvent {
        let end = match value.get("e").and_then(Value::as_str) {
            Some("eventStreamTerminated") => KeyEnd::Terminated {
                event_time: value.get("E").and_then(Value::as_i64),
                payload: value.into(),
            },
            Some("listenKeyExpired") => KeyEnd::Expired {
                listen_key: take_key(&mut value),
                payload: value.into(),
            },
            Some(_) => {
                return match user_payload(value) {
                    Ok(payload) => UserDataEvent::Data {
                        generation,
                        account: EventAccount::of(&payload),
                        payload,
                    },
                    Err(error) => UserDataEvent::RecordLoss { generation, error },
                };
            }
            // A message without an event kind is still accepted evidence.
            None => {
                return UserDataEvent::Data {
                    generation,
                    account: EventAccount::Unknown,
                    payload: UserPayload::Unknown(value.into()),
                };
            }
        };
        self.key_ended = true;
        self.validity.end();
        self.inner.stop();
        UserDataEvent::KeyEnded { generation, end }
    }

    /// Report a lapse once, before the boundary it caused.
    fn retire(&mut self, generation: u64) -> UserDataEvent {
        match self.validity.get() {
            KeyValidity::Lapsed(valid_until) if !self.key_ended => {
                self.key_ended = true;
                self.retired = Some(generation);
                UserDataEvent::KeyEnded {
                    generation,
                    end: KeyEnd::RenewalLapsed { valid_until },
                }
            }
            _ => UserDataEvent::Retired(generation),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SensitiveString, WeightPools};

    #[test]
    fn the_default_host_is_the_published_production_stream() {
        let config = WsConfig::with_pools(&WeightPools::new()).unwrap();
        let key = UserDataListenKey::new(SensitiveString::new("synthetic")).unwrap();
        assert_eq!(
            route(config.user_data, &key).unwrap().as_str(),
            "wss://fstream.binance.com/private/ws/synthetic"
        );
    }
}
