// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::super::Request;
use super::*;
use crate::core::zeroized::{assert_zeroized_bytes, assert_zeroized_on_drop};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio_websockets::{ServerBuilder, WebSocketStream};
use zeroize::Zeroize as _;

type ResponseReceiver = oneshot::Receiver<Answer>;

async fn fixture()
-> Result<(SocketDriver, SocketEvents, WebSocketStream<TcpStream>), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = url::Url::parse(&format!("ws://{}", listener.local_addr()?))?;
    let connect = Socket::connect_with_policy(
        url,
        None,
        Arc::new(super::super::SystemClock),
        Budgets::new(super::super::BudgetLimits::usdm())?,
        Duration::from_secs(1),
        SocketPolicy {
            handshake: Cost::default(),
            incoming_limit: 5,
            time_unit: super::super::TimeUnit::Milliseconds,
            binary_decoder: None,
            api_key_header: false,
            max_generation_age: None,
            connection_window: None,
        },
    );
    let accept = async {
        let (stream, _) = listener.accept().await?;
        let (_, peer) = ServerBuilder::new().accept(stream).await?;
        Ok::<_, Box<dyn std::error::Error>>(peer)
    };
    let (connected, peer) = tokio::join!(connect, accept);
    let (_, events, driver) = connected?;
    Ok((driver, events, peer?))
}

fn pending() -> Result<(Pending, ResponseReceiver), Error> {
    let (reply, rx) = oneshot::channel();
    Ok((
        Pending {
            admitted_at: 0,
            weight: 0,
            places_orders: false,
            client_order_ids: BTreeMap::from([("newClientOrderId".into(), "retained:1".into())]),
            op: <crate::usdm::ws_requests::NewOrder as Request>::OP,
            id: RequestId::new("correlated")?,
            deadline: Instant::now() + Duration::from_secs(1),
            reply: Some(reply),
        },
        rx,
    ))
}

#[tokio::test]
async fn cancelled_waiter_gets_one_late_answer_with_original_attribution()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    let (pending, rx) = pending()?;
    drop(rx);
    driver.pending.insert("correlated".into(), pending);
    let payload = json!({"orderId":7,"clientOrderId":"retained:1","future":{"nested":[1,2,3]}});
    driver.response(zeroized(
        json!({"id":"correlated","status":200,"result":payload}),
    ))?;
    let event = events.recv().await;
    assert!(
        matches!(event, Some(SocketEvent::Late { id, answer: Ok((value, meta)), .. })
        if id.as_str() == "correlated" && **value == payload && meta.status == 200
        && meta.client_order_ids["newClientOrderId"] == "retained:1")
    );
    assert!(driver.pending.is_empty());
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

/// This crate owns an answer or event until a caller takes it, which may be never.
#[tokio::test]
async fn answers_and_events_nobody_takes_are_zeroized() -> Result<(), Box<dyn std::error::Error>> {
    fn check(mut value: Zeroized<Value>) {
        assert_eq!(value["listenKey"], "synthetic-listen-key");
        assert_zeroized_on_drop(&value);
        value.zeroize();
        assert_eq!(value["listenKey"], "");
    }
    let (mut driver, mut events, _peer) = fixture().await?;
    let key = json!({"listenKey": "synthetic-listen-key"});
    let answer = json!({"id": "correlated", "status": 200, "result": key});
    // Malformed limits keep a copy of the payload for the caller beside the whole answer.
    let mut malformed = answer.clone();
    malformed["rateLimits"] = json!([{"rateLimitType": "REQUEST_WEIGHT", "interval": "MINUTE",
        "intervalNum": 1, "limit": 0, "count": 3}]);
    for frame in [&answer, &malformed] {
        for read in [true, false] {
            let (pending, rx) = pending()?;
            let rx = read.then_some(rx);
            driver.pending.insert("correlated".into(), pending);
            let settled = driver.response(zeroized(frame.clone()));
            assert_eq!(settled.is_ok(), *frame == answer);
            match rx {
                Some(rx) => check(rx.await??.0),
                None => match events.recv().await {
                    Some(SocketEvent::Late { answer, .. }) => check(answer?.0),
                    _ => return Err("a late answer is delivered".into()),
                },
            }
            if settled.is_err() {
                match events.recv().await {
                    Some(SocketEvent::Data { mut value, .. }) => {
                        check(zeroized(value["result"].take()));
                    }
                    _ => return Err("the whole answer is delivered".into()),
                }
            }
        }
    }
    driver.response(zeroized(key))?;
    match events.recv().await {
        Some(SocketEvent::Data { value, .. }) => check(value),
        _ => return Err("an event is delivered".into()),
    }
    Ok(())
}

