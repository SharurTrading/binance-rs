// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Routed market and execution streams with explicit generation boundaries.

use super::{
    Config, ConnectionDriver,
    event_payloads::{MarketPayload, UnknownMessage, market_payload},
};
use crate::Error;
use crate::core::control::{self, Membership};
use crate::core::decode::malformed;
use crate::core::socket::{QueueStats, SocketEvents};
use crate::core::{Socket, SocketEvent};
use tokio::time::Instant;

/// Binance's distinct market-data and execution endpoint routes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Route {
    /// Regular market data.
    Market,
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

fn pairs(streams: &[Stream]) -> Vec<(&str, &'static str)> {
    streams.iter().map(|s| (s.name.as_str(), s.kind)).collect()
}

fn names(streams: &[Stream]) -> Vec<&str> {
    streams.iter().map(|s| s.name.as_str()).collect()
}

/// Lossless, single-consumer ingress for one routed socket generation.
pub struct Streams {
    time_unit: crate::TimeUnit,
    socket: Socket,
    events: SocketEvents,
    membership: Membership,
}
impl Streams {
    /// Timestamp units for every data payload and shutdown notice in this generation.
    #[must_use]
    pub fn time_unit(&self) -> crate::TimeUnit {
        self.time_unit
    }

    /// Connect one market socket without spawning a task.
    ///
    /// With an empty `streams` slice, the client omits the initial stream query
    /// and initializes empty membership. [`Streams::subscribe`] can subsequently
    /// send Binance's documented live subscription control messages.
    ///
    /// # Errors
    /// Refuses duplicate names or more than Binance's documented 1024 subscriptions
    /// per socket.
    pub async fn connect(
        config: Config,
        streams: &[Stream],
    ) -> Result<(Self, ConnectionDriver), Error> {
        let membership = Membership::connect(&pairs(streams))?;
        let mut url = config.streams.clone();
        url.set_path("/stream");
        super::config::apply_time_unit(&mut url, config.time_unit);
        if !streams.is_empty() {
            url.query_pairs_mut()
                .append_pair("streams", &names(streams).join("/"));
        }
        let (socket, events, driver) = Socket::connect_with_policy(
            url,
            None,
            config.clock,
            config.budgets,
            config.timeout,
            crate::core::socket::SocketPolicy {
                handshake: crate::core::Cost {
                    connections: 1,
                    ..Default::default()
                },
                // Documented connection duty cycle: "WebSocket connections have
                // a limit of 5 incoming messages per second", each a ping, a pong
                // or a JSON control message (Spot WebSocket Streams, WebSocket
                // Limits; verified 2026-10-10).
                incoming_limit: 5,
                time_unit: config.time_unit,
                binary_decoder: None,
                api_key_header: false,
                max_generation_age: Some(std::time::Duration::from_hours(24)),
                connection_window: None,
            },
        )
        .await?;
        Ok((
            Self {
                time_unit: config.time_unit,
                socket,
                events,
                membership,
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
            SocketEvent::NativeBinary { generation, .. }
            | SocketEvent::WrongFormat { generation, .. } => {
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
                let data = value.get("data").unwrap_or(&value);
                if data.get("e").and_then(serde_json::Value::as_str) == Some("serverShutdown") {
                    return Some(match shutdown_notice(data) {
                        Ok((event_time, shutdown_time)) => StreamEvent::ServerShutdown {
                            generation,
                            event_time,
                            shutdown_time,
                            payload: UnknownMessage::kept(value),
                        },
                        Err(error) => StreamEvent::RecordLoss {
                            generation,
                            stream: value
                                .get("stream")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned),
                            error,
                        },
                    });
                }
                let decoded = {
                    let name = value.get("stream").and_then(serde_json::Value::as_str);
                    let kind = name.and_then(|name| self.membership.kind(name));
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
                    error: Error::Gap("unexpected market request response"),
                }
            }
            SocketEvent::ControlLate {
                generation,
                control,
                streams,
                result,
            } => StreamEvent::LateControl {
                generation,
                control,
                streams,
                result,
            },
        })
    }
    /// Add `streams` to this open socket with one `SUBSCRIBE` control message.
    ///
    /// Data for the added streams arrives in this generation, decoded like the
    /// streams named at connect. Ingress keeps accumulating while the call waits.
    /// The message is charged with pongs against the connection's documented
    /// incoming-message ceiling, whose last slot stays reserved for a pong.
    /// Nothing is resubscribed after a reconnect: a new
    /// generation carries only the streams its own `connect` and calls name.
    ///
    /// # Errors
    /// Unsent: an empty or duplicated set, a user-data socket,
    /// more than 1024 streams on the socket, an expired deadline, or
    /// [`Error::Admission`] when the incoming-message ceiling has no slot a
    /// control may take; its last slot stays reserved for a pong.
    /// [`Error::ControlRefused`] carries the venue's code when it refuses. A lost
    /// answer is [`crate::Outcome::Unknown`]; ask [`Streams::list_subscriptions`].
    pub async fn subscribe(&mut self, streams: &[Stream], deadline: Instant) -> Result<(), Error> {
        control::subscribe(
            &self.socket,
            &mut self.membership,
            &pairs(streams),
            deadline,
        )
        .await
    }

