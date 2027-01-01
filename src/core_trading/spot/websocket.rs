// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{
    Config,
    event_payloads::{
        ApiPayload, SessionStatus, UnknownMessage, UserPayload, api_payload, user_payload,
    },
};
use crate::core::decode::malformed;
use crate::core::socket::{QueueStats, SocketDriver, SocketEvents};
use crate::core::{Request, Socket, SocketEvent, zeroized::Zeroized};
use crate::{Error, RequestId, Response};
use tokio::time::Instant;

#[derive(Clone, Copy)]
enum RequestAdmission {
    Native,
    RecoveryStream,
}

/// Caller-owned socket driver. This library creates no hidden tasks or runtime.
///
/// Run `run()` alongside the handle's requests/events, and join it after closing.
#[must_use = "the caller must run and join this driver"]
pub struct ConnectionDriver {
    pub(crate) inner: SocketDriver,
}
impl ConnectionDriver {
    /// Drive the socket on the caller's runtime until its explicit retirement.
    ///
    /// # Errors
    /// Returns lifecycle/consumer errors. Network loss is also delivered as a gap event.
    pub async fn run(self) -> Result<(), Error> {
        self.inner.run().await
    }
}

/// Cloneable WebSocket API request handle, sharing its generation and venue budgets.
#[derive(Clone)]
pub struct WsClient {
    pub(crate) socket: Socket,
    pub(crate) budgets: crate::Budgets,
}
impl WsClient {
    /// Connect with production SBE schema 3:6 responses, or the newer version of schema 3
    /// that Binance answers with once 3:6 is deprecated, and JSON requests.
    /// Timestamps retain microseconds. Run and join the returned caller-owned driver.
    ///
    /// # Errors
    /// Refuses configuration, connection admission or failed SBE negotiation.
    pub async fn connect_sbe(
        mut config: Config,
    ) -> Result<(Self, ApiEvents, ConnectionDriver), Error> {
        config.time_unit = crate::TimeUnit::Microseconds;
        super::config::apply_response_format(&mut config.websocket, true);
        Self::connect_format(
            config,
            crate::core::rate::reserve::ExitEligibility::Ordinary,
            Some(|bytes| {
                super::sbe::schema::decode_api_value(bytes)
                    .map(crate::core::socket::BinaryPayload::Json)
            }),
        )
        .await
    }
    /// Connect the API socket without spawning a task.
    ///
    /// # Errors
    /// Refuses invalid transport configuration or failed handshake/rate admission.
    pub async fn connect(mut config: Config) -> Result<(Self, ApiEvents, ConnectionDriver), Error> {
        super::config::apply_response_format(&mut config.websocket, false);
        Self::connect_format(
            config,
            crate::core::rate::reserve::ExitEligibility::Ordinary,
            None,
        )
        .await
    }
    /// Connect an account-event API socket using reserved native capacity.
    ///
    /// The handshake still costs two shared-IP weight units and one connection
    /// attempt. Requests retain ordinary admission unless an explicit recovery
    /// method selects a sealed nonfinancial stream control. Run and join the
    /// returned driver; this method never spawns a task or reconnects.
    ///
    /// # Errors
    /// As [`Self::connect`], including full native capacity and venue cooldowns.
    pub async fn connect_for_recovery(
        mut config: Config,
    ) -> Result<(Self, ApiEvents, ConnectionDriver), Error> {
        super::config::apply_response_format(&mut config.websocket, false);
        Self::connect_format(
            config,
            crate::core::rate::reserve::ExitEligibility::Eligible,
            None,
        )
        .await
    }