#[test]
fn a_call_message_is_the_documented_json_in_a_zeroizing_buffer() -> Result<(), Error> {
    let op = Operation {
        path: "/userDataStream.subscribe.listenToken",
        ..<crate::usdm::ws_requests::NewOrder as Request>::OP
    };
    let params = BTreeMap::from([("listenToken".to_owned(), json!("synthetic\"token"))]);
    let message = call_message(&RequestId::new("one")?, &op, &params)?;
    assert!(message.is_text());
    let text = hyper::body::Bytes::from(message.into_payload());
    assert_eq!(
        text,
        r#"{"id":"one","method":"userDataStream.subscribe.listenToken","params":{"listenToken":"synthetic\"token"}}"#
    );
    assert_zeroized_bytes(&text);
    Ok(())
}

#[tokio::test]
async fn uncounted_rate_limit_sentinel_keeps_the_answer_without_a_gap()
-> Result<(), Box<dyn std::error::Error>> {
    // The venue's `limit: -1, count: -1` statement (recorded on COIN-M
    // WebSocket API order replies, 2026-12-12) says the window does not count
    // this request: the answer stands, no limit is adopted from it, and the
    // counted ORDERS statement beside it still applies.
    let (mut driver, mut events, _peer) = fixture().await?;
    let (pending, rx) = pending()?;
    driver.pending.insert("correlated".into(), pending);
    let payload = json!({"orderId":7,"clientOrderId":"retained:1"});
    let frame = json!({"id":"correlated","status":200,"result":payload,
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":-1,"count":-1},
                      {"rateLimitType":"ORDERS","interval":"SECOND","intervalNum":10,"limit":300,"count":1}],
        "futureEnvelope":{"retained":true}});
    driver.response(zeroized(frame.clone()))?;
    let (received, meta) = rx.await??;
    assert_eq!(**received, payload);
    assert!(!meta.rates.stated_limits_unusable);
    assert_eq!(meta.rates.counters["x-mbx-order-count-10s"], 1);
    assert!(driver.pending.is_empty());
    // A successful correlated answer goes to its waiter only: no gap, late
    // answer, or duplicate frame is emitted on the event stream.
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn malformed_limits_deliver_correlated_answer_and_full_frame_before_gap()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    let (pending, rx) = pending()?;
    driver.pending.insert("correlated".into(), pending);
    let payload = json!({"orderId":7,"clientOrderId":"retained:1"});
    let frame = json!({"id":"correlated","status":200,"result":payload,
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":0,"count":3}],
        "futureEnvelope":{"retained":true}});
    let result = driver.response(zeroized(frame.clone()));
    assert!(matches!(
        result,
        Err(Error::Gap("stated rate limit without a positive limit"))
    ));
    let (received, meta) = rx.await??;
    assert_eq!(**received, payload);
    assert!(meta.rates.stated_limits_unusable);
    assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 3);
    assert!(
        matches!(events.recv().await, Some(SocketEvent::Data { value, .. }) if **value == frame)
    );
    assert!(driver.pending.is_empty());
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn missing_payload_keeps_original_frame_and_correlated_response_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    let (pending, rx) = pending()?;
    driver.pending.insert("correlated".into(), pending);
    let frame = json!({"id":"correlated","status":200,"futureEnvelope":[1,2,3]});
    assert!(matches!(
        driver.response(zeroized(frame.clone())),
        Err(Error::Gap("WebSocket response payload"))
    ));
    let result = rx.await?;
    assert!(
        matches!(result, Err(Error::Transport { meta:Some(meta), outcome:Outcome::Unknown, .. })
        if meta.status == 200 && meta.client_order_ids["newClientOrderId"] == "retained:1")
    );
    assert!(
        matches!(events.recv().await, Some(SocketEvent::Data { value, .. }) if **value == frame)
    );
    Ok(())
}

