// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{
    Budgets, Clock, Cost, Credentials, Error, MalformedField, Operation, Outcome, RateEvidence,
    ReceiptRetry, RequestId, ResponseMeta, Security, StreamControl, TimeUnit, TransportFailure,
    decode::{REPLY, malformed_field},
    rate::RetryScope,
    zeroized::{Zeroized, json_text, zeroized, zeroized_bytes},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use tokio_websockets::Message;

static GENERATION: AtomicU64 = AtomicU64::new(1);
/// Product decoders may retain their native model without a JSON conversion.
pub(crate) enum BinaryPayload {
    Json(Value),
    Native(Box<dyn std::any::Any + Send>),
    /// A reply whose result did not decode, for the reason in `error`. `envelope` is the
    /// reply's JSON without that result.
    Unread {
        envelope: Value,
        error: Error,
    },
}
pub(crate) type BinaryDecoder = fn(&[u8]) -> Result<BinaryPayload, Error>;

/// Observable ingress lag; no capacity-driven dropping or disconnection.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct QueueStats {
    /// Accepted events waiting for consumer acknowledgment.
    pub depth: usize,
    /// Age of the oldest waiting event.
    pub oldest_age: Duration,
    /// Total events accepted in this generation.
    pub accepted: u64,
    /// Total events acknowledged by the consumer.
    pub drained: u64,
}

// Producer owns accepted/back insertion; the sole consumer owns drained/front removal.
// This diagnostic queue is independent of the driver's single-writer lifecycle state.
#[derive(Default)]
struct QueueMetrics {
    arrivals: VecDeque<Instant>,
    accepted: u64,
    drained: u64,
}
impl QueueMetrics {
    fn snapshot(&self) -> QueueStats {
        QueueStats {
            depth: self.arrivals.len(),
            oldest_age: self
                .arrivals
                .front()
                .map_or(Duration::ZERO, Instant::elapsed),
            accepted: self.accepted,
            drained: self.drained,
        }
    }
}

/// One accepted event. A message can name a listen key and may never be read, so each is
/// zeroized unless a consumer takes it out.
pub(crate) enum SocketEvent {
    Established(u64),
    Data {
        generation: u64,
        value: Zeroized<Value>,
    },
    NativeBinary {
        generation: u64,
        payload: Box<dyn std::any::Any + Send>,
    },
    /// A JSON frame on a connection that negotiated SBE, where Binance documents none. It has to
    /// be delivered without being decoded.
    WrongFormat {
        generation: u64,
        value: Zeroized<Value>,
    },
    Late {
        generation: u64,
        id: RequestId,
        // Boxed so this rare-attribution variant does not size every queued
        // event after the operation facts grew to carry pinned rate evidence.
        op: Box<Operation>,
        answer: Answer,
    },
    RecordLoss {
        generation: u64,
        error: Error,
    },
    Gap {
        generation: u64,
        error: Error,
    },
    /// A stream control answer that arrived after its caller stopped waiting.
    ControlLate {
        generation: u64,
        control: StreamControl,
        streams: Vec<String>,
        result: Result<Option<Vec<String>>, Error>,
    },
    Retired(u64),
}

type ControlReply = oneshot::Sender<Result<Option<Vec<String>>, Error>>;

/// One answer's payload, or why there is none.
pub(crate) type Answer = Result<(Zeroized<Value>, ResponseMeta), Error>;

/// One request as the WebSocket API reads it. Its parameters can include a listen token and
/// its API key, so they are written once, into text that is zeroized on drop.
fn call_message(
    id: &RequestId,
    op: &Operation,
    params: &BTreeMap<String, Value>,
) -> Result<Message, Error> {
    #[derive(serde::Serialize)]
    struct Call<'a> {
        id: &'a str,
        method: &'a str,
        params: &'a BTreeMap<String, Value>,
    }
    let text = json_text(&Call {
        id: id.as_str(),
        method: op.path.trim_start_matches('/'),
        params,
    })
    .map_err(|_| Error::Validation("WebSocket encoding"))?;
    Ok(Message::text(zeroized_bytes(text)))
}

enum Command {
    Call {
        op: Box<Operation>,
        params: super::Parameters,
        cost: Box<Cost>,
        id: RequestId,
        deadline: Instant,
        reply: oneshot::Sender<Answer>,
    },
    Control {
        control: StreamControl,
        streams: Vec<String>,
        deadline: Instant,
        reply: ControlReply,
    },
    Close(oneshot::Sender<()>),
}

#[derive(Clone)]
pub(crate) struct Socket {
    tx: mpsc::UnboundedSender<Command>,
    stop: CancellationToken,
    stats: Arc<Mutex<QueueMetrics>>,
    generation: u64,
}

pub(crate) struct SocketEvents {
    // The event consumer also owns connection lifetime when request handles are dropped.
    _commands: mpsc::UnboundedSender<Command>,
    rx: mpsc::UnboundedReceiver<SocketEvent>,
    stats: Arc<Mutex<QueueMetrics>>,
    stop: CancellationToken,
}
impl SocketEvents {
    pub async fn recv(&mut self) -> Option<SocketEvent> {
        let value = self.rx.recv().await;
        // A diagnostic synchronization failure remains visible through queue_stats;
        // it must not replace or discard an accepted venue event.
        if value.is_some()
            && let Ok(mut metrics) = self.stats.lock()
        {
            metrics.arrivals.pop_front();
            metrics.drained = metrics.drained.saturating_add(1);
        }
        value
    }
    pub fn stop(&self) {
        self.stop.cancel();
    }
}

struct Pending {
    admitted_at: u64,
    weight: u64,
    places_orders: bool,
    client_order_ids: BTreeMap<String, String>,
    op: Operation,
    id: RequestId,
    deadline: Instant,
    reply: Option<oneshot::Sender<Answer>>,
}

struct PendingControl {
    control: StreamControl,
    streams: Vec<String>,
    deadline: Instant,
    reply: Option<ControlReply>,
}

fn control_lost(control: StreamControl) -> Error {
    Error::Transport {
        client_order_ids: BTreeMap::new(),
        operation: control.method(),
        outcome: control.lost_outcome(),
        failure: None,
        malformed: None,
        meta: None,
    }
}

/// A frame that has been polled for writing may be visible to the venue even
/// when the send future returns an error or is cancelled.
enum FrameWrite {
    Unsent(Error),
    Attempted(Result<(), Error>),
}

