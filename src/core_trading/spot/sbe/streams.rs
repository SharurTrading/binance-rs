// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::MarketEvent;
use crate::core::{
    Socket, SocketEvent,
    socket::{QueueStats, SocketEvents, SocketPolicy},
};
use crate::core_trading::spot::{
    Config, ConnectionDriver, Environment, event_payloads::UnknownMessage,
};
use crate::{Budgets, Clock, Credentials, Error, Symbol, TimeUnit};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::Arc, time::Duration};

/// Caller-owned SBE market configuration. Only Ed25519 API keys are supported.
#[derive(Clone, Debug)]
pub struct MarketConfig(Config);
impl MarketConfig {
    /// Select the documented production endpoint with caller-acquired credentials.
    /// No authentication signature is sent on this public market connection.
    ///
    /// # Errors
    /// Refuses non-Ed25519 credentials or invalid endpoint/budget configuration.
    pub fn production(credentials: Credentials) -> Result<Self, Error> {
        if !credentials.is_ed25519() {
            return Err(Error::Validation("SBE streams require Ed25519 credentials"));
        }
        Ok(Self(
            Config::new(Environment::Production)?
                .streams_url("wss://stream-sbe.binance.com:9443")?
                .credentials(credentials),
        ))
    }
    /// Override the endpoint with WSS or an exact loopback fixture host.
    ///
    /// # Errors
    /// Refuses insecure remote URLs or URL credentials.
    pub fn endpoint(mut self, endpoint: &str) -> Result<Self, Error> {
        self.0 = self.0.streams_url(endpoint)?;
        Ok(self)
    }
    /// The venue pool this configuration draws on, the production Spot pool;
    /// `None` once [`MarketConfig::budgets`] replaces it with an explicit owner.
    #[must_use]
    pub fn pool_key(&self) -> Option<crate::PoolKey> {
        self.0.pool_key()
    }
    /// Share the IP owner used by other Spot clients on this same source IP.
    #[must_use]
    pub fn budgets(mut self, budgets: Budgets) -> Self {
        self.0 = self.0.budgets(budgets);
        self
    }
    /// Inject the caller's clock for venue budget accounting.
    ///
    /// Clients sharing one [`WeightPools`](crate::WeightPools) registry must share one
    /// clock (the same `Arc<dyn Clock>`, or wall time for all): each charges the pool's
    /// fixed, aligned windows at the instant its own clock reports.
    #[must_use]
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.0 = self.0.clock(clock);
        self
    }
    /// Bound each transport attempt; no automatic reconnect or replay occurs.
    ///
    /// # Errors
    /// Refuses a zero timeout.
    pub fn timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        self.0 = self.0.timeout(timeout)?;
        Ok(self)
    }
}
/// One validated SBE market stream; symbols retain their provider spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketStream(crate::core_trading::spot::Stream);
impl MarketStream {
    fn new(symbol: &Symbol, suffix: &str) -> Result<Self, Error> {
        if symbol.as_str().contains('@') {
            return Err(Error::Validation("SBE symbol delimiter"));
        }
        let name = format!("{}@{suffix}", symbol.as_str().to_lowercase());
        crate::core_trading::spot::Stream::new(
            name,
            crate::core_trading::spot::Route::Market,
            "sbe",
        )
        .map(Self)
    }
    /// Raw trades.
    ///
    /// # Errors
    /// Refuses a symbol containing stream delimiters or whitespace.
    pub fn trades(symbol: &Symbol) -> Result<Self, Error> {
        Self::new(symbol, "trade")
    }
    /// Best prices; Binance may cull outdated events before delivery.
    ///
    /// # Errors
    /// Refuses a symbol containing stream delimiters or whitespace.
    pub fn best_bid_ask(symbol: &Symbol) -> Result<Self, Error> {
        Self::new(symbol, "bestBidAsk")
    }
    /// Incremental depth, which Binance updates every 20 ms and every 10 ms from
    /// 2026-12-15; the message layout is the same at either speed.
    ///
    /// # Errors
    /// Refuses a symbol containing stream delimiters or whitespace.
    pub fn depth_diff(symbol: &Symbol) -> Result<Self, Error> {
        Self::new(symbol, "depth")
    }
    /// 50ms top-20 finite snapshots.
    ///
    /// # Errors
    /// Refuses a symbol containing stream delimiters or whitespace.
    pub fn depth_snapshot(symbol: &Symbol) -> Result<Self, Error> {
        Self::new(symbol, "depth20")
    }
    /// Exact provider subscription name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.0.name()
    }
}
/// Source-ordered accepted ingress, with no fixed queue capacity.
/// Best bid/ask auto-culling happens at the venue; this client never culls events.
pub struct MarketStreams {
    socket: Socket,
    events: SocketEvents,
}
/// Native data and lifecycle boundaries from one SBE market socket.
#[derive(Debug)]
#[non_exhaustive]
pub enum StreamEvent {
    /// Transport generation established.
    Established(u64),
    /// Decoded native data, timestamped in microseconds.
    Data {
        /// Source socket generation.
        generation: u64,
        /// Native payload.
        payload: MarketEvent,
    },
    /// Documented venue maintenance notice; no continuity across a replacement is assumed.
    ServerShutdown {
        /// Source socket generation.
        generation: u64,
        /// Native event timestamp in microseconds.
        event_time: i64,
        /// When the venue will end this session, in microseconds; `Ok(None)` when
        /// the notice does not state it.
        ///
        /// A stated time that is not an integer is `Err(Error::MalformedEvent)`; the notice
        /// itself is still delivered.
        shutdown_time: Result<Option<i64>, Error>,
        /// Exact shutdown notice, with the envelope of a combined stream if it came in one.
        payload: UnknownMessage,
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
        /// `Some` only for a JSON frame whose `stream` field was a string. `None`
        /// for a binary SBE frame, which names no stream, and for text that was not
        /// JSON or named no stream. The name is public market-data identity;
        /// the raw payload is never retained.
        stream: Option<String>,
        /// Safe typed cause, without raw message contents.
        error: Error,
    },
    /// Terminal transport, session or control failure; retirement follows.
    Gap {
        /// Source socket generation.
        generation: u64,
        /// Safe failure evidence.
        error: Error,
    },
    /// Accepted prefix precedes retirement; join the driver before releasing its owner.
    Retired(u64),
}
impl MarketStreams {
    /// Establish a generation without spawning a task. Run and join the returned driver.
    ///
    /// # Errors
    /// Refuses empty/duplicate subscriptions, the documented 1024 stream limit,
    /// invalid authentication, failed connection admission or handshake.
    pub async fn connect(
        config: MarketConfig,
        streams: &[MarketStream],
    ) -> Result<(Self, ConnectionDriver), Error> {
        if streams.is_empty() || streams.len() > 1024 {
            return Err(Error::Validation("SBE subscription count"));
        }
        let names: BTreeSet<_> = streams.iter().map(MarketStream::name).collect();
        if names.len() != streams.len() {
            return Err(Error::Validation("duplicate SBE subscriptions"));
        }
        let config = config.0;
        let mut url = config.streams;
        url.set_path("/stream");
        url.set_query(None);
        url.query_pairs_mut().append_pair(
            "streams",
            &streams
                .iter()
                .map(MarketStream::name)
                .collect::<Vec<_>>()
                .join("/"),
        );
        let (socket, events, inner) = Socket::connect_with_policy(
            url,
            config.credentials,
            config.clock,
            config.budgets,
            config.timeout,
            SocketPolicy {
                handshake: crate::core::Cost {
                    connections: 1,
                    ..Default::default()
                },
                // Documented SBE stream connection duty cycle: client
                // PING/PONG/JSON frames count against a rate limit of
                // "5 requests per second" (Spot SBE Market Data Streams,
                // WebSocket Limits; verified 2026-10-03).
                incoming_limit: 5,
                time_unit: TimeUnit::Microseconds,
                binary_decoder: Some(super::market::decode_payload),
                api_key_header: true,
                max_generation_age: Some(std::time::Duration::from_hours(24)),
                connection_window: None,
            },
        )
        .await?;
        Ok((Self { socket, events }, ConnectionDriver { inner }))
    }
    /// Next data or boundary. Queue age never triggers dropping or reconnection.
    pub async fn recv(&mut self) -> Option<StreamEvent> {
        Some(match self.events.recv().await? {
            SocketEvent::Established(g) => StreamEvent::Established(g),
            SocketEvent::Retired(g) => StreamEvent::Retired(g),
            // A binary frame or non-JSON text names no stream.
            SocketEvent::RecordLoss { generation, error } => StreamEvent::RecordLoss {
                generation,
                stream: None,
                error,
            },
            SocketEvent::Gap { generation, error } => StreamEvent::Gap { generation, error },
            // This connection never sends stream control messages.
            SocketEvent::ControlLate { generation, .. } => {
                self.events.stop();
                StreamEvent::Gap {
                    generation,
                    error: Error::Gap("unexpected stream control answer"),
                }
            }
            SocketEvent::Late { generation, .. } | SocketEvent::WrongFormat { generation, .. } => {
                self.events.stop();
                StreamEvent::Gap {
                    generation,
                    error: Error::Gap("unexpected SBE market reply"),
                }
            }
            SocketEvent::NativeBinary {
                generation,
                payload,
            } => match native_market_payload(payload) {
                Ok(payload) => StreamEvent::Data {
                    generation,
                    payload,
                },
                Err(error) => {
                    self.events.stop();
                    StreamEvent::Gap { generation, error }
                }
            },
            SocketEvent::Data { generation, value } => {
                let data = value.get("data").unwrap_or(&value);
                if data.get("e").and_then(serde_json::Value::as_str) == Some("serverShutdown") {
                    match crate::core_trading::spot::streams::shutdown_notice(data) {
                        Ok((event_time, shutdown_time)) => StreamEvent::ServerShutdown {
                            generation,
                            event_time,
                            shutdown_time,
                            payload: UnknownMessage::kept(value),
                        },
                        Err(error) => StreamEvent::RecordLoss {
                            generation,
                            stream: envelope_stream(&value),
                            error,
                        },
                    }
                } else {
                    // Decoded from a borrow so a failure can still name the
                    // envelope's stream without cloning every text frame.
                    if let Ok(payload) = MarketEvent::deserialize(&**value) {
                        StreamEvent::Data {
                            generation,
                            payload,
                        }
                    } else {
                        StreamEvent::RecordLoss {
                            generation,
                            stream: envelope_stream(&value),
                            error: Error::Gap("unexpected SBE market text"),
                        }
                    }
                }
            }
        })
    }
    /// Depth, oldest accepted item age, and consumer progress for this generation.
    ///
    /// # Errors
    /// Reports diagnostic owner poisoning without swallowing accepted events.
    pub fn queue_stats(&self) -> Result<QueueStats, Error> {
        self.socket.stats()
    }
    /// Request cancellation. Drain through `Retired`, then join the returned driver.
    ///
    /// # Errors
    /// Returns `Closed` if the owner already stopped.
    pub async fn close(&self) -> Result<(), Error> {
        self.socket.close().await
    }
}

/// The `stream` an undecodable JSON frame's envelope named, if any.
fn envelope_stream(value: &serde_json::Value) -> Option<String> {
    value
        .get("stream")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

fn native_market_payload(payload: Box<dyn std::any::Any + Send>) -> Result<MarketEvent, Error> {
    payload
        .downcast::<MarketEvent>()
        .map(|payload| *payload)
        .map_err(|_| Error::Configuration("SBE native market payload type mismatch"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatched_native_payload_reports_an_invariant_failure() {
        assert!(matches!(
            native_market_payload(Box::new(())),
            Err(Error::Configuration(
                "SBE native market payload type mismatch"
            ))
        ));
    }
}