#[tokio::test]
async fn malformed_limits_after_cancellation_deliver_late_answer_then_original_frame()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    let (pending, rx) = pending()?;
    drop(rx);
    driver.pending.insert("correlated".into(), pending);
    let payload = json!({"orderId":7,"clientOrderId":"retained:1"});
    let frame = json!({"id":"correlated","status":200,"result":payload,
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":0,"count":3}]});
    assert!(matches!(
        driver.response(zeroized(frame.clone())),
        Err(Error::Gap("stated rate limit without a positive limit"))
    ));
    assert!(
        matches!(events.recv().await, Some(SocketEvent::Late { id, answer: Ok((value, meta)), .. })
        if id.as_str() == "correlated" && **value == payload && meta.rates.stated_limits_unusable)
    );
    assert!(
        matches!(events.recv().await, Some(SocketEvent::Data { value, .. }) if **value == frame)
    );
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn exhausted_incoming_budget_retires_without_flushing_queued_pong()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, mut peer) = fixture().await?;
    driver.incoming_limit = 1;
    assert!(
        driver
            .charge_incoming(Instant::now(), IncomingCharge::Pong)
            .is_ok()
    );
    peer.send(Message::ping(b"queued-pong".as_slice())).await?;
    driver.run().await?;
    assert!(matches!(
        events.recv().await,
        Some(SocketEvent::Established(_))
    ));
    assert!(matches!(
        events.recv().await,
        Some(SocketEvent::Gap {
            error: Error::Gap("documented ping/pong rate exceeded"),
            ..
        })
    ));
    assert!(matches!(events.recv().await, Some(SocketEvent::Retired(_))));
    assert!(events.recv().await.is_none());
    let received = tokio::time::timeout(Duration::from_secs(1), peer.next()).await?;
    assert!(
        !matches!(received, Some(Ok(_))),
        "retirement flushed an unadmitted frame"
    );
    Ok(())
}

/// A pong may take the slot that no control may have, and then two charges have to leave before
/// the next control fits.
#[tokio::test]
async fn a_refused_control_waits_until_enough_messages_have_left_the_window()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, _events, _peer) = fixture().await?;
    driver.incoming_limit = 3;
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    for (millis, charge) in [
        (0, IncomingCharge::Control),
        (400, IncomingCharge::Control),
        (500, IncomingCharge::Pong),
    ] {
        assert_eq!(driver.charge_incoming(at(millis), charge), Ok(()));
    }
    let wait = Err(Duration::from_millis(800));
    assert_eq!(
        driver.charge_incoming(at(600), IncomingCharge::Control),
        wait
    );
    assert!(
        driver
            .charge_incoming(at(1399), IncomingCharge::Control)
            .is_err()
    );
    assert_eq!(
        driver.charge_incoming(at(1400), IncomingCharge::Control),
        Ok(())
    );
    Ok(())
}

struct SteppedClock {
    before: Instant,
    due: Instant,
    samples_before_due: u64,
    reads: AtomicU64,
}

impl SteppedClock {
    fn new(before: Instant, due: Instant, samples_before_due: u64) -> Self {
        Self {
            before,
            due,
            samples_before_due,
            reads: AtomicU64::new(0),
        }
    }
}

impl Clock for SteppedClock {
    fn now_millis(&self) -> Result<u64, Error> {
        Ok(1_700_000_001_000)
    }

    fn monotonic_now(&self) -> Instant {
        if self.reads.fetch_add(1, Ordering::Relaxed) < self.samples_before_due {
            self.before
        } else {
            self.due
        }
    }
}

fn order_command(deadline: Instant) -> Result<(Command, ResponseReceiver), Error> {
    let request = crate::usdm::ws_requests::NewOrder::new()
        .symbol(crate::Symbol::new("BTCUSDT")?)
        .side("BUY")
        .type_value("MARKET")
        .quantity(crate::Decimal::ONE)
        .new_client_order_id(crate::ClientOrderId::new("fixture/pre-send")?);
    let params = super::super::parameters(&request)?;
    let cost = request.cost_with_parameters(&params)?;
    let (reply, rx) = oneshot::channel();
    Ok((
        Command::Call {
            op: Box::new(<crate::usdm::ws_requests::NewOrder as Request>::OP),
            params,
            cost: Box::new(cost),
            id: RequestId::new("before-send")?,
            deadline,
            reply,
        },
        rx,
    ))
}