fn refuse_unsent<T>(
    reply: oneshot::Sender<Result<T, Error>>,
    operation: &'static str,
    client_order_ids: BTreeMap<String, String>,
    error: Error,
) -> Result<(), Error> {
    if matches!(error, Error::Closed) {
        let _ = reply.send(Err(Error::NotSent {
            client_order_ids,
            operation,
            reason: "socket generation retired before send",
        }));
        return Err(error);
    }
    let _ = reply.send(Err(error));
    Ok(())
}

/// Which duty charges the connection's sliding incoming-message window.
#[derive(Clone, Copy)]
enum IncomingCharge {
    /// The automatic answer to a venue ping; may claim the reserved last slot.
    Pong,
    /// An outgoing stream control; refused before it can take that slot.
    Control,
}

/// A close handshake would flush an automatically queued pong, so it is forbidden
/// once the venue's incoming-message budget cannot admit that pong.
enum CloseHandshake {
    Allowed,
    IncomingRateExhausted,
}

pub(crate) struct SocketDriver {
    ws: crate::core::socket_handshake::SocketStream,
    commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<SocketEvent>,
    credentials: Option<Credentials>,
    clock: Arc<dyn Clock>,
    budgets: Budgets,
    timeout: Duration,
    stop: CancellationToken,
    stats: Arc<Mutex<QueueMetrics>>,
    generation: u64,
    lifetime: Option<Instant>,
    incoming_limit: usize,
    // Venue-incoming messages (pongs and control messages) sent in the last second.
    incoming: VecDeque<Instant>,
    next_control: u64,
    controls: BTreeMap<u64, PendingControl>,
    time_unit: TimeUnit,
    binary_decoder: Option<BinaryDecoder>,
    require_binary_success: bool,
    pending: BTreeMap<String, Pending>,
    // IDs are evidence until generation retirement, including completed and timed-out calls.
    used_ids: BTreeSet<String>,
}

pub(crate) fn tls_config() -> Result<rustls::ClientConfig, Error> {
    let roots = webpki_roots::TLS_SERVER_ROOTS
        .iter()
        .cloned()
        .collect::<rustls::RootCertStore>();
    Ok(rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| Error::Configuration("TLS versions"))?
    .with_root_certificates(roots)
    .with_no_client_auth())
}

/// Product-sourced connection/control admission, independent of wire models.
pub(crate) struct SocketPolicy {
    pub handshake: Cost,
    /// Venue-incoming message ceiling per sliding second, charged by every pong
    /// and every stream control message. Every call site supplies this from its
    /// route's documented connection duty cycle; no default arm derives it, so an
    /// uncited limit cannot be hidden here. The ceiling's last slot is reserved
    /// for a pong, so a stream control is refused one charge early.
    pub incoming_limit: usize,
    pub time_unit: TimeUnit,
    pub binary_decoder: Option<BinaryDecoder>,
    pub api_key_header: bool,
    /// A maximum generation age only when documented by the product.
    pub max_generation_age: Option<Duration>,
    /// Another owner whose five-minute connection window also counts this attempt.
    /// Only that window is read and charged: the owner's holds never refuse the
    /// attempt, and nothing the venue answers here reaches the owner.
    pub connection_window: Option<Budgets>,
}

impl Socket {
    pub async fn connect_with_policy(
        uri: impl Into<super::SocketUri>,
        credentials: Option<Credentials>,
        clock: Arc<dyn Clock>,
        budgets: Budgets,
        timeout: Duration,
        policy: SocketPolicy,
    ) -> Result<(Self, SocketEvents, SocketDriver), Error> {
        let generation = GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Configuration("socket generation overflow"))?;
        let api_key = if policy.api_key_header {
            let credentials = credentials.as_ref().ok_or(Error::CredentialsRequired)?;
            if !credentials.is_ed25519() {
                return Err(Error::Validation("SBE streams require Ed25519 credentials"));
            }
            Some(credentials.header())
        } else {
            None
        };
        let ws = crate::core::socket_handshake::connect(
            uri.into(),
            api_key,
            Arc::clone(&clock),
            &budgets,
            timeout,
            &policy,
        )
        .await?;
        let (tx, commands) = mpsc::unbounded_channel();
        let (events, rx) = mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        let stats = Arc::new(Mutex::new(QueueMetrics::default()));
        let socket = Self {
            tx: tx.clone(),
            stop: stop.clone(),
            stats: stats.clone(),
            generation,
        };
        let receiver = SocketEvents {
            _commands: tx,
            rx,
            stats: stats.clone(),
            stop: stop.clone(),
        };
        let lifetime = policy
            .max_generation_age
            .map(|age| {
                clock
                    .monotonic_now()
                    .checked_add(age)
                    .ok_or(Error::Configuration("socket lifetime range"))
            })
            .transpose()?;
        let driver = SocketDriver {
            ws,
            commands,
            events,
            credentials,
            clock,
            budgets,
            timeout,
            stop,
            stats,
            generation,
            lifetime,
            incoming_limit: policy.incoming_limit,
            incoming: VecDeque::new(),
            next_control: 1,
            controls: BTreeMap::new(),
            time_unit: policy.time_unit,
            binary_decoder: policy.binary_decoder,
            require_binary_success: policy.binary_decoder.is_some() && !policy.api_key_header,
            pending: BTreeMap::new(),
            used_ids: BTreeSet::new(),
        };
        Ok((socket, receiver, driver))
    }
    pub async fn call(
        &self,
        op: Operation,
        params: super::Parameters,
        cost: Cost,
        id: RequestId,
        deadline: Instant,
    ) -> Answer {
        let client_order_ids = super::request::order_ids(&params);
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Call {
                op: Box::new(op),
                params,
                cost: Box::new(cost),
                id,
                deadline,
                reply,
            })
            .map_err(|_| Error::Transport {
                client_order_ids: client_order_ids.clone(),
                operation: op.name,
                outcome: Outcome::NotSent,
                failure: None,
                malformed: None,
                meta: None,
            })?;
        rx.await.map_err(|_| Error::Transport {
            client_order_ids: client_order_ids.clone(),
            operation: op.name,
            outcome: op.unconfirmed(),
            failure: None,
            malformed: None,
            meta: None,
        })?
    }
    /// Send one stream control message and wait for its correlated answer.
    pub async fn control(
        &self,
        control: StreamControl,
        streams: Vec<String>,
        deadline: Instant,
    ) -> Result<Option<Vec<String>>, Error> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Control {
                control,
                streams,
                deadline,
                reply,
            })
            .map_err(|_| Error::Transport {
                client_order_ids: BTreeMap::new(),
                operation: control.method(),
                outcome: Outcome::NotSent,
                failure: None,
                malformed: None,
                meta: None,
            })?;
        rx.await.map_err(|_| control_lost(control))?
    }
    pub async fn close(&self) -> Result<(), Error> {
        let (tx, rx) = oneshot::channel();
        // Cancellation bypasses unlimited ordinary command backlog.
        self.stop.cancel();
        self.tx
            .send(Command::Close(tx))
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)
    }
    /// Request retirement without waiting; the driver still drains and joins.
    pub fn stop(&self) {
        self.stop.cancel();
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn stats(&self) -> Result<QueueStats, Error> {
        self.stats
            .lock()
            .map(|s| s.snapshot())
            .map_err(|_| Error::Configuration("metrics poisoned"))
    }
}

