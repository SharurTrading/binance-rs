// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Caller-driven Margin risk sockets and recommended listen-token subscriptions.
use super::{
    AccountScope, ListenToken,
    event_payloads::{UnknownMessage, UserPayload, user_payload},
};
use crate::core::socket::{QueueStats, SocketDriver, SocketEvents, SocketPolicy};
use crate::core::{
    Cost, Operation, PoolEnvironment, Security, Socket, SocketEvent, SocketUri, VenuePool,
};
use crate::{
    AccountKey, Budgets, Clock, Error, RequestId, Response, SensitiveString, StreamControl,
    SystemClock, WeightPools,
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

// Margin listen-token subscriptions use the Spot API route and its two-weight
// handshake; risk streams only count one connection. Both use five incoming
// messages per second and a 24-hour connection lifetime (verified 2026-10-10).
// https://developers.binance.com/en/docs/products/margin-trading/listen-token-data-stream
// https://developers.binance.com/docs/binance-spot-api-docs/websocket-api/rate-limits
// https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream
pub(super) fn socket_policy(ws_weight: u64) -> SocketPolicy {
    SocketPolicy {
        handshake: Cost {
            connections: 1,
            ws_weight,
            ..Cost::default()
        },
        incoming_limit: 5,
        time_unit: crate::TimeUnit::Milliseconds,
        binary_decoder: None,
        api_key_header: false,
        max_generation_age: Some(std::time::Duration::from_hours(24)),
        connection_window: None,
    }
}

/// Explicit production Margin socket endpoints and caller-owned connection budgets.
/// The API weight/connection owner defaults to the process Spot production pool.
/// SAPI REST has independent endpoint scopes; explicit `budgets` selects another owner.
/// The v2 user-data socket answers to the Futures production pool, whose host serves it.
/// The risk socket answers to its own host's pool, so a refusal there holds no request
/// or cancel of another product.
/// Margin uses the [same API route](https://developers.binance.com/en/docs/products/margin-trading/listen-token-data-stream);
/// its [API limits](https://developers.binance.com/legacy-docs/binance-spot-api-docs/websocket-api/rate-limits)
/// accumulate weight per IP across all connections and limit connections per IP.
#[derive(Clone)]
pub struct WsConfig {
    api: url::Url,
    risk: url::Url,
    pub(super) user_data: url::Url,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) budgets: Budgets,
    pub(super) user_data_budgets: Budgets,
    risk_budgets: Budgets,
    pub(super) timeout: Duration,
}
impl WsConfig {
    /// Configure documented production API/risk routes without starting tasks.
    ///
    /// # Errors
    /// Returns invalid endpoint or venue-budget configuration errors.
    pub fn new() -> Result<Self, Error> {
        Self::with_pools(WeightPools::process())
    }
    /// Configure production routes with an explicit Spot production IP registry.
    /// Use an independent registry for synthetic fixtures; clients sharing this registry
    /// share API weight and connection admission with other Spot clients drawn from it.
    ///
    /// # Errors
    /// Returns invalid endpoint or venue-budget configuration errors.
    pub fn with_pools(pools: &WeightPools) -> Result<Self, Error> {
        Self::drawn(pools, None)
    }
    /// Configure production routes like [`WsConfig::new`], with the account owner
    /// the process's registry keeps for `account` in the Spot production pool, shared
    /// with every Spot configuration and Margin socket configuration given an equal
    /// key.
    ///
    /// # Errors
    /// Returns invalid endpoint or venue-budget configuration errors.
    pub fn new_for_account(account: &AccountKey) -> Result<Self, Error> {
        Self::with_pools_for_account(WeightPools::process(), account)
    }
    /// Configure like [`WsConfig::new_for_account`], drawing both the Spot IP budget
    /// and the keyed account owner from `pools` instead of the process's registry.
    ///
    /// # Errors
    /// Returns invalid endpoint or venue-budget configuration errors.
    pub fn with_pools_for_account(
        pools: &WeightPools,
        account: &AccountKey,
    ) -> Result<Self, Error> {
        Self::drawn(pools, Some(account))
    }
    fn drawn(pools: &WeightPools, account: Option<&AccountKey>) -> Result<Self, Error> {
        Ok(Self {
            api: crate::core::validate_url("wss://ws-api.binance.com:443/ws-api/v3", true)?,
            risk: crate::core::validate_url("wss://margin-stream.binance.com", true)?,
            user_data: crate::core::validate_url("wss://fstream.binance.com", true)?,
            clock: Arc::new(SystemClock),
            budgets: pools.draw(VenuePool::Spot, PoolEnvironment::Production, account)?,
            user_data_budgets: pools.draw(
                VenuePool::Futures,
                PoolEnvironment::Production,
                account,
            )?,
            risk_budgets: pools.draw(
                VenuePool::MarginRisk,
                PoolEnvironment::Production,
                account,
            )?,
            timeout: Duration::from_secs(10),
        })
    }
    /// Use a caller's signing/expiry clock.
    ///
    /// Clients sharing one [`WeightPools`](crate::WeightPools) registry must share one
    /// clock (the same `Arc<dyn Clock>`, or wall time for all): each charges the pool's
    /// fixed, aligned windows at the instant its own clock reports.
    #[must_use]
    pub fn clock(mut self, value: Arc<dyn Clock>) -> Self {
        self.clock = value;
        self
    }
    /// The venue pool the listen-token socket draws on, the production Spot pool;
    /// `None` once [`WsConfig::budgets`] replaces it with an explicit owner.
    /// The v2 user-data socket's is [`WsConfig::user_data_pool_key`] and the risk
    /// socket's is [`WsConfig::risk_pool_key`].
    #[must_use]
    pub fn pool_key(&self) -> Option<crate::PoolKey> {
        self.budgets.pool_key()
    }
    /// Select an explicit API weight/connection owner. Margin SAPI endpoint scopes
    /// remain independent of Spot aggregate weight, including under a common owner.
    /// The v2 user-data and risk sockets take only their connection window from this
    /// owner: a refusal there still holds the pool of the host that refused, until
    /// [`WsConfig::user_data_budgets`] or [`WsConfig::risk_budgets`] is set as well.
    #[must_use]
    pub fn budgets(mut self, value: Budgets) -> Self {
        self.budgets = value;
        self
    }
    /// The venue pool whose holds govern the v2 user-data socket: the production
    /// Futures pool, whose host serves it. `None` once
    /// [`WsConfig::user_data_budgets`] replaces it with an explicit owner.
    #[must_use]
    pub fn user_data_pool_key(&self) -> Option<crate::PoolKey> {
        self.user_data_budgets.pool_key()
    }
    /// Select the owner whose holds govern the v2 user-data socket. A refusal or ban
    /// there holds this owner only. The attempt is still counted in the five-minute
    /// connection window of [`WsConfig::budgets`], whose holds it neither reads nor sets.
    #[must_use]
    pub fn user_data_budgets(mut self, value: Budgets) -> Self {
        self.user_data_budgets = value;
        self
    }
    /// The venue pool whose holds govern the risk socket: that host's own. `None` once
    /// [`WsConfig::risk_budgets`] replaces it with an explicit owner.
    #[must_use]
    pub fn risk_pool_key(&self) -> Option<crate::PoolKey> {
        self.risk_budgets.pool_key()
    }
    /// Select the owner whose holds govern the risk socket. A refusal or ban there
    /// holds this owner only. The attempt is still counted in the five-minute
    /// connection window of [`WsConfig::budgets`], whose holds it neither reads nor sets.
    #[must_use]
    pub fn risk_budgets(mut self, value: Budgets) -> Self {
        self.risk_budgets = value;
        self
    }
    /// Read, observe and release the holds of the risk host. No other configuration
    /// draws on that pool, so whoever uses the risk stream must release a ban the venue
    /// gave no timing for here. It must also pace its own redials: only an answered
    /// refusal sets a hold, not a ban that merely drops the connection.
    #[must_use]
    pub fn risk_hold_control(&self) -> crate::HoldControl {
        self.risk_budgets.hold_control()
    }
    /// Override the WebSocket API endpoint, permitting insecure exact loopback fixtures.
    ///
    /// # Errors
    /// Refuses insecure remote or credential-bearing URLs.
    pub fn api_url(mut self, value: &str) -> Result<Self, Error> {
        self.api = crate::core::validate_url(value, true)?;
        Ok(self)
    }
    /// Override the risk endpoint, permitting insecure exact loopback fixtures.
    ///
    /// # Errors
    /// Refuses insecure remote or credential-bearing URLs.
    pub fn risk_url(mut self, value: &str) -> Result<Self, Error> {
        self.risk = crate::core::validate_url(value, true)?;
        Ok(self)
    }
    /// Override the v2 user-data stream host, permitting insecure exact loopback
    /// fixtures. The documented `/private/ws/<listenKey>` path is always appended.
    ///
    /// # Errors
    /// Refuses insecure remote or credential-bearing URLs.
    pub fn user_data_url(mut self, value: &str) -> Result<Self, Error> {
        self.user_data = crate::core::validate_url(value, true)?;
        Ok(self)
    }
    /// Set the connect/transport timeout.
    ///
    /// # Errors
    /// Refuses zero or unrepresentable durations.
    pub fn timeout(mut self, value: Duration) -> Result<Self, Error> {
        if value.is_zero() || self.clock.monotonic_now().checked_add(value).is_none() {
            return Err(Error::Configuration("Margin socket timeout"));
        }
        self.timeout = value;
        Ok(self)
    }
}
/// Caller-owned driver; run on the caller's runtime and join after draining retirement.
#[must_use = "the caller must run and join the Margin socket driver"]
pub struct ConnectionDriver {
    inner: SocketDriver,
}
impl ConnectionDriver {
    /// Drive the generation until closed; transport gaps are also delivered in source order.
    ///
    /// # Errors
    /// Returns lifecycle/consumer failures.
    pub async fn run(self) -> Result<(), Error> {
        self.inner.run().await
    }
}
/// Caller-authorized subscription using an issued token's mode and expiry evidence.
#[derive(Clone, Debug, Serialize)]
pub struct SubscribeToken {
    #[serde(rename = "listenToken")]
    token: SensitiveString,
    #[serde(skip)]
    expiration_time: u64,
    #[serde(skip)]
    scope: AccountScope,
}
impl SubscribeToken {
    /// Preserve token expiry and request account mode. Dispatch rechecks expiry before send.
    ///
    /// # Errors
    /// Refuses an empty token or unrepresentable venue expiry.
    pub fn new(token: &ListenToken) -> Result<Self, Error> {
        if token.receipt.token.as_str().is_empty() {
            return Err(Error::Validation("empty Margin listen token"));
        }
        let expiration_time = u64::try_from(token.receipt.expiration_time)
            .map_err(|_| Error::Validation("Margin token expiry"))?;
        Ok(Self {
            token: token.receipt.token.clone(),
            expiration_time,
            scope: token.scope.clone(),
        })
    }
    /// Caller-selected source account scope, retained from token issuance.
    #[must_use]
    pub fn scope(&self) -> &AccountScope {
        &self.scope
    }
}
/// Native token subscription acknowledgment; unknown future fields retained.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Subscription {
    /// Venue subscription identity, scoped to this socket generation.
    #[serde(rename = "subscriptionId")]
    pub subscription_id: i64,
    /// Venue expiration value retained exactly. Documentation examples have inconsistent
    /// units; this field never overrides the REST token's millisecond authority.
    #[serde(rename = "expirationTime")]
    pub expiration_time: i64,
    /// Future native evidence with redacted diagnostics.
    #[serde(flatten)]
    pub extra: UnknownMessage,
}
const SUBSCRIBE: Operation = Operation {
    name: "userDataStreamSubscribeListenToken",
    path: "/userDataStream.subscribe.listenToken",
    method: "POST",
    security: Security::Public,
    mutation: true,
    weight: 2,
    scope: crate::core::WeightScope::Ip,
    requests_per_second: None,
    requests_per_minute: None,
    success_weight: None,
    partial: None,
    definitive: super::validation::definitive,
    validate_time: super::validation::validate_time,
};
fn decode_subscription(
    value: &serde_json::Value,
    meta: crate::ResponseMeta,
) -> Result<Response<Subscription>, Error> {
    let result: Response<Subscription> =
        crate::core::http::decode(SUBSCRIBE, meta.status, value, meta)?;
    let negative = [
        ("subscriptionId", result.data.subscription_id),
        ("expirationTime", result.data.expiration_time),
    ]
    .into_iter()
    .find(|(_, value)| *value < 0);
    if let Some((field, _)) = negative {
        return Err(crate::core::http::refused_response(
            &result.meta,
            SUBSCRIBE.unconfirmed(),
            crate::core::decode::malformed_field(field, "a nonnegative 64-bit integer"),
        ));
    }
    Ok(result)
}