async fn close_without_a_request(
    driver: SocketDriver,
    mut events: SocketEvents,
    peer: &mut WebSocketStream<TcpStream>,
) -> Result<(), Box<dyn std::error::Error>> {
    events.stop();
    // The peer acknowledges the close even if an unexpected request preceded it.
    let serve_close = async {
        let mut received_request = false;
        while let Some(frame) = peer.next().await {
            if frame?.is_close() {
                peer.flush().await?;
                return Ok::<_, tokio_websockets::Error>(received_request);
            }
            received_request = true;
        }
        Ok(received_request)
    };
    let (retirement, received_request) = tokio::join!(driver.run(), serve_close);
    retirement?;
    if received_request? {
        return Err("an expired or cancelled command reached the venue".into());
    }
    let established = events.recv().await;
    let retired = events.recv().await;
    if !matches!(established, Some(SocketEvent::Established(_)))
        || !matches!(retired, Some(SocketEvent::Retired(_)))
        || events.recv().await.is_some()
    {
        return Err("socket retirement did not preserve the lifecycle".into());
    }
    Ok(())
}

#[tokio::test]
async fn order_expiring_on_the_last_clock_sample_never_reaches_the_socket()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, events, mut peer) = fixture().await?;
    driver.credentials = Some(Credentials::hmac("fixture-key", "fixture-secret")?);
    let start = Instant::now();
    let due = start + Duration::from_secs(10);
    driver.clock = Arc::new(SteppedClock::new(start, due, 2));
    let (command, mut reply) = order_command(due)?;
    driver.command(command).await?;
    assert!(matches!(reply.try_recv(), Ok(Err(Error::Expired(_)))));
    close_without_a_request(driver, events, &mut peer).await
}

#[tokio::test]
async fn control_expiring_after_encoding_never_reaches_the_socket()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, events, mut peer) = fixture().await?;
    let start = Instant::now();
    let due = start + Duration::from_secs(10);
    driver.clock = Arc::new(SteppedClock::new(start, due, 1));
    let (reply, mut result) = oneshot::channel();
    driver
        .command(Command::Control {
            control: StreamControl::Subscribe,
            streams: vec!["btcusdt@aggTrade".to_owned()],
            deadline: due,
            reply,
        })
        .await?;
    assert!(matches!(
        result.try_recv(),
        Ok(Err(Error::Expired("SUBSCRIBE")))
    ));
    // An expired subscription must not spend a control message or consume its ID.
    assert_eq!(driver.incoming.len(), 0);
    close_without_a_request(driver, events, &mut peer).await
}

struct StoppingSigner(CancellationToken);

impl super::super::Signer for StoppingSigner {
    fn sign(&self, _: &[u8]) -> Result<String, Error> {
        self.0.cancel();
        Ok("fixture-signature".into())
    }
}

#[tokio::test]
async fn stopping_during_signing_keeps_the_unsent_order_attribution()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, events, mut peer) = fixture().await?;
    driver.credentials = Some(Credentials::external(
        "fixture-key",
        Arc::new(StoppingSigner(driver.stop.clone())),
    )?);
    let (command, mut reply) = order_command(Instant::now() + Duration::from_secs(10))?;
    assert!(matches!(driver.command(command).await, Err(Error::Closed)));
    // Even after the generation retires this command never reached the write poll.
    close_without_a_request(driver, events, &mut peer).await?;
    assert!(
        matches!(reply.try_recv(), Ok(Err(Error::NotSent { client_order_ids, .. })) if client_order_ids["newClientOrderId"] == "fixture/pre-send")
    );
    Ok(())
}

struct DroppingSigner(Mutex<Option<ResponseReceiver>>);

impl super::super::Signer for DroppingSigner {
    fn sign(&self, _: &[u8]) -> Result<String, Error> {
        self.0.lock().map_err(|_| Error::Signing)?.take();
        Ok("fixture-signature".into())
    }
}

#[tokio::test]
async fn cancellation_during_signing_prevents_the_socket_write()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, events, mut peer) = fixture().await?;
    let (command, reply) = order_command(Instant::now() + Duration::from_secs(10))?;
    driver.credentials = Some(Credentials::external(
        "fixture-key",
        Arc::new(DroppingSigner(Mutex::new(Some(reply)))),
    )?);
    driver.command(command).await?;
    close_without_a_request(driver, events, &mut peer).await
}

struct FixedMonotonicClock(Instant);

impl Clock for FixedMonotonicClock {
    fn now_millis(&self) -> Result<u64, Error> {
        Ok(1_700_000_001_000)
    }