impl SocketDriver {
    fn binary_response(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let decode = self
            .binary_decoder
            .ok_or(Error::Gap("unexpected binary event on JSON connection"))?;
        match decode(bytes) {
            Ok(BinaryPayload::Json(value)) => self.response(zeroized(value)),
            Ok(BinaryPayload::Unread { envelope, error }) => {
                self.unread_response(&zeroized(envelope), error)
            }
            Ok(BinaryPayload::Native(payload)) => self.emit(SocketEvent::NativeBinary {
                generation: self.generation,
                payload,
            }),
            Err(error @ Error::BinaryDecode { .. }) => self.emit(SocketEvent::RecordLoss {
                generation: self.generation,
                error,
            }),
            Err(error) => Err(error),
        }
    }
    fn emit(&mut self, event: SocketEvent) -> Result<(), Error> {
        let mut metrics = self
            .stats
            .lock()
            .map_err(|_| Error::Configuration("metrics poisoned"))?;
        let accepted = metrics
            .accepted
            .checked_add(1)
            .ok_or(Error::Configuration("metrics overflow"))?;
        self.events.send(event).map_err(|_| Error::Closed)?;
        metrics.arrivals.push_back(Instant::now());
        metrics.accepted = accepted;
        Ok(())
    }
    async fn command(&mut self, command: Command) -> Result<(), Error> {
        match command {
            Command::Close(reply) => {
                let _ = reply.send(());
                Ok(())
            }
            Command::Control {
                control,
                streams,
                deadline,
                reply,
            } => self.send_control(control, streams, deadline, reply).await,
            Command::Call {
                op,
                mut params,
                cost,
                id,
                deadline,
                reply,
            } => {
                if !self.used_ids.insert(id.as_str().to_owned()) {
                    let _ = reply.send(Err(Error::DuplicateRequestId));
                    return Ok(());
                }
                if deadline <= self.clock.monotonic_now() || reply.is_closed() {
                    let _ = reply.send(Err(Error::Expired(op.name)));
                    return Ok(());
                }
                let client_order_ids = super::request::order_ids(&params);
                let prepare = (|| {
                    let now = self.clock.now_millis()?;
                    cost.validate_authority(op.name, now)?;
                    (op.validate_time)(&params, now)?;
                    if op.security != Security::Public {
                        let credentials = self
                            .credentials
                            .as_ref()
                            .ok_or(Error::CredentialsRequired)?;
                        if op.name == "sessionLogon" && !credentials.is_ed25519() {
                            return Err(Error::Validation("session.logon requires Ed25519"));
                        }
                        params.insert("apiKey".into(), credentials.api_key()?.into());
                        if op.security == Security::Signed {
                            params.insert(
                                "timestamp".into(),
                                self.time_unit.timestamp(self.clock.as_ref())?.into(),
                            );
                            let payload = super::request::signing_payload(&params)?;
                            let mut signature = credentials.sign(&payload)?;
                            params
                                .insert("signature".into(), std::mem::take(&mut *signature).into());
                        }
                    }
                    let message = call_message(&id, &op, &params)?;
                    let admitted_at =
                        self.budgets
                            .with_receipt_retry(self.clock.as_ref(), now, |now| {
                                self.budgets.admit(*cost, now).map(|()| now)
                            })?;
                    let authority_time = self.clock.now_millis()?;
                    (op.validate_time)(&params, authority_time)?;
                    cost.validate_authority(op.name, authority_time)?;
                    Ok((message, admitted_at))
                })();
                let (message, admitted_at) = match prepare {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        return Ok(());
                    }
                };
                match self
                    .send_frame(message, op.name, deadline, || reply.is_closed(), false)
                    .await
                {
                    FrameWrite::Unsent(error) => {
                        refuse_unsent(reply, op.name, client_order_ids, error)
                    }
                    FrameWrite::Attempted(outcome) => {
                        self.pending.insert(
                            id.as_str().to_owned(),
                            Pending {
                                admitted_at,
                                weight: cost.ws_weight,
                                places_orders: cost.placements() > 0,
                                client_order_ids,
                                op: *op,
                                id,
                                deadline,
                                reply: Some(reply),
                            },
                        );
                        outcome
                    }
                }
            }
        }
    }
    /// Send once inside the earlier caller and per-write bounds. The driver
    /// does not read responses while this operation owns the socket, so the
    /// caller can add correlation state after it knows whether writing began.
    async fn send_frame(
        &mut self,
        message: Message,
        operation: &'static str,
        deadline: Instant,
        caller_closed: impl Fn() -> bool,
        control: bool,
    ) -> FrameWrite {
        if self.stop.is_cancelled() {
            return FrameWrite::Unsent(Error::Closed);
        }
        let now = self.clock.monotonic_now();
        if deadline <= now || caller_closed() {
            return FrameWrite::Unsent(Error::Expired(operation));
        }
        let Some(attempt_deadline) = now
            .checked_add(self.timeout)
            .map(|limit| limit.min(deadline))
        else {
            return FrameWrite::Unsent(Error::Configuration("socket timeout range"));
        };
        let clock = Arc::clone(&self.clock);
        let stop = self.stop.clone();
        let mut attempted = false;
        let send = async {
            if clock.monotonic_now() >= attempt_deadline || caller_closed() {
                return FrameWrite::Unsent(Error::Expired(operation));
            }
            if stop.is_cancelled() {
                return FrameWrite::Unsent(Error::Closed);
            }
            if control
                && let Err(retry_after) =
                    self.charge_incoming(Instant::now(), IncomingCharge::Control)
            {
                return FrameWrite::Unsent(Error::Admission { retry_after });
            }
            attempted = true;
            FrameWrite::Attempted(
                self.ws
                    .send(message)
                    .await
                    .map_err(|_| Error::Gap("WebSocket send failure")),
            )
        };
        let result = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            value = super::time::timeout_at(clock.as_ref(), attempt_deadline, send) => Some(value),
        };
        match result {
            Some(Ok(write)) => write,
            None if attempted => FrameWrite::Attempted(Err(Error::Closed)),
            None => FrameWrite::Unsent(Error::Closed),
            Some(Err(_)) if attempted => {
                FrameWrite::Attempted(Err(Error::Gap("WebSocket send timeout")))
            }
            Some(Err(_)) => FrameWrite::Unsent(Error::Expired(operation)),
        }
    }

    /// Charge one venue-incoming message to the connection's sliding second, or
    /// return how long until enough charges have left the window. The window's
    /// last slot stays reserved for a pong, so a stream control is refused one
    /// charge early while a pong may still claim that slot.
    fn charge_incoming(&mut self, now: Instant, charge: IncomingCharge) -> Result<(), Duration> {
        let window = Duration::from_secs(1);
        while self
            .incoming
            .front()
            .is_some_and(|sent| now.duration_since(*sent) >= window)
        {
            self.incoming.pop_front();
        }
        let ceiling = match charge {
            IncomingCharge::Pong => self.incoming_limit,
            IncomingCharge::Control => self.incoming_limit.saturating_sub(1),
        };
        // A pong in the reserved slot leaves a control one charge over its ceiling, so the
        // newest charge that has to leave decides, and not the oldest.
        if let Some(excess) = self.incoming.len().checked_sub(ceiling) {
            return Err(self.incoming.get(excess).map_or(window, |sent| {
                window.saturating_sub(now.duration_since(*sent))
            }));
        }
        self.incoming.push_back(now);
        Ok(())
    }
    async fn send_control(
        &mut self,
        control: StreamControl,
        streams: Vec<String>,
        deadline: Instant,
        reply: ControlReply,
    ) -> Result<(), Error> {
        if deadline <= self.clock.monotonic_now() || reply.is_closed() {
            let _ = reply.send(Err(Error::Expired(control.method())));
            return Ok(());
        }
        // Spot accepts a 64-bit signed integer id and the futures venues an
        // unsigned one, so ids stay within both.
        let id = self.next_control;
        let Some(next) = id
            .checked_add(1)
            .filter(|next| i64::try_from(*next).is_ok())
        else {
            let _ = reply.send(Err(Error::NotSent {
                client_order_ids: BTreeMap::new(),
                operation: control.method(),
                reason: "stream control ids exhausted for this generation",
            }));
            return Ok(());
        };
        let body = match control {
            StreamControl::ListSubscriptions | StreamControl::ListSubscription => {
                serde_json::json!({"method": control.method(), "id": id})
            }
            StreamControl::Subscribe | StreamControl::Unsubscribe => {
                serde_json::json!({"method": control.method(), "params": streams, "id": id})
            }
        }
        .to_string();
        match self
            .send_frame(
                Message::text(body),
                control.method(),
                deadline,
                || reply.is_closed(),
                true,
            )
            .await
        {
            FrameWrite::Unsent(error) => {
                refuse_unsent(reply, control.method(), BTreeMap::new(), error)
            }
            FrameWrite::Attempted(outcome) => {
                self.next_control = next;
                self.controls.insert(
                    id,
                    PendingControl {
                        control,
                        streams,
                        deadline,
                        reply: Some(reply),
                    },
                );
                outcome
            }
        }
    }
    /// Deliver one correlated control answer, or surface it as a late answer.
    fn settle_control(&mut self, id: u64, value: &Value) -> Result<(), Error> {
        let Some(mut pending) = self.controls.remove(&id) else {
            return Ok(());
        };
        let (result, malformed) = match pending.control.answer(value) {
            Some(result) => (result, false),
            None => (Err(control_lost(pending.control)), true),
        };
        let unanswered = match pending.reply.take() {
            Some(reply) => reply.send(result).err(),
            None => Some(result),
        };
        if let Some(result) = unanswered {
            self.emit(SocketEvent::ControlLate {
                generation: self.generation,
                control: pending.control,
                streams: pending.streams,
                result,
            })?;
        }
        if malformed {
            return Err(Error::Gap("malformed stream control answer"));
        }
        Ok(())
    }
    fn expire(&mut self) {
        let now = self.clock.monotonic_now();
        for p in self.controls.values_mut() {
            if p.deadline <= now
                && let Some(reply) = p.reply.take()
            {
                let _ = reply.send(Err(control_lost(p.control)));
            }
        }
        for p in self.pending.values_mut() {
            if p.deadline <= now
                && let Some(reply) = p.reply.take()
            {
                let _ = reply.send(Err(Error::Transport {
                    client_order_ids: p.client_order_ids.clone(),
                    operation: p.op.name,
                    outcome: p.op.unconfirmed(),
                    failure: None,
                    malformed: None,
                    meta: None,
                }));
            }
        }
    }
    fn response(&mut self, mut value: Zeroized<Value>) -> Result<(), Error> {
        if revokes_session(&value) {
            return Err(Error::Gap(REVOKED));
        }
        if let Some(id) = value.get("id").and_then(Value::as_u64)
            && self.controls.contains_key(&id)
        {
            return self.settle_control(id, &value);
        }
        if let Some(id) = value.get("id").and_then(Value::as_str)
            && let Some(p) = self.pending.remove(id)
        {
            // A correlated answer is accepted ingress. If its evidence cannot be
            // classified, the venue's frame is still delivered in source order before
            // the failure propagates, so no answer and no correlation id is lost.
            if let Err(error) = self.settle(p, &mut value) {
                self.emit(SocketEvent::Data {
                    generation: self.generation,
                    value,
                })?;
                return Err(error);
            }
            return Ok(());
        }
        let held = self.hold_for_unmatched(&value);
        self.emit(SocketEvent::Data {
            generation: self.generation,
            value,
        })?;
        held
    }
    /// Settle the request of a reply whose result did not decode. Its envelope is the
    /// venue's answer, so the socket stays usable. The reply is a lost record when it names
    /// no pending request, which includes one whose own ID did not decode, and when it also
    /// ends the generation.
    fn unread_response(&mut self, envelope: &Zeroized<Value>, error: Error) -> Result<(), Error> {
        let pending = envelope
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| self.pending.remove(id));
        let settled = match pending {
            Some(pending) => {
                let malformed = match &error {
                    Error::BinaryDecode {
                        malformed: Some(malformed),
                        ..
                    } => (**malformed).clone(),
                    _ => malformed_field(REPLY, "a complete message"),
                };
                match self.settle_unread(pending, envelope, malformed) {
                    Ok(()) => return Ok(()),
                    // The reply is accepted ingress, and its loss precedes the failure.
                    failed => failed,
                }
            }
            None if revokes_session(envelope) => Err(Error::Gap(REVOKED)),
            None => self.hold_for_unmatched(envelope),
        };
        self.emit(SocketEvent::RecordLoss {
            generation: self.generation,
            error,
        })?;
        settled
    }
    fn retry_format(&self) -> RetryFormat {
        RetryFormat {
            unit: self.time_unit,
            null_is_absent: self.binary_decoder.is_some(),
        }
    }
    /// A rate refusal or an IP ban holds the pool even when its reply names no request.
    fn hold_for_unmatched(&self, value: &Value) -> Result<(), Error> {
        let Some(status @ (418 | 429)) = reply_status(value) else {
            return Ok(());
        };
        let Ok(now) = self.clock.now_millis() else {
            return self.hold_without_receipt_time(Some(status), value, 0, RetryScope::Address);
        };
        let rates = ws_rates(value, Some(now), self.retry_format());
        self.budgets.observe_ban(status, &rates)?;
        self.budgets.observe(&rates, now, true)
    }
    /// Hold the pool on a reply that arrived while the clock could not be read.
    fn hold_without_receipt_time(
        &self,
        status: Option<u16>,
        value: &Value,
        admitted_at: u64,
        scope: RetryScope,
    ) -> Result<(), Error> {
        let format = self.retry_format();
        let deadline = ws_retry_deadline(value, format).map(|deadline| {
            deadline.map(|deadline| match format.unit {
                TimeUnit::Milliseconds => deadline,
                TimeUnit::Microseconds => deadline.div_ceil(1000),
            })
        });
        let retry = match deadline {
            Ok(Some(deadline)) if deadline > admitted_at => ReceiptRetry::DeadlineMillis(deadline),
            Ok(None) => ReceiptRetry::Absent,
            Ok(Some(_)) | Err(()) => ReceiptRetry::Unusable,
        };
        self.budgets
            .hold_after_receipt_failure(status, retry, scope)
            .map(drop)
            .map_err(|_| Error::Gap("clock unavailable after response"))
    }
    /// Hand an answer to its caller, or surface it as a late answer.
    fn deliver(&mut self, mut p: Pending, answer: Answer) -> Result<(), Error> {
        let unanswered = match p.reply.take() {
            Some(reply) => reply.send(answer).err(),
            None => Some(answer),
        };
        match unanswered {
            Some(answer) => self.emit(SocketEvent::Late {
                generation: self.generation,
                id: p.id,
                op: Box::new(p.op),
                answer,
            }),
            None => Ok(()),
        }
    }
    /// Apply a correlated reply's rate evidence, and retain it with the reply's status.
    /// A cooldown therefore holds before the caller or any other sender can act.
    ///
    /// The evidence is the caller's even when it could not all be applied. The error says why
    /// not, and must be surfaced after the venue's answer is delivered.
    fn receive(
        &self,
        p: &Pending,
        status: u16,
        value: &Value,
        read: bool,
    ) -> (ResponseMeta, Result<(), Error>) {
        let now = self.clock.now_millis().ok();
        let mut rates = ws_rates(value, now, self.retry_format());
        let adopted = self.adopt_limits(p, status, value, read, &mut rates);
        let scope = match value.get("error") {
            Some(error) if read => RetryScope::of_error(p.places_orders, status, error),
            _ => RetryScope::Address,
        };
        // Without a receipt time the counts belong to no known window, so the pool is held and
        // the request keeps its charge.
        let applied = match now {
            Some(now) => self
                .budgets
                .observe_ban(status, &rates)
                .and_then(|()| {
                    self.budgets
                        .observe_scoped(&rates, now, true, scope)
                        .map(drop)
                })
                .and_then(|()| self.refund_success(p, status, value, read)),
            None => self
                .hold_without_receipt_time(Some(status), value, p.admitted_at, scope)
                .and(Err(Error::Gap("clock unavailable after response"))),
        };
        let meta = ResponseMeta {
            time_unit: self.time_unit,
            client_order_ids: p.client_order_ids.clone(),
            status,
            operation: p.op.name,
            rates,
        };
        (meta, applied.and(adopted))
    }
    /// Give back what a successful operation does not cost. The count that the reply states is
    /// the lower bound, so it has to be applied first.
    fn refund_success(
        &self,
        p: &Pending,
        status: u16,
        value: &Value,
        read: bool,
    ) -> Result<(), Error> {
        let succeeded = value
            .get("result")
            .or_else(|| value.get("error"))
            .filter(|payload| {
                read && (200..300).contains(&status)
                    && payload
                        .get("code")
                        .and_then(Value::as_i64)
                        .is_none_or(|code| code >= 0)
            });
        match (p.op.success_weight, succeeded) {
            (Some(success_weight), Some(result)) => {
                let excess = p.weight.saturating_sub(success_weight(p.weight, result));
                self.budgets.refund_weight(excess, p.admitted_at, true)
            }
            _ => Ok(()),
        }
    }
    /// Adopt the limits that a reply states, and add an account query's counts to `rates`.
    /// An invalid statement is refused whole, and the counts of its envelope stay.
    fn adopt_limits(
        &self,
        p: &Pending,
        status: u16,
        value: &Value,
        read: bool,
        rates: &mut RateEvidence,
    ) -> Result<(), Error> {
        let query = if read
            && p.op.path == "/account.rateLimits.orders"
            && (200..300).contains(&status)
            && value
                .get("result")
                .or_else(|| value.get("error"))
                .and_then(|result| result.get("code"))
                .and_then(Value::as_i64)
                .is_none_or(|code| code >= 0)
        {
            value
                .get("result")
                .map(Some)
                .ok_or(Error::Gap("account order limits result missing"))
        } else {
            Ok(None)
        };
        let mut query_rates = RateEvidence::default();
        let adopted = query.and_then(|query| {
            query
                .map_or(Ok(()), |query| order_query_rates(query, &mut query_rates))
                .and_then(|()| {
                    self.budgets
                        .adopt_response_limits(value.get("rateLimits"), query, true)
                })
        });
        if adopted.is_err() {
            // Retain count evidence and the received answer, but adopt no limit.
            rates.stated_weight_per_minute = None;
            rates.stated_limits_unusable = true;
        } else {
            for (name, count) in query_rates.counters {
                let current = rates.counters.entry(name).or_default();
                *current = (*current).max(count);
            }
        }
        adopted
    }
    /// Answer with the envelope's evidence when the result did not decode. What the result
    /// said is unknown, a refusal included, so no status makes a mutation's outcome known.
    fn settle_unread(
        &mut self,
        p: Pending,
        envelope: &Value,
        malformed: MalformedField,
    ) -> Result<(), Error> {
        let Some(status) = reply_status(envelope) else {
            return self.settle_without_status(p, envelope);
        };
        let (meta, applied) = self.receive(&p, status, envelope, false);
        let failure = TransportFailure::BinaryDecodeFailed;
        let error = unreadable(&p, failure, malformed, Some(meta));
        self.deliver(p, Err(error))?;
        applied
    }
    /// Apply the counts and retry timing of a correlated reply that states no usable status.
    fn receive_without_status(&self, p: &Pending, value: &Value) -> Result<(), Error> {
        match self.clock.now_millis() {
            Ok(now) => {
                let rates = ws_rates(value, Some(now), self.retry_format());
                self.budgets
                    .hold_unknown_ban(None, &rates)
                    .and_then(|_| self.budgets.observe(&rates, now, true))
            }
            Err(_) => {
                self.hold_without_receipt_time(None, value, p.admitted_at, RetryScope::Address)
            }
        }
    }
    /// Answer one correlated reply that states no usable status. Its counts and retry timing
    /// still apply; no status is invented to report them under.
    fn settle_without_status(&mut self, p: Pending, value: &Value) -> Result<(), Error> {
        let applied = self.receive_without_status(&p, value);
        let malformed = malformed_field("status", "an HTTP status code");
        let failure = TransportFailure::ResponseDecodeFailed;
        let error = unreadable(&p, failure, malformed, None);
        self.deliver(p, Err(error))?;
        applied.and(Err(Error::Gap("WebSocket response status")))
    }
    /// Receive a JSON frame that does not refuse a request on a connection that negotiated SBE.
    /// Neither a result nor an account event is read from it, because Binance says that every
    /// reply on such a connection is in SBE, and documents nothing about one that is not:
    /// <https://developers.binance.com/en/docs/products/spot/faqs/sbe_faq>.
    ///
    /// If the frame answers a request, its caller learns that the venue answered, with the status
    /// and the rates of the reply. The whole frame follows undecoded before the generation retires.
    fn json_fallback(&mut self, value: Zeroized<Value>) -> Result<(), Error> {
        let pending = value
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| self.pending.remove(id));
        if let Some(p) = pending {
            // The mismatch is the reported cause, and it retires the generation anyway. Evidence
            // that could not be applied has held the pool, or found it poisoned.
            let meta = if let Some(status) = reply_status(&value) {
                Some(self.receive(&p, status, &value, false).0)
            } else {
                let _ = self.receive_without_status(&p, &value);
                None
            };
            let error = Error::Transport {
                client_order_ids: p.client_order_ids.clone(),
                operation: p.op.name,
                outcome: p.op.unconfirmed(),
                failure: Some(TransportFailure::UnexpectedContentType),
                malformed: None,
                meta: meta.map(Box::new),
            };
            self.deliver(p, Err(error))?;
        }
        self.emit(SocketEvent::WrongFormat {
            generation: self.generation,
            value,
        })?;
        Err(Error::Gap("SBE API successful JSON fallback"))
    }
    /// Hand one correlated answer to its caller, or surface it as a late answer.
    ///
    /// The answer is what the venue said. It is delivered whole, an order's acceptance
    /// included, even when its rate evidence could not be applied.
    fn settle(&mut self, p: Pending, value: &mut Value) -> Result<(), Error> {
        let Some(status) = reply_status(value) else {
            return self.settle_without_status(p, value);
        };
        let (meta, applied) = self.receive(&p, status, value, true);
        let payload_key = if value.get("result").is_some() {
            "result"
        } else {
            "error"
        };
        let Some(payload) = value.get_mut(payload_key) else {
            // Missing payload is a correlated failure with received evidence.
            // The original frame is retained by the caller before retirement.
            let malformed = malformed_field(REPLY, "a result or an error");
            let failure = TransportFailure::ResponseDecodeFailed;
            let error = unreadable(&p, failure, malformed, Some(meta));
            self.deliver(p, Err(error))?;
            return applied.and(Err(Error::Gap("WebSocket response payload")));
        };
        // Rate evidence that could not be applied has two accepted destinations: the
        // correlated answer and the full original frame before the gap. Only that path
        // copies the payload; ordinary answers move it out of the consumed frame.
        let payload = zeroized(if applied.is_err() {
            payload.clone()
        } else {
            payload.take()
        });
        self.deliver(p, Ok((payload, meta)))?;
        // The lifecycle reports the failure and retires; no acknowledgment is lost.
        applied
    }
    async fn flush_pong(&mut self) -> Result<(), Error> {
        let deadline = self
            .clock
            .monotonic_now()
            .checked_add(self.timeout)
            .ok_or(Error::Configuration("socket timeout range"))?;
        super::time::timeout_at(self.clock.as_ref(), deadline, self.ws.flush())
            .await
            .map_err(|_| Error::Gap("pong timeout"))?
            .map_err(|_| Error::Gap("pong failure"))
    }

    /// Run on the caller's runtime. This future owns the socket and every lifecycle write;
    /// it spawns no tasks. The caller joins the task if it chooses to spawn this future.
    pub async fn run(mut self) -> Result<(), Error> {
        self.emit(SocketEvent::Established(self.generation))?;
        let lifetime = self.lifetime;
        let mut failure = None;
        let mut refusal = None;
        let mut close = CloseHandshake::Allowed;
        loop {
            if self.stop.is_cancelled() {
                break;
            }
            self.expire();
            let wake = self
                .pending
                .values()
                .filter(|p| p.reply.is_some())
                .map(|p| p.deadline)
                .chain(
                    self.controls
                        .values()
                        .filter(|p| p.reply.is_some())
                        .map(|p| p.deadline),
                )
                .chain(lifetime)
                .min();
            let step = tokio::select! {
                ()=self.stop.cancelled()=>break,
                ()=async {match wake {Some(deadline)=>self.clock.wait_until(deadline).await,None=>std::future::pending::<()>().await}}=>{
                    if lifetime.is_some_and(|deadline|self.clock.monotonic_now()>=deadline) {failure=Some(Error::Gap("documented 24-hour generation lifetime"));break;}
                    continue;
                }
                command=self.commands.recv()=>match command {
                    Some(command)=>self.command(command).await,
                    None=>break,
                },
                frame=self.ws.next()=>match frame {
                    Some(Ok(message)) if message.is_text()=>{
                        match serde_json::from_slice(message.as_payload()).map(zeroized::<Value>) {
                            Ok(value) if self.require_binary_success && value.get("status").and_then(Value::as_u64).is_none_or(|status|status<400)=>self.json_fallback(value),
                            Ok(value)=>self.response(value),
                            Err(_)=>self.emit(SocketEvent::RecordLoss { generation:self.generation, error:Error::Gap("malformed JSON event") }),
                        }
                    }
                    // The codec automatically sends the exact ping payload as a pong.
                    // Pongs share the venue's incoming-message ceiling with control
                    // messages, which are admitted one slot short of it so this
                    // reserved slot is free for the pong a ping demands.
                    Some(Ok(message)) if message.is_ping()=>{
                        if self.charge_incoming(Instant::now(), IncomingCharge::Pong).is_err() {
                            close = CloseHandshake::IncomingRateExhausted;
                            Err(Error::Gap("documented ping/pong rate exceeded"))
                        } else {
                            self.flush_pong().await
                        }
                    },
                    Some(Ok(message)) if message.is_close()=>{failure=Some(Error::Gap("venue closed socket"));break;},
                    Some(Ok(message)) if message.is_binary()=>self.binary_response(message.as_payload()),
                    Some(Ok(_))=>Ok(()),
                    Some(Err(_))=>Err(Error::Gap("WebSocket transport loss")),
                    None=>{failure=Some(Error::Gap("WebSocket EOF"));break;},
                },
            };
            if let Err(error) = step {
                // Complete malformed messages are reported at their source boundary.
                // Session and transport failures retire; owner stops do not claim loss.
                match error {
                    Error::Gap(_) | Error::BinaryDecode { .. } | Error::FixDecode { .. } => {
                        failure = Some(error);
                    }
                    Error::Closed => {}
                    other => refusal = Some(other),
                }
                break;
            }
        }
        self.retire(failure, refusal, close).await
    }
    /// Retire one generation after its accepted prefix drained: settle every sent
    /// request, refuse every unsent one, then expose the boundary exactly once.
    async fn retire(
        &mut self,
        failure: Option<Error>,
        refusal: Option<Error>,
        close: CloseHandshake,
    ) -> Result<(), Error> {
        // Prefix was emitted in source order. Every sent pending request is now uncertain.
        for (_, mut p) in std::mem::take(&mut self.pending) {
            if let Some(reply) = p.reply.take() {
                let _ = reply.send(Err(Error::Transport {
                    client_order_ids: p.client_order_ids.clone(),
                    operation: p.op.name,
                    outcome: p.op.unconfirmed(),
                    failure: None,
                    malformed: None,
                    meta: None,
                }));
            }
        }
        for (_, mut p) in std::mem::take(&mut self.controls) {
            if let Some(reply) = p.reply.take() {
                let _ = reply.send(Err(control_lost(p.control)));
            }
        }
        let close_refusal = if matches!(close, CloseHandshake::Allowed) {
            match self.clock.monotonic_now().checked_add(self.timeout) {
                Some(deadline) => {
                    let _ = super::time::timeout_at(self.clock.as_ref(), deadline, self.ws.close())
                        .await;
                    None
                }
                None => Some(Error::Configuration("socket timeout range")),
            }
        } else {
            None
        };
        // Commands admitted to the inbox but never sent get explicit unsent outcomes.
        self.commands.close();
        let mut close_replies = Vec::new();
        while let Some(command) = self.commands.recv().await {
            match command {
                Command::Call {
                    op, params, reply, ..
                } => {
                    // The command never reached the socket, so the caller's own
                    // deadline did not expire. The reason is this retirement.
                    let _ = reply.send(Err(Error::NotSent {
                        client_order_ids: super::request::order_ids(&params),
                        operation: op.name,
                        reason: "socket generation retired before send",
                    }));
                }
                Command::Control { control, reply, .. } => {
                    let _ = reply.send(Err(Error::NotSent {
                        client_order_ids: BTreeMap::new(),
                        operation: control.method(),
                        reason: "socket generation retired before send",
                    }));
                }
                Command::Close(reply) => close_replies.push(reply),
            }
        }
        if let Some(error) = failure {
            self.emit(SocketEvent::Gap {
                generation: self.generation,
                error,
            })?;
        }
        self.emit(SocketEvent::Retired(self.generation))?;
        for reply in close_replies {
            let _ = reply.send(());
        }
        // A local failure is the caller's answer; only continuity failures are gaps.
        if let Some(error) = refusal.or(close_refusal) {
            return Err(error);
        }
        Ok(())
    }
}