    /// Remove `streams` from this open socket with one `UNSUBSCRIBE` control message.
    ///
    /// The generation stays open. Frames the venue sent before it applied the
    /// change are still delivered and decoded.
    ///
    /// # Errors
    /// Unsent: an empty or duplicated set, a stream this socket never subscribed,
    /// a user-data socket, an expired deadline, or [`Error::Admission`] when the
    /// incoming-message ceiling has no slot a control may take; its last slot
    /// stays reserved for a pong.
    /// [`Error::ControlRefused`] carries the venue's code when it refuses. A lost
    /// answer is [`crate::Outcome::Unknown`] and the streams stay counted.
    pub async fn unsubscribe(
        &mut self,
        streams: &[Stream],
        deadline: Instant,
    ) -> Result<(), Error> {
        control::unsubscribe(
            &self.socket,
            &mut self.membership,
            &names(streams),
            deadline,
        )
        .await
    }

    /// The venue's own list of this socket's subscriptions, from `LIST_SUBSCRIPTIONS`.
    ///
    /// # Errors
    /// Unsent: a user-data socket, an expired deadline, or [`Error::Admission`]
    /// when the incoming-message ceiling has no slot a control may take; its
    /// last slot stays reserved for a pong.
    /// [`Error::ControlRefused`] carries the venue's code when it refuses; a lost
    /// answer is [`crate::Outcome::ReadFailed`].
    pub async fn list_subscriptions(&self, deadline: Instant) -> Result<Vec<String>, Error> {
        control::list(&self.socket, deadline).await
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
        /// frame was not JSON or its envelope named no stream, as with an
        /// unenveloped shutdown notice. The name is public market-data identity;
        /// the raw payload is never retained.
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
    /// Venue notice preceding disconnection; it does not retire this generation.
    ServerShutdown {
        /// Source socket generation.
        generation: u64,
        /// Provider event timestamp in this generation's `Streams::time_unit`.
        event_time: i64,
        /// When the venue will end this session, in the same unit; `Ok(None)` when
        /// the notice does not state it.
        ///
        /// A stated time that is not an integer is `Err(Error::MalformedEvent)`; the notice
        /// itself is still delivered.
        shutdown_time: Result<Option<i64>, Error>,
        /// Exact shutdown notice, with the envelope of a combined stream if it came in one.
        payload: UnknownMessage,
    },
    /// A control answer that arrived after its caller stopped waiting.
    LateControl {
        /// Original socket generation.
        generation: u64,
        /// The control message this answers.
        control: crate::StreamControl,
        /// Stream names the message carried; empty for a list.
        streams: Vec<String>,
        /// `None` for a confirmed `SUBSCRIBE` or `UNSUBSCRIBE`, the venue's list
        /// for `LIST_SUBSCRIPTIONS`, or the venue's refusal.
        result: Result<Option<Vec<String>>, Error>,
    },
    /// Terminal boundary after the generation's accepted prefix.
    Retired(u64),
}

/// The event time and stated shutdown time of a `serverShutdown` notice.
///
/// # Errors
/// Refuses a notice without an integer event time. A shutdown time that is present
/// but not an integer is reported in place, so the notice still arrives.
pub(crate) fn shutdown_notice(
    data: &serde_json::Value,
) -> Result<(i64, Result<Option<i64>, Error>), Error> {
    let malformed = |field| malformed("serverShutdown", field, "a 64-bit integer");
    let event_time = data
        .get("E")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| malformed("E"))?;
    let shutdown_time = match data.get("T") {
        None => Ok(None),
        Some(time) => time.as_i64().map(Some).ok_or_else(|| malformed("T")),
    };
    Ok((event_time, shutdown_time))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "synthetic notices must be read")]
mod tests {
    use super::shutdown_notice;
    use serde_json::json;

    #[test]
    fn stated_shutdown_time_is_kept_and_an_absent_one_is_not_invented() {
        assert!(matches!(
            shutdown_notice(&json!({"e": "serverShutdown", "E": 3, "T": 9})),
            Ok((3, Ok(Some(9))))
        ));
        assert!(matches!(
            shutdown_notice(&json!({"e": "serverShutdown", "E": 3})),
            Ok((3, Ok(None)))
        ));
    }

    #[test]
    fn malformed_shutdown_time_is_reported_without_losing_the_notice() {
        for time in [json!("soon"), json!(null), json!(1.5)] {
            let (event_time, shutdown_time) =
                shutdown_notice(&json!({"e": "serverShutdown", "E": 3, "T": time})).unwrap();
            assert_eq!(event_time, 3);
            assert_eq!(
                shutdown_time.unwrap_err().to_string(),
                "malformed serverShutdown event at T: expected a 64-bit integer"
            );
        }
    }

    #[test]
    fn notice_without_an_integer_event_time_is_malformed() {
        for notice in [
            json!({"e": "serverShutdown", "T": 9}),
            json!({"e": "serverShutdown", "E": "now"}),
        ] {
            assert_eq!(
                shutdown_notice(&notice).unwrap_err().to_string(),
                "malformed serverShutdown event at E: expected a 64-bit integer"
            );
        }
    }
}