    fn monotonic_now(&self) -> Instant {
        self.0
    }

    fn wait_until(
        &self,
        deadline: Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        if deadline <= self.0 {
            Box::pin(std::future::ready(()))
        } else {
            Box::pin(std::future::pending())
        }
    }
}

fn latest_instant() -> Instant {
    let mut instant = Instant::now();
    for nanos in [false, true] {
        for bit in (0..64).rev() {
            let duration = if nanos {
                Duration::from_nanos(1_u64 << bit)
            } else {
                Duration::from_secs(1_u64 << bit)
            };
            if let Some(later) = instant.checked_add(duration) {
                instant = later;
            }
        }
    }
    instant
}

#[tokio::test]
async fn an_unrepresentable_pong_deadline_retires_the_generation_and_settles_pending_work()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, mut peer) = fixture().await?;
    let latest = latest_instant();
    let now = latest
        .checked_sub(Duration::from_millis(500))
        .ok_or("instant range")?;
    assert!(now.checked_add(driver.timeout).is_none());
    driver.clock = Arc::new(FixedMonotonicClock(now));
    let (mut sent, reply) = pending()?;
    sent.deadline = latest;
    driver.pending.insert("correlated".into(), sent);
    peer.send(Message::ping(b"fixture".as_slice())).await?;
    assert!(matches!(
        driver.run().await,
        Err(Error::Configuration("socket timeout range"))
    ));
    assert!(
        matches!(reply.await?, Err(Error::Transport { outcome: Outcome::Unknown, client_order_ids, .. }) if client_order_ids["newClientOrderId"] == "retained:1")
    );
    assert!(matches!(
        events.recv().await,
        Some(SocketEvent::Established(_))
    ));
    assert!(matches!(events.recv().await, Some(SocketEvent::Retired(_))));
    assert!(events.recv().await.is_none());
    Ok(())
}

/// The evidence of an SBE result that did not decode, as its decoder reports it.
fn unread() -> Error {
    Error::BinaryDecode {
        schema_id: Some(3),
        version: Some(6),
        template_id: Some(300),
        offset: 16,
        reason: "truncated binary field",
        malformed: Some(Box::new(malformed_field("orderId", "a 64-bit integer"))),
    }
}

