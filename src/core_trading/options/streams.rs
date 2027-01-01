// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Routed market and execution streams with explicit generation boundaries.

use super::{
    Config,
    event_payloads::{MarketPayload, UserPayload, market_payload, user_payload},
};
use crate::core::socket::{QueueStats, SocketEvents};
use crate::core::{Socket, SocketEvent};
use crate::{Error, SensitiveString};
use std::collections::BTreeMap;

// Binance Options Market Streams, Connect (verified 2026-10-10): ten
// incoming messages per second and a connection lifetime of 24 hours.
// https://developers.binance.com/docs/derivatives/option/websocket-market-streams
fn socket_policy() -> crate::core::socket::SocketPolicy {
    crate::core::socket::SocketPolicy {
        handshake: crate::core::Cost::default(),
        incoming_limit: 10,
        time_unit: crate::TimeUnit::Milliseconds,
        binary_decoder: None,
        api_key_header: false,
        max_generation_age: Some(std::time::Duration::from_hours(24)),
        connection_window: None,
    }
}

/// Binance's distinct market-data and execution endpoint routes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Route {
    /// High performance market data.
    Public,
    /// Regular market data.
    Market,
    /// Account and order execution events.
    Private,
}
/// A validated documented stream name and its required route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    name: String,
    route: Route,
    kind: &'static str,
}
impl Stream {
    pub(crate) fn new(name: String, route: Route, kind: &'static str) -> Result<Self, Error> {
        if name.is_empty()
            || name.chars().any(char::is_whitespace)
            || name.contains(['/', '?', '&', '#', '{', '}'])
        {
            return Err(Error::Validation("stream name"));
        }
        Ok(Self { name, route, kind })
    }
    /// Exact wire stream name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The required routed endpoint.
    #[must_use]
    pub fn route(&self) -> Route {
        self.route
    }
}

/// Lossless, single-consumer ingress for one routed socket generation.
pub struct Streams {
    socket: Socket,
    events: SocketEvents,
    kinds: BTreeMap<String, &'static str>,
    private: bool,
}
impl Streams {
    /// Connect a set of market subscriptions without spawning a task.
    ///
    /// # Errors
    /// Refuses mixed routes, duplicate names, or more than Binance's documented
    /// 200 subscriptions per socket. Open distinct sockets for distinct routes.
    pub async fn connect(
        config: Config,
        streams: &[Stream],
    ) -> Result<(Self, ConnectionDriver), Error> {
        let route = streams
            .first()
            .ok_or(Error::Validation("empty subscription set"))?
            .route;
        if streams.len() > 200 {
            return Err(Error::Validation("documented 200 streams per socket"));
        }
        let mut kinds = BTreeMap::new();
        for s in streams {
            if s.route != route || kinds.insert(s.name.clone(), s.kind).is_some() {
                return Err(Error::Validation("mixed routes or duplicate streams"));
            }
        }
        let mut url = config.streams.clone();
        url.set_path(match route {
            Route::Public => "/public/stream",
            Route::Market => "/market/stream",
            Route::Private => return Err(Error::Validation("private market subscription")),
        });
        url.query_pairs_mut().append_pair(
            "streams",
            &streams
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join("/"),
        );
        let (socket, events, driver) = Socket::connect_with_policy(
            url,
            None,
            config.clock,
            config.budgets,
            config.timeout,
            socket_policy(),
        )
        .await?;
        Ok((
            Self {
                socket,
                events,
                kinds,
                private: false,
            },
            ConnectionDriver { inner: driver },
        ))
    }
    /// Connect one user-data listen key through the documented raw stream path.
    /// The caller renews the listen key through the documented REST operation;
    /// renewals do not imply execution continuity, and expiration is an explicit event.
    ///
    /// # Errors
    /// Refuses an empty listen key or failed connection.
    pub async fn user_data(
        config: Config,
        listen_key: &SensitiveString,
    ) -> Result<(Self, ConnectionDriver), Error> {
        if listen_key.as_str().is_empty() {
            return Err(Error::Validation("empty listen key"));
        }
        let mut url = config.streams.clone();
        url.set_path("/private/ws/");
        url.path_segments_mut()
            .map_err(|()| Error::Configuration("private stream URL"))?
            .pop_if_empty()
            .push(listen_key.as_str());
        let (socket, events, driver) = Socket::connect_with_policy(
            url,
            None,
            config.clock,
            config.budgets,
            config.timeout,
            socket_policy(),
        )
        .await?;
        Ok((
            Self {
                socket,
                events,
                kinds: BTreeMap::new(),
                private: true,
            },
            ConnectionDriver { inner: driver },
        ))
    }
    /// Next source-ordered data/lifecycle event. Backlog never discards a fact.
    /// A malformed complete record reports loss and keeps later ingress on this generation.
    pub async fn recv(&mut self) -> Option<StreamEvent> {
        Some(match self.events.recv().await? {
            SocketEvent::Established(g) => StreamEvent::Established(g),
            SocketEvent::Retired(g) => StreamEvent::Retired(g),
            // A frame lost below the envelope (not JSON) names no stream.
            SocketEvent::RecordLoss { generation, error } => StreamEvent::RecordLoss {
                generation,
                stream: None,
                error,
            },
            SocketEvent::Gap { generation, error } => StreamEvent::Gap { generation, error },
            SocketEvent::NativeBinary { generation, .. } => {
                self.events.stop();
                StreamEvent::Gap {
                    generation,
                    error: Error::Configuration("unexpected native binary socket payload"),
                }
            }
            SocketEvent::Data {
                generation,
                mut value,
            } => {
                let decoded = if self.private {
                    user_payload(value)
                        .map(StreamPayload::User)
                        // A user-data envelope's name can carry the listen key,
                        // so it is never surfaced.
                        .map_err(|error| (None, error))
                } else {
                    let name = value.get("stream").and_then(serde_json::Value::as_str);
                    let kind = name.and_then(|name| self.kinds.get(name)).copied();
                    let name = name.map(str::to_owned);
                    match (name, kind, value.get_mut("data")) {
                        // A payload that does not decode is attributed to the
                        // stream its envelope named; the name is handed back with
                        // the error rather than cloned for every record.
                        (Some(name), Some(kind), Some(data)) => {
                            match market_payload(kind, data.take()) {
                                Ok(payload) => Ok(StreamPayload::Market {
                                    stream: name,
                                    payload,
                                }),
                                Err(error) => Err((Some(name), error)),
                            }
                        }
                        // A stream name this build did not subscribe or model is
                        // retained evidence on a live socket, not a continuity
                        // break. A malformed envelope, or a malformed payload of a
                        // known kind, is a record loss.
                        (Some(name), None, Some(data)) => Ok(StreamPayload::Market {
                            stream: name,
                            payload: MarketPayload::Unknown(data.take().into()),
                        }),
                        // An envelope without a string `stream` names nothing; one
                        // that named a stream but carried no `data` lost that
                        // stream's record.
                        (name, _, _) => {
                            Err((name, Error::Gap("unexpected combined stream envelope")))
                        }
                    }
                };
                match decoded {
                    Ok(payload) => StreamEvent::Data {
                        generation,
                        payload,
                    },
                    Err((stream, error)) => StreamEvent::RecordLoss {
                        generation,
                        stream,
                        error,
                    },
                }
            }
            SocketEvent::Late { generation, .. } => {
                self.events.stop();
                StreamEvent::Gap {
                    generation,
                    error: Error::Gap("unexpected Options stream request response"),
                }
            }
            SocketEvent::ControlLate {
                generation,
                control,
                streams,
                result,
            } => {
                self.events.stop();
                StreamEvent::UnexpectedControl {
                    generation,
                    error: Error::Gap("unexpected Options stream control response"),
                    control,
                    streams,
                    result,
                }
            }
        })
    }
    /// Request retirement, drain through `Retired`, and join the caller-owned driver.
    ///
    /// # Errors
    /// Returns `Closed` if the driver already retired.
    pub async fn close(&self) -> Result<(), Error> {
        self.socket.close().await
    }
    /// Immutable source generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.socket.generation()
    }
    /// Ingress backlog diagnostics.
    ///
    /// # Errors
    /// Returns a synchronization error if the metrics owner failed.
    pub fn queue_stats(&self) -> Result<QueueStats, Error> {
        self.socket.stats()
    }
}