/// Cloneable handle for recommended Margin listen-token subscriptions.
/// No authenticated session is needed. Pending late replies retain attribution.
#[derive(Clone)]
pub struct WsClient {
    socket: Socket,
}
impl WsClient {
    /// Connect without spawning tasks. Run and join the returned driver explicitly.
    ///
    /// # Errors
    /// Returns connection admission/transport errors before accepting the socket.
    pub async fn connect(config: WsConfig) -> Result<(Self, ApiEvents, ConnectionDriver), Error> {
        let (socket, inner, driver) = Socket::connect_with_policy(
            config.api,
            None,
            config.clock,
            config.budgets,
            config.timeout,
            socket_policy(2),
        )
        .await?;
        Ok((
            Self { socket },
            ApiEvents { inner },
            ConnectionDriver { inner: driver },
        ))
    }
    /// Subscribe or renew using the issued token, once. Expiry is rechecked before send.
    /// Caller cancellation never authorizes replay; late answers remain socket events.
    ///
    /// # Errors
    /// Returns expired authority/admission before send or typed ambiguous/provider evidence.
    pub async fn subscribe_listen_token(
        &self,
        request: &SubscribeToken,
        id: RequestId,
        deadline: tokio::time::Instant,
    ) -> Result<Response<Subscription>, Error> {
        let (value, meta) = self
            .socket
            .call(
                SUBSCRIBE,
                crate::core::parameters(request)?,
                Cost {
                    ws_weight: 2,
                    authority_expiry: Some(request.expiration_time),
                    ..Cost::default()
                },
                id,
                deadline,
            )
            .await?;
        decode_subscription(&value, meta)
    }