#[tokio::test]
async fn an_unread_result_beside_malformed_limits_answers_its_caller_before_the_gap()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    let (pending, rx) = pending()?;
    driver.pending.insert("correlated".into(), pending);
    let envelope = zeroized(json!({"id":"correlated","status":200,
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":0,"count":3}]}));
    assert!(matches!(
        driver.unread_response(&envelope, unread()),
        Err(Error::Gap("stated rate limit without a positive limit"))
    ));
    let Err(Error::Transport {
        outcome: Outcome::Unknown,
        failure: Some(TransportFailure::BinaryDecodeFailed),
        malformed: Some(malformed),
        meta: Some(meta),
        ..
    }) = rx.await?
    else {
        return Err("the caller keeps the reply's evidence".into());
    };
    assert_eq!(*malformed, malformed_field("orderId", "a 64-bit integer"));
    assert!(meta.rates.stated_limits_unusable);
    assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 3);
    assert!(matches!(
        events.recv().await,
        Some(SocketEvent::RecordLoss { .. })
    ));
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

/// An unread account limit query adopts no limit, and is no malformed limit statement.
#[tokio::test]
async fn an_unread_account_limit_query_is_a_failed_read_without_a_gap()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    let (mut pending, rx) = pending()?;
    pending.op = <crate::spot::ws_requests::AccountRateLimitsOrders as Request>::OP;
    driver.pending.insert("correlated".into(), pending);
    let envelope = zeroized(json!({"id":"correlated","status":200,"rateLimits":[]}));
    driver.unread_response(&envelope, unread())?;
    assert!(matches!(
        rx.await?,
        Err(Error::Transport { outcome: Outcome::ReadFailed, meta: Some(meta), .. })
            if !meta.rates.stated_limits_unusable
    ));
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

struct Unreadable;

impl Clock for Unreadable {
    fn now_millis(&self) -> Result<u64, Error> {
        Err(Error::Configuration("synthetic clock failure"))
    }
}

/// The reply states no status. Its retry timing still applies, whatever the clock does.
#[tokio::test]
async fn a_reply_without_a_status_holds_the_pool_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    for (retry_after, timed) in [(json!(2_000), true), (json!("soon"), false)] {
        let (mut driver, mut events, _peer) = fixture().await?;
        driver.clock = Arc::new(Unreadable);
        let (pending, rx) = pending()?;
        driver.pending.insert("correlated".into(), pending);
        let frame = json!({"id":"correlated","error":{"code":-1003,"retryAfter":retry_after}});
        assert!(matches!(
            driver.response(zeroized(frame)),
            Err(Error::Gap("WebSocket response status"))
        ));
        let answer = rx.await?;
        assert!(
            matches!(&answer, Err(Error::Transport { malformed: Some(at), meta: None, .. }) if at.field == "status"),
            "{answer:?}"
        );
        assert!(matches!(
            events.recv().await,
            Some(SocketEvent::Data { .. })
        ));
        let holds = driver.budgets.hold_control();
        let snapshot = holds.snapshot()?;
        assert!(snapshot.receipt_clock().is_some(), "{retry_after}");
        assert_eq!(snapshot.venue().is_none(), timed, "{retry_after}");
        // The deadline that the venue stated stands once the clock is readable again.
        holds.release_unknown_ban()?;
        let admitted = driver.budgets.admit(Cost::default(), 1_000);
        assert_eq!(
            matches!(admitted, Err(Error::Admission { .. })),
            timed,
            "{retry_after}: {admitted:?}"
        );
    }
    Ok(())
}

/// No event carries the envelope of an unread reply, so its answer does, on time and late,
/// although the counts cannot be dated.
#[tokio::test]
async fn an_unread_reply_keeps_its_evidence_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    for late in [false, true] {
        let (mut driver, mut events, _peer) = fixture().await?;
        driver.clock = Arc::new(Unreadable);
        let (mut pending, rx) = pending()?;
        if late {
            pending.reply = None;
        }
        driver.pending.insert("correlated".into(), pending);
        let envelope = zeroized(json!({"id":"correlated","status":418,
            "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":6000,"count":3}],
            "error":{"retryAfter":2_000}}));
        assert!(matches!(
            driver.unread_response(&envelope, unread()),
            Err(Error::Gap("clock unavailable after response"))
        ));
        let answer = if late {
            let Some(SocketEvent::Late { id, answer, .. }) = events.recv().await else {
                return Err("a late answer is delivered".into());
            };
            assert_eq!(id.as_str(), "correlated");
            answer
        } else {
            rx.await?
        };
        let Err(Error::Transport {
            client_order_ids,
            outcome: Outcome::Unknown,
            failure: Some(TransportFailure::BinaryDecodeFailed),
            malformed: Some(malformed),
            meta: Some(meta),
            ..
        }) = answer
        else {
            return Err("the answer keeps the reply's evidence".into());
        };
        assert_eq!(client_order_ids["newClientOrderId"], "retained:1");
        assert_eq!(*malformed, malformed_field("orderId", "a 64-bit integer"));
        assert_eq!(meta.status, 418);
        assert_eq!(meta.client_order_ids, client_order_ids);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 3);
        // How long the deadline is away cannot be told without the time.
        assert_eq!(meta.rates.retry_after, None);
        assert!(meta.rates.retry_after_unusable);
        assert!(matches!(
            events.recv().await,
            Some(SocketEvent::RecordLoss { .. })
        ));
        assert!(events.rx.try_recv().is_err());
        assert!(
            driver
                .budgets
                .hold_control()
                .snapshot()?
                .receipt_clock()
                .is_some()
        );
    }
    Ok(())
}

/// Records, whenever the pool is held, whether the caller already had its answer.
struct AnswerAtHold(Mutex<(ResponseReceiver, Vec<bool>)>);

impl super::super::HoldObserver for AnswerAtHold {
    fn observe(&self, _: super::super::HoldEvent) {
        if let Ok(mut state) = self.0.lock() {
            let answered = state.0.try_recv().is_ok();
            state.1.push(answered);
        }
    }
}