    async fn connect_format(
        mut config: Config,
        handshake_eligibility: crate::core::rate::reserve::ExitEligibility,
        binary_decoder: Option<crate::core::socket::BinaryDecoder>,
    ) -> Result<(Self, ApiEvents, ConnectionDriver), Error> {
        super::config::apply_time_unit(&mut config.websocket, config.time_unit);
        let budgets = config.budgets.clone();
        let (socket, events, driver) = Socket::connect_with_policy(
            config.websocket,
            config.credentials,
            config.clock,
            config.budgets,
            config.timeout,
            crate::core::socket::SocketPolicy {
                handshake: crate::core::Cost {
                    ws_weight: 2,
                    connections: 1,
                    exit: handshake_eligibility,
                    ..Default::default()
                },
                // Spot WebSocket API sockets share the documented API-socket
                // client-message budget: "The WebSocket server will send a
                // `ping frame` every 20 seconds" and client frames stay within
                // the 5-requests-per-second family limit (verified 2026-10-03),
                // bounding this driver's pong stream.
                incoming_limit: 5,
                time_unit: config.time_unit,
                binary_decoder,
                api_key_header: false,
                max_generation_age: Some(std::time::Duration::from_hours(24)),
                connection_window: None,
            },
        )
        .await?;
        Ok((
            Self { socket, budgets },
            ApiEvents {
                inner: events,
                time_unit: config.time_unit,
            },
            ConnectionDriver { inner: driver },
        ))
    }
    pub(crate) async fn execute<R: Request>(
        &self,
        request: &R,
        id: RequestId,
        deadline: Instant,
    ) -> Result<Response<R::Response>, Error> {
        self.execute_with_admission(request, id, deadline, RequestAdmission::Native)
            .await
    }

    pub(crate) async fn execute_read_stream_control<R: crate::core::ReadStreamControl>(
        &self,
        request: &R,
        id: RequestId,
        deadline: Instant,
    ) -> Result<Response<R::Response>, Error> {
        self.execute_with_admission(request, id, deadline, RequestAdmission::RecoveryStream)
            .await
    }

    async fn execute_with_admission<R: Request>(
        &self,
        request: &R,
        id: RequestId,
        deadline: Instant,
        admission: RequestAdmission,
    ) -> Result<Response<R::Response>, Error> {
        let params = crate::core::parameters(request)?;
        request.validate_with_parameters(&params)?;
        let cost = request.cost_with_parameters(&params)?;
        let cost = match admission {
            RequestAdmission::Native => cost,
            RequestAdmission::RecoveryStream => crate::core::Cost {
                exit: crate::core::rate::reserve::ExitEligibility::Eligible,
                ..cost
            },
        };
        let (value, meta) = self.socket.call(R::OP, params, cost, id, deadline).await?;
        let response: Response<R::Response> =
            crate::core::http::decode(R::OP, meta.status, &value, meta)?;
        if R::OP.path == "/account.rateLimits.orders" && response.meta.rates.stated_limits_unusable
        {
            return Err(Error::Transport {
                client_order_ids: response.meta.client_order_ids.clone(),
                operation: R::OP.name,
                outcome: crate::Outcome::ReadFailed,
                failure: Some(crate::TransportFailure::RateEvidenceFailed),
                meta: Some(Box::new(response.meta)),
            });
        }
        Ok(response)
    }
    /// Close promptly, settle unsent work and uncertain sent work, and retire the socket.
    /// Continue draining events, then join the caller-owned driver task.
    ///
    /// # Errors
    /// Returns `Closed` if the generation has already retired.
    pub async fn close(&self) -> Result<(), Error> {
        self.socket.close().await
    }
    /// This handle's immutable generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.socket.generation()
    }
    /// Observable ingress queue lag, without discarding accepted events.
    ///
    /// # Errors
    /// Returns a metrics synchronization error if its owner failed.
    pub fn queue_stats(&self) -> Result<QueueStats, Error> {
        self.socket.stats()
    }

    /// Inspect the current provider authentication session.
    ///
    /// # Errors
    /// Returns typed admission/transport/provider errors without retrying.
    pub async fn session_status(
        &self,
        id: RequestId,
        deadline: Instant,
    ) -> Result<Response<SessionStatus>, Error> {
        self.session(
            "sessionStatus",
            "/session.status",
            false,
            false,
            id,
            deadline,
        )
        .await
    }
    /// Authenticate this connection using its configured Ed25519 credentials.
    /// Other signing types are refused before sending.
    ///
    /// # Errors
    /// Returns validation/admission/transport/provider evidence without retrying.
    pub async fn session_logon(
        &self,
        id: RequestId,
        deadline: Instant,
    ) -> Result<Response<SessionStatus>, Error> {
        self.session("sessionLogon", "/session.logon", true, true, id, deadline)
            .await
    }
    /// Forget connection authentication; this does not cancel any venue orders.
    ///
    /// # Errors
    /// Returns admission/transport/provider evidence without retrying.
    pub async fn session_logout(
        &self,
        id: RequestId,
        deadline: Instant,
    ) -> Result<Response<SessionStatus>, Error> {
        self.session(
            "sessionLogout",
            "/session.logout",
            false,
            true,
            id,
            deadline,
        )
        .await
    }
    async fn session(
        &self,
        name: &'static str,
        path: &'static str,
        signed: bool,
        mutation: bool,
        id: RequestId,
        deadline: Instant,
    ) -> Result<Response<SessionStatus>, Error> {
        let op = crate::core::Operation {
            name,
            path,
            method: "POST",
            security: if signed {
                crate::core::Security::Signed
            } else {
                crate::core::Security::Public
            },
            mutation,
            weight: 2,
            requests_per_second: None,
            requests_per_minute: None,
            success_weight: None,
            partial: None,
            validate_time: super::validation::validate_time,
            definitive: super::validation::definitive,
        };
        let (value, meta) = self
            .socket
            .call(
                op,
                crate::core::Parameters::default(),
                crate::core::Cost {
                    ws_weight: 2,
                    ..Default::default()
                },
                id,
                deadline,
            )
            .await?;
        crate::core::http::decode(op, meta.status, &value, meta)
    }
}