/// Typed data inside a stream event.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StreamPayload {
    /// A market stream retains its exact subscribed stream identity.
    Market {
        /// Subscription name, including interval/update speed where applicable.
        stream: String,
        /// Provider-native market payload.
        payload: MarketPayload,
    },
    /// Account, position, order and execution evidence, without deriving portfolio policy.
    User(UserPayload),
}

/// Source-ordered ingress and explicit lifecycle boundaries.
#[derive(Debug)]
#[non_exhaustive]
pub enum StreamEvent {
    /// Socket established; consumers still establish their required state.
    Established(u64),
    /// Accepted provider fact.
    Data {
        /// Original socket generation.
        generation: u64,
        /// Typed provider payload.
        payload: StreamPayload,
    },
    /// One complete message could not be decoded; the generation remains open.
    ///
    /// Later data is delivered in source order without consumer acknowledgement.
    RecordLoss {
        /// Source socket generation.
        generation: u64,
        /// Combined-stream name the lost record's envelope carried, exactly as
        /// received.
        ///
        /// `Some` when the frame was a JSON object whose `stream` field was a
        /// string, though its `data` was missing or did not decode. `None` when the
        /// frame was not JSON, its envelope named no stream, or it arrived on a
        /// user-data socket, whose envelope name can carry the listen key. The
        /// name is public market-data identity; the raw payload is never retained.
        stream: Option<String>,
        /// Safe typed cause, without raw message contents.
        error: Error,
    },
    /// Terminal transport, session or control failure; retirement follows.
    Gap {
        /// Original socket generation.
        generation: u64,
        /// Typed cause.
        error: Error,
    },
    /// Unexpected control evidence on a generation without an Options control API.
    /// The transport retires after preserving its accepted prefix and this failure.
    UnexpectedControl {
        /// Original socket generation.
        generation: u64,
        /// Typed protocol failure; this record does not imply control success.
        error: Error,
        /// Native control method that produced the unexpected answer.
        control: crate::StreamControl,
        /// Exact stream identities carried by the control request.
        streams: Vec<String>,
        /// Native late answer, including its venue refusal or subscription list.
        result: Result<Option<Vec<String>>, Error>,
    },
    /// Terminal boundary after the generation's accepted prefix.
    Retired(u64),
}

/// Caller-owned driver; run on the caller runtime and join after retirement.
#[must_use = "the caller must run and join this driver"]
pub struct ConnectionDriver {
    pub(crate) inner: crate::core::socket::SocketDriver,
}
impl ConnectionDriver {
    /// Drive until explicit retirement, without starting hidden tasks.
    ///
    /// # Errors
    /// Returns lifecycle/consumer errors; transport loss also emits a gap event.
    pub async fn run(self) -> Result<(), Error> {
        self.inner.run().await
    }
}