/// The caller may send again as soon as it has its answer, so the hold must stand by then.
#[tokio::test]
async fn the_pool_is_held_before_the_answer_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, _events, _peer) = fixture().await?;
    driver.clock = Arc::new(Unreadable);
    let (pending, rx) = pending()?;
    driver.pending.insert("correlated".into(), pending);
    let observer = Arc::new(AnswerAtHold(Mutex::new((rx, Vec::new()))));
    driver.budgets.set_hold_observer(observer.clone())?;
    let frame = json!({"id":"correlated","status":200,"result":{"orderId":7}});
    assert!(driver.response(zeroized(frame)).is_err());
    let mut state = observer.0.lock().map_err(|_| "observer")?;
    assert_eq!(state.1, [false]);
    assert!(matches!(state.0.try_recv(), Ok(Ok(_))));
    Ok(())
}

/// Neither an unreadable clock nor malformed limits hide the other, or the venue's answer.
#[tokio::test]
async fn malformed_limits_are_reported_beside_the_answer_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, mut events, _peer) = fixture().await?;
    driver.clock = Arc::new(Unreadable);
    let (pending, rx) = pending()?;
    driver.pending.insert("correlated".into(), pending);
    let payload = json!({"orderId":7,"clientOrderId":"retained:1"});
    let frame = json!({"id":"correlated","status":200,"result":payload,
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":0,"count":3}]});
    assert!(matches!(
        driver.response(zeroized(frame.clone())),
        Err(Error::Gap("clock unavailable after response"))
    ));
    let (received, meta) = rx.await??;
    assert_eq!(**received, payload);
    assert!(meta.rates.stated_limits_unusable);
    assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 3);
    assert!(
        matches!(events.recv().await, Some(SocketEvent::Data { value, .. }) if **value == frame)
    );
    assert!(events.rx.try_recv().is_err());
    Ok(())
}

struct OneSecondIn;

impl Clock for OneSecondIn {
    fn now_millis(&self) -> Result<u64, Error> {
        Ok(1_000)
    }
}

/// A successful order costs no weight, and its charge is given back down to the count that the
/// reply states. A count without a receipt time sets no such bound, so the charge then stays.
#[tokio::test]
async fn an_accepted_order_keeps_its_charge_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    // The weight limit and count that the reply states, if any, and the weight then in use.
    for (clock, stated, used) in [
        (Arc::new(OneSecondIn) as Arc<dyn Clock>, None, 0),
        (Arc::new(OneSecondIn), Some((6_000, 3)), 3),
        (Arc::new(OneSecondIn), Some((6_000, 42)), 42),
        // A malformed limit is not adopted, and the count beside it is still a bound.
        (Arc::new(OneSecondIn), Some((0, 3)), 3),
        (Arc::new(Unreadable), None, 5),
        (Arc::new(Unreadable), Some((6_000, 3)), 5),
        (Arc::new(Unreadable), Some((6_000, 42)), 5),
        (Arc::new(Unreadable), Some((0, 3)), 5),
    ] {
        let (mut driver, _events, _peer) = fixture().await?;
        let readable = clock.now_millis().is_ok();
        driver.clock = clock;
        driver.budgets = Budgets::new(super::super::BudgetLimits::spot())?;
        let charge = Cost {
            ws_weight: 5,
            ..Cost::default()
        };
        driver.budgets.admit(charge, 1_000)?;
        assert_eq!(driver.budgets.usage(1_000)?.request_weight.used, 5);
        let (mut pending, rx) = pending()?;
        pending.op = <crate::spot::ws_requests::OrderPlace as Request>::OP;
        pending.admitted_at = 1_000;
        pending.weight = 5;
        driver.pending.insert("correlated".into(), pending);
        let limits: Vec<Value> = stated
            .iter()
            .map(|(limit, count)| {
                json!({"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,
                    "limit":limit,"count":count})
            })
            .collect();
        let settled = driver.response(zeroized(
            json!({"id":"correlated","status":200,"result":{"orderId":7},"rateLimits":limits}),
        ));
        let usable = stated.is_none_or(|(limit, _)| limit > 0);
        assert_eq!(settled.is_ok(), readable && usable, "{settled:?}");
        rx.await??;
        let weight = driver.budgets.usage(1_000)?.request_weight;
        assert_eq!(weight.used, used, "readable {readable}, stated {stated:?}");
        // A limit needs no receipt time, so the pool adopts a valid one in either case.
        let adopted = stated.is_some() && usable;
        assert_eq!(weight.source == crate::LimitSource::Stated, adopted);
    }
    Ok(())
}