/// API lifecycle and late-response evidence, in source order.
#[derive(Debug)]
#[non_exhaustive]
pub enum ApiEvent {
    /// Connection established; order/account continuity still belongs to the consumer.
    Established(u64),
    /// A response arriving after timeout or caller cancellation, with original attribution.
    LateResponse {
        /// Original socket generation.
        generation: u64,
        /// Original caller request ID.
        id: RequestId,
        /// Exact response evidence.
        result: Result<Response<ApiPayload>, Error>,
    },
    /// A current Spot subscription event, kept separate from market delivery.
    UserData {
        /// Source socket generation.
        generation: u64,
        /// Provider subscription identifier.
        subscription_id: i64,
        /// Typed execution/account payload; balance events are partial updates.
        payload: super::event_payloads::UserPayload,
    },
    /// Provider shutdown notice; caller initiates a new generation explicitly.
    ServerShutdown {
        /// Source generation.
        generation: u64,
        /// When the venue will end this session, in the session's time unit;
        /// `Ok(None)` when the notice does not state it.
        ///
        /// A stated time that is not an integer is `Err(Error::MalformedEvent)`; the notice
        /// itself is still delivered.
        shutdown_time: Result<Option<i64>, Error>,
        /// Exact shutdown notice, retained without a continuity assertion.
        payload: UnknownMessage,
    },
    /// Uncorrelated or future API event, explicitly preserved.
    Unknown {
        /// Socket generation.
        generation: u64,
        /// Redacted provider payload.
        payload: UnknownMessage,
    },
    /// One complete message could not be decoded; the generation remains open.
    ///
    /// Later data is delivered in source order without consumer acknowledgement.
    /// The message can be the reply to a pending request, which cannot then be matched.
    /// That request stays pending until its own deadline; a mutation's outcome is unknown.
    RecordLoss {
        /// Source socket generation.
        generation: u64,
        /// Safe typed cause, without raw message contents.
        error: Error,
    },
    /// Terminal transport, session or control failure; retirement follows.
    Gap {
        /// Socket generation.
        generation: u64,
        /// Typed failure evidence.
        error: Error,
    },
    /// Terminal boundary after all preceding accepted events; no automatic reconnect/replay.
    Retired(u64),
}

/// Single consumer for API lifecycle/late-response evidence.
pub struct ApiEvents {
    time_unit: crate::TimeUnit,
    inner: SocketEvents,
}
impl ApiEvents {
    /// Timestamp units for all payloads and notices in this socket generation.
    #[must_use]
    pub fn time_unit(&self) -> crate::TimeUnit {
        self.time_unit
    }