    /// Request shutdown promptly; drain events through retirement, then join the driver.
    ///
    /// # Errors
    /// Returns `Closed` for an already retired socket.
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
/// Source-ordered API subscription evidence and explicit socket generation boundaries.
#[derive(Debug)]
#[non_exhaustive]
pub enum ApiEvent {
    /// Unexpected transport control evidence with an explicit typed invariant failure.
    UnexpectedControl(UnexpectedControl),
    /// Socket established; this does not establish account state continuity.
    Established(u64),
    /// Native Margin partial update or execution evidence.
    UserData {
        /// Source socket generation.
        generation: u64,
        /// Native subscription ID; do not reuse it across generations.
        subscription_id: i64,
        /// Native event with asset identity and snapshot/update distinction.
        payload: UserPayload,
    },
    /// Late subscription reply retains request identity and safe rate metadata.
    Late {
        /// Source socket generation.
        generation: u64,
        /// Original caller correlation ID.
        id: RequestId,
        /// Native typed subscription answer or typed provider failure.
        result: Result<Response<Subscription>, Error>,
    },
    /// An API message that this client does not model, or the whole reply to a request. It makes
    /// no claim of continuity.
    ///
    /// A reply that names no pending request arrives here. So can the reply to a pending
    /// request when it ends the generation, for example because the client cannot read its clock
    /// or cannot use a rate limit that the reply states. That request was answered first, on
    /// time or as [`Self::Late`], so do not count such a reply a second time.
    Unknown {
        /// Source socket generation.
        generation: u64,
        /// Exact provider payload, redacted in diagnostics.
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
        /// Source socket generation.
        generation: u64,
        /// Typed cause, never log-only.
        error: Error,
    },
    /// Accepted generation prefix drained before this terminal boundary.
    Retired(u64),
}
/// Accepted stream-control evidence on a Margin socket that exposes no control API.
/// Preserve the complete answer and report a typed failure; retire after the accepted prefix.
#[non_exhaustive]
pub struct UnexpectedControl {
    /// Socket generation that accepted this answer.
    pub generation: u64,
    /// Native control kind retained without reinterpretation.
    pub control: StreamControl,
    /// Original caller stream identities.
    pub streams: Vec<String>,
    /// Venue/control outcome retained even when it failed.
    pub result: Result<Option<Vec<String>>, Error>,
    /// Explicit local boundary failure; this is never a successful Margin operation.
    pub error: Error,
}
impl std::fmt::Debug for UnexpectedControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnexpectedControl")
            .field("generation", &self.generation)
            .field("control", &self.control)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}