/// An account limit query states limits, which need no date, and counts, which its caller gets.
#[tokio::test]
async fn an_account_limit_query_keeps_its_counts_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut driver, _events, _peer) = fixture().await?;
    driver.clock = Arc::new(Unreadable);
    let (mut pending, rx) = pending()?;
    pending.op = <crate::spot::ws_requests::AccountRateLimitsOrders as Request>::OP;
    driver.pending.insert("correlated".into(), pending);
    let limits = json!([{"rateLimitType":"ORDERS","interval":"SECOND","intervalNum":10,"limit":50,"count":9}]);
    let frame = json!({"id":"correlated","status":200,"result":limits,"rateLimits":[]});
    assert!(matches!(
        driver.response(zeroized(frame)),
        Err(Error::Gap("clock unavailable after response"))
    ));
    let (received, meta) = rx.await??;
    assert_eq!(**received, limits);
    assert!(!meta.rates.stated_limits_unusable);
    assert_eq!(meta.rates.counters["x-mbx-order-count-10s"], 9);
    let usage = driver.budgets.account_usage(1_700_000_001_000)?;
    let window = usage.orders.first().ok_or("the ten-second window")?;
    assert_eq!(
        (window.interval, window.limit, window.used),
        (Duration::from_secs(10), 50, 0)
    );
    Ok(())
}

/// Whatever keeps the rate evidence from being applied, the request is still answered with
/// what the reply states, and the failure ends the generation. A failing budget loses nothing
/// of the stream, so `run` returns it and no gap is reported.
#[tokio::test]
async fn a_reply_answers_its_request_when_its_rate_evidence_cannot_be_applied()
-> Result<(), Box<dyn std::error::Error>> {
    let order = json!({"orderId":7,"clientOrderId":"retained:1"});
    for frame in [
        json!({"id":"correlated","status":200,"result":order}),
        json!({"id":"correlated","status":200}),
        json!({"id":"correlated","result":order}),
    ] {
        let (mut driver, mut events, mut peer) = fixture().await?;
        let (pending, rx) = pending()?;
        driver.pending.insert("correlated".into(), pending);
        crate::core::rate::tests::poison_ip(&driver.budgets);
        peer.send(Message::text(frame.to_string())).await?;
        drop(peer);
        let ended = driver.run().await;
        assert!(
            matches!(ended, Err(Error::Configuration("IP budget poisoned"))),
            "{frame}: {ended:?}"
        );
        let stated = frame["status"].as_u64();
        match rx.await? {
            Ok((received, meta)) => {
                assert_eq!(**received, frame["result"]);
                assert_eq!(Some(u64::from(meta.status)), stated);
            }
            Err(Error::Transport {
                malformed: Some(malformed),
                meta,
                ..
            }) => {
                assert_eq!(meta.map(|meta| u64::from(meta.status)), stated);
                let field = if stated.is_some() { REPLY } else { "status" };
                assert_eq!(malformed.field, field);
            }
            Err(error) => return Err(error.into()),
        }
        assert!(matches!(
            events.recv().await,
            Some(SocketEvent::Established(_))
        ));
        assert!(
            matches!(events.recv().await, Some(SocketEvent::Data { value, .. }) if **value == frame)
        );
        assert!(matches!(events.recv().await, Some(SocketEvent::Retired(_))));
        assert!(events.recv().await.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn an_unmatched_rate_refusal_holds_the_pool_without_a_readable_clock()
-> Result<(), Box<dyn std::error::Error>> {
    for decoded in [true, false] {
        let (mut driver, mut events, _peer) = fixture().await?;
        driver.clock = Arc::new(Unreadable);
        let frame = json!({"id":null,"status":429,"error":{"code":-1003,"retryAfter":u64::MAX}});
        // Neither form ends the generation.
        if decoded {
            driver.response(zeroized(frame.clone()))?;
        } else {
            driver.unread_response(&zeroized(frame.clone()), unread())?;
        }
        match events.recv().await {
            Some(SocketEvent::Data { value, .. }) if decoded => assert_eq!(**value, frame),
            Some(SocketEvent::RecordLoss { .. }) if !decoded => {}
            _ => return Err("the refusal is delivered".into()),
        }
        let refused = driver.budgets.admit(Cost::default(), 1_700_000_000_000);
        assert!(
            matches!(
                refused,
                Err(Error::ReceiptClockHold | Error::Admission { .. })
            ),
            "{refused:?}"
        );
    }
    Ok(())
}