    /// Drain the next event. Keep draining after close to receive the accepted prefix.
    pub async fn recv(&mut self) -> Option<ApiEvent> {
        Some(match self.inner.recv().await? {
            SocketEvent::Established(g) => ApiEvent::Established(g),
            SocketEvent::Retired(g) => ApiEvent::Retired(g),
            SocketEvent::RecordLoss { generation, error } => {
                ApiEvent::RecordLoss { generation, error }
            }
            SocketEvent::Gap { generation, error } => ApiEvent::Gap { generation, error },
            // This connection never sends stream control messages.
            SocketEvent::ControlLate { generation, .. } => {
                self.inner.stop();
                ApiEvent::Gap {
                    generation,
                    error: Error::Gap("unexpected stream control answer"),
                }
            }
            SocketEvent::NativeBinary { generation, .. } => {
                self.inner.stop();
                ApiEvent::Gap {
                    generation,
                    error: Error::Configuration("unexpected native binary socket payload"),
                }
            }
            SocketEvent::Data { generation, value } => match decode_data(generation, value) {
                Ok(event) => event,
                Err(error) => ApiEvent::RecordLoss { generation, error },
            },
            SocketEvent::Late {
                generation,
                id,
                op,
                mut value,
                meta,
            } => {
                let result = if !(200..300).contains(&meta.status)
                    || value
                        .get("code")
                        .and_then(serde_json::Value::as_i64)
                        .is_some_and(|c| c < 0)
                {
                    Err(crate::core::error::failure_for(
                        *op,
                        meta.status,
                        &value,
                        meta.rates.clone(),
                    )
                    .with_order_ids(meta.client_order_ids.clone()))
                } else {
                    api_payload(op.name, value.take())
                        .map_err(|_| Error::Transport {
                            client_order_ids: meta.client_order_ids.clone(),
                            operation: op.name,
                            outcome: if op.mutation {
                                crate::Outcome::Unknown
                            } else {
                                crate::Outcome::ReadFailed
                            },
                            failure: Some(crate::TransportFailure::ResponseDecodeFailed),
                            meta: Some(Box::new(meta.clone())),
                        })
                        .map(|data| Response { data, meta })
                };
                ApiEvent::LateResponse {
                    generation,
                    id,
                    result,
                }
            }
        })
    }
}

// The loss of an event whose envelope names no usable subscription. Only an event this
// build models is named: the kind of any other is venue text.
fn unattributed(event: serde_json::Value) -> Error {
    let kind = event
        .get("e")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    match (user_payload(event), kind) {
        (Err(error), _) => error,
        (Ok(UserPayload::Unknown(_)), _) | (Ok(_), None) => {
            Error::Gap("Spot subscription identity")
        }
        (Ok(_), Some(kind)) => malformed(&kind, "subscriptionId", "a nonnegative 64-bit integer"),
    }
}

// Decode uncorrelated ingress separately from lifecycle and late-answer mapping.
// Subscription identity is resolved before the owned event leaves its envelope.
fn decode_data(generation: u64, mut value: Zeroized<serde_json::Value>) -> Result<ApiEvent, Error> {
    let notice = value.get("event").unwrap_or(&value);
    if notice.get("e").and_then(serde_json::Value::as_str) == Some("serverShutdown") {
        let (_, shutdown_time) = super::streams::shutdown_notice(notice)?;
        return Ok(ApiEvent::ServerShutdown {
            generation,
            shutdown_time,
            payload: value.take().into(),
        });
    }
    if value.get("event").is_some() {
        let subscription_id = value
            .get("subscriptionId")
            .and_then(serde_json::Value::as_i64)
            .filter(|id| *id >= 0);
        let event = value["event"].take();
        let Some(subscription_id) = subscription_id else {
            return Err(unattributed(event));
        };
        let payload = user_payload(event)?;
        Ok(ApiEvent::UserData {
            generation,
            subscription_id,
            payload,
        })
    } else {
        Ok(ApiEvent::Unknown {
            generation,
            payload: value.take().into(),
        })
    }
}