const REVOKED: &str = "WebSocket authentication revoked";

/// Whether a reply ends the session's authentication. Binance sends it without a request ID
/// once the API key is no longer valid:
/// <https://developers.binance.com/en/docs/products/spot/web-socket-api>
fn revokes_session(value: &Value) -> bool {
    let code = value.get("error").and_then(|error| error.get("code"));
    reply_status(value) == Some(401)
        && code.and_then(Value::as_i64) == Some(-2015)
        && value.get("id").is_none_or(Value::is_null)
}

/// The HTTP-equivalent status a reply states.
fn reply_status(value: &Value) -> Option<u16> {
    value
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok())
}

/// The failure of a correlated reply that could not be read, with what it did state.
fn unreadable(
    p: &Pending,
    failure: TransportFailure,
    malformed: MalformedField,
    meta: Option<ResponseMeta>,
) -> Error {
    Error::Transport {
        client_order_ids: p.client_order_ids.clone(),
        operation: p.op.name,
        outcome: p.op.unconfirmed(),
        failure: Some(failure),
        malformed: Some(Box::new(malformed)),
        meta: meta.map(Box::new),
    }
}

/// Account query count evidence has the same aligned intervals as API envelopes.
pub(crate) fn order_query_rates(value: &Value, evidence: &mut RateEvidence) -> Result<(), Error> {
    let entries = value
        .as_array()
        .ok_or(Error::Gap("account order limits array required"))?;
    for entry in entries {
        let key = match (
            entry.get("rateLimitType").and_then(Value::as_str),
            entry.get("interval").and_then(Value::as_str),
            entry.get("intervalNum").and_then(Value::as_u64),
        ) {
            (Some("ORDERS"), Some("SECOND"), Some(10)) => "x-mbx-order-count-10s",
            (Some("ORDERS"), Some("MINUTE"), Some(1)) => "x-mbx-order-count-1m",
            (Some("ORDERS"), Some("DAY"), Some(1)) => "x-mbx-order-count-1d",
            _ => continue,
        };
        let count = entry
            .get("count")
            .and_then(Value::as_u64)
            .ok_or(Error::Gap("account order count required"))?;
        let current = evidence.counters.entry(key.to_owned()).or_default();
        *current = (*current).max(count);
    }
    Ok(())
}