/// Stop a socket that answered a control request this product never sends, keeping
/// the whole answer.
pub(super) fn unexpected_control(
    events: &SocketEvents,
    (generation, control, streams): (u64, StreamControl, Vec<String>),
    result: Result<Option<Vec<String>>, Error>,
    reason: &'static str,
) -> UnexpectedControl {
    events.stop();
    UnexpectedControl {
        generation,
        control,
        streams,
        result,
        error: Error::Gap(reason),
    }
}
/// Stop a socket that delivered something its product cannot carry.
pub(super) fn stopped(events: &SocketEvents, error: Error) -> Error {
    events.stop();
    error
}
/// The failure of a JSON socket that delivered a native binary payload.
pub(super) const UNEXPECTED_BINARY: Error =
    Error::Configuration("unexpected native binary socket payload");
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
            Error::Gap("Margin subscription identity required")
        }
        (Ok(_), Some(kind)) => {
            crate::core::decode::malformed(&kind, "subscriptionId", "a nonnegative 64-bit integer")
        }
    }
}
/// Single consumer preserving all accepted Margin user events in source order.
pub struct ApiEvents {
    inner: SocketEvents,
}
impl ApiEvents {
    /// Receive the next event; after shutdown drain the accepted prefix through retirement.
    pub async fn recv(&mut self) -> Option<ApiEvent> {
        Some(match self.inner.recv().await? {
            SocketEvent::ControlLate {
                generation,
                control,
                streams,
                result,
            } => ApiEvent::UnexpectedControl(unexpected_control(
                &self.inner,
                (generation, control, streams),
                result,
                "unexpected Margin API stream control answer",
            )),
            SocketEvent::Established(g) => ApiEvent::Established(g),
            SocketEvent::Retired(g) => ApiEvent::Retired(g),
            SocketEvent::RecordLoss { generation, error } => {
                ApiEvent::RecordLoss { generation, error }
            }
            SocketEvent::Gap { generation, error } => ApiEvent::Gap { generation, error },
            SocketEvent::Late {
                generation,
                id,
                op,
                answer,
            } => {
                if op.name == SUBSCRIBE.name {
                    ApiEvent::Late {
                        generation,
                        id,
                        result: answer.and_then(|(value, meta)| decode_subscription(&value, meta)),
                    }
                } else {
                    self.inner.stop();
                    ApiEvent::Gap {
                        generation,
                        error: Error::Gap("unknown Margin pending operation"),
                    }
                }
            }
            SocketEvent::NativeBinary { generation, .. }
            | SocketEvent::WrongFormat { generation, .. } => ApiEvent::Gap {
                generation,
                error: stopped(&self.inner, UNEXPECTED_BINARY),
            },
            SocketEvent::Data {
                generation,
                mut value,
            } => {
                if value.get("event").is_some() {
                    let subscription_id = value
                        .get("subscriptionId")
                        .and_then(serde_json::Value::as_i64)
                        .filter(|n| *n >= 0);
                    let event = value["event"].take();
                    let decoded = match subscription_id {
                        Some(id) => user_payload(event).map(|payload| (id, payload)),
                        None => Err(unattributed(event)),
                    };
                    match decoded {
                        Ok((subscription_id, payload)) => ApiEvent::UserData {
                            generation,
                            subscription_id,
                            payload,
                        },
                        Err(error) => ApiEvent::RecordLoss { generation, error },
                    }
                } else {
                    ApiEvent::Unknown {
                        generation,
                        payload: value.take().into(),
                    }
                }
            }
        })
    }
}
/// Dedicated cross-margin risk socket. It never claims isolated margin coverage.
pub struct RiskStream {
    socket: Socket,
    events: SocketEvents,
}
impl RiskStream {
    /// Connect a cross-margin risk key without spawning tasks or refreshing it silently.
    /// Caller renews the REST key, drains retirement and joins the driver on shutdown.
    /// A hold on the risk host refuses before dialling; holds of other hosts do not.
    ///
    /// # Errors
    /// Refuses malformed keys or typed connection admission/transport errors.
    pub async fn connect(
        config: WsConfig,
        key: &SensitiveString,
    ) -> Result<(Self, ConnectionDriver), Error> {
        if key.as_str().is_empty() || key.as_str().chars().any(char::is_control) {
            return Err(Error::Validation("Margin risk listen key"));
        }
        let uri = SocketUri::with_key(config.risk, "/ws/", key, "")?;
        let (socket, events, driver) = Socket::connect_with_policy(
            uri,
            None,
            config.clock,
            config.risk_budgets,
            config.timeout,
            SocketPolicy {
                handshake: Cost::default(),
                connection_window: Some(config.budgets),
                ..socket_policy(0)
            },
        )
        .await?;
        Ok((Self { socket, events }, ConnectionDriver { inner: driver }))
    }
    /// Receive every accepted risk event in source order. A malformed known event reports
    /// [`RiskEvent::RecordLoss`] and later events keep arriving.
    pub async fn recv(&mut self) -> Option<RiskEvent> {
        Some(match self.events.recv().await? {
            SocketEvent::ControlLate {
                generation,
                control,
                streams,
                result,
            } => RiskEvent::UnexpectedControl(unexpected_control(
                &self.events,
                (generation, control, streams),
                result,
                "unexpected Margin risk stream control answer",
            )),
            SocketEvent::Established(g) => RiskEvent::Established(g),
            SocketEvent::Retired(g) => RiskEvent::Retired(g),
            SocketEvent::RecordLoss { generation, error } => {
                RiskEvent::RecordLoss { generation, error }
            }
            SocketEvent::Gap { generation, error } => RiskEvent::Gap { generation, error },
            SocketEvent::NativeBinary { generation, .. }
            | SocketEvent::WrongFormat { generation, .. } => RiskEvent::Gap {
                generation,
                error: stopped(&self.events, UNEXPECTED_BINARY),
            },
            SocketEvent::Data {
                generation,
                mut value,
            } => match user_payload(value.take()) {
                Ok(payload) => RiskEvent::Data {
                    generation,
                    payload,
                },
                Err(error) => RiskEvent::RecordLoss { generation, error },
            },
            SocketEvent::Late { generation, .. } => RiskEvent::Gap {
                generation,
                error: stopped(
                    &self.events,
                    Error::Gap("unexpected Margin risk request answer"),
                ),
            },
        })
    }
    /// Request retirement; drain events and join the caller-owned driver.
    ///
    /// # Errors
    /// Returns `Closed` for an already retired stream.
    pub async fn close(&self) -> Result<(), Error> {
        self.socket.close().await
    }
    /// Source generation, unchanged for every accepted event on this socket.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.socket.generation()
    }
    /// Inspect ingress backlog without declaring a continuity gap.
    ///
    /// # Errors
    /// Returns synchronization errors from the metrics owner.
    pub fn queue_stats(&self) -> Result<QueueStats, Error> {
        self.socket.stats()
    }
}
/// Risk-stream source ordering and lifecycle boundaries.
#[derive(Debug)]
#[non_exhaustive]
pub enum RiskEvent {
    /// Unexpected transport control evidence with an explicit typed invariant failure.
    UnexpectedControl(UnexpectedControl),
    /// Risk socket established, without a complete account-state claim.
    Established(u64),
    /// Partial cross-margin risk fact with asset and principal/interest evidence.
    Data {
        /// Source generation.
        generation: u64,
        /// Native Margin risk payload.
        payload: UserPayload,
    },
    /// One complete message could not be decoded; the generation remains open.
    ///
    /// Later data is delivered in source order without consumer acknowledgement.
    RecordLoss {
        /// Source socket generation.
        generation: u64,
        /// Safe typed cause, without raw message contents.
        error: Error,
    },
    /// Terminal transport, session or control failure; retirement follows.
    Gap {
        /// Source generation.
        generation: u64,
        /// Typed cause.
        error: Error,
    },
    /// Terminal boundary after the accepted prefix drains.
    Retired(u64),
}