/// How the replies of one connection state when a refused request can be sent again.
///
/// JSON states times in the unit that the connection asked for with
/// [`timeUnit`](https://developers.binance.com/en/docs/products/spot/web-socket-api#general-api-information).
/// SBE states them in microseconds
/// [whatever that unit is](https://github.com/binance/binance-spot-api-docs/blob/master/CHANGELOG.md#2024-12-17),
/// and the WebSocket API connection for SBE asks for microseconds too, so one unit covers both.
#[derive(Clone, Copy)]
struct RetryFormat {
    unit: TimeUnit,
    /// The null sentinel of the SBE `ErrorResponse` schema means that no time was stated.
    null_is_absent: bool,
}

/// The rate evidence of a reply received at `now`, or at a time that could not be read.
fn ws_rates(v: &Value, now: Option<u64>, format: RetryFormat) -> RateEvidence {
    let mut e = RateEvidence::default();
    if let Some(limits) = v.get("rateLimits").and_then(Value::as_array) {
        for limit in limits {
            let Some(count) = limit.get("count").and_then(Value::as_u64) else {
                continue;
            };
            let prefix = match limit.get("rateLimitType").and_then(Value::as_str) {
                Some("REQUEST_WEIGHT") => "x-mbx-used-weight",
                Some("ORDERS") => "x-mbx-order-count",
                _ => continue,
            };
            let letter = match limit.get("interval").and_then(Value::as_str) {
                Some("SECOND") => "s",
                Some("MINUTE") => "m",
                Some("HOUR") => "h",
                Some("DAY") => "d",
                _ => continue,
            };
            if let Some(number) = limit.get("intervalNum").and_then(Value::as_u64) {
                let current = e
                    .counters
                    .entry(format!("{prefix}-{number}{letter}"))
                    .or_default();
                *current = (*current).max(count);
                // The minute weight entry states its window's limit next to the
                // count; only a positive one is evidence, and anything else
                // leaves the documented figure standing.
                if prefix == "x-mbx-used-weight"
                    && letter == "m"
                    && number == 1
                    && let Some(stated) = limit
                        .get("limit")
                        .and_then(Value::as_u64)
                        .filter(|stated| *stated > 0)
                {
                    e.stated_weight_per_minute = Some(
                        e.stated_weight_per_minute
                            .map_or(stated, |previous| previous.min(stated)),
                    );
                }
            }
        }
    }
    let Ok(deadline) = ws_retry_deadline(v, format) else {
        e.retry_after_unusable = true;
        return e;
    };
    if let Some(deadline) = deadline {
        // A venue deadline at or before the local clock proves nothing about how long
        // to wait. Zero would silently read as "no cooldown", so the timing is reported
        // unusable instead: the refusal stands and no expiry is invented.
        let remaining = now
            .and_then(|now| match format.unit {
                TimeUnit::Milliseconds => deadline.checked_sub(now).map(Duration::from_millis),
                TimeUnit::Microseconds => deadline
                    .checked_sub(now.checked_mul(1000)?)
                    .map(Duration::from_micros),
            })
            .filter(|remaining| !remaining.is_zero());
        e.retry_after = remaining;
        e.retry_after_unusable = remaining.is_none();
    }
    e
}

/// The stated deadline, in the unit of the connection.
fn ws_retry_deadline(v: &Value, format: RetryFormat) -> Result<Option<u64>, ()> {
    let deadline = v.get("error").and_then(|e| {
        e.get("retryAfter")
            .or_else(|| e.get("data").and_then(|d| d.get("retryAfter")))
    });
    deadline
        .filter(|deadline| !(format.null_is_absent && deadline.is_null()))
        .map(|deadline| deadline.as_u64().filter(|deadline| *deadline > 0).ok_or(()))
        .transpose()
}

impl Drop for SocketEvents {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod settlement_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_sbe_retry_timing_is_absent_while_malformed_json_is_unusable() {
        let error = serde_json::json!({"error":{"code":-1100,"retryAfter":null}});
        let rates = |unit, null_is_absent| {
            let format = RetryFormat {
                unit,
                null_is_absent,
            };
            ws_rates(&error, Some(1_700_000_000_000), format)
        };
        let binary = rates(TimeUnit::Microseconds, true);
        assert_eq!(binary.retry_after, None);
        assert!(!binary.retry_after_unusable);
        for unit in [TimeUnit::Milliseconds, TimeUnit::Microseconds] {
            assert!(rates(unit, false).retry_after_unusable);
        }
    }
}
