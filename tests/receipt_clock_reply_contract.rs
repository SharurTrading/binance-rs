// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A WebSocket API reply that arrives while the client cannot read its clock still answers its
//! request with all that it states, on time and late, in JSON and in SBE. The IP pool is held
//! before that answer is delivered.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    Clock, Credentials, Error, Outcome, RequestId, ResponseMeta, Symbol, TransportFailure,
    WeightPools, spot, usdm,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use support::deadline;
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};
use tokio_websockets::{Limits, Message, ServerBuilder};

const NOW_MILLIS: u64 = 1_700_000_001_000;

/// A clock that can be read until the venue's reply is on its way.
#[derive(Default)]
struct FailingClock(AtomicBool);

impl Clock for FailingClock {
    fn now_millis(&self) -> Result<u64, Error> {
        if self.0.load(Ordering::SeqCst) {
            Err(Error::Configuration("synthetic clock failure"))
        } else {
            Ok(NOW_MILLIS)
        }
    }
}

// --- the reply, by the pinned SBE schema 3:6 and as JSON ---

fn sbe_header(block: u16, template: u16) -> Vec<u8> {
    [block, template, 3, 6].map(u16::to_le_bytes).concat()
}

/// `WebSocketResponse` 50 stating one minute weight count around `result`.
fn sbe_reply(id: &str, status: u16, result: &[u8]) -> Message {
    let mut b = sbe_header(3, 50);
    b.push(0);
    b.extend(status.to_le_bytes());
    b.extend(19_u16.to_le_bytes());
    b.extend(1_u16.to_le_bytes());
    // REQUEST_WEIGHT, MINUTE, 1, limit, count
    b.extend([2, 1, 1]);
    b.extend(6000_i64.to_le_bytes());
    b.extend(42_i64.to_le_bytes());
    b.push(u8::try_from(id.len()).unwrap());
    b.extend(id.as_bytes());
    b.extend(u32::try_from(result.len()).unwrap().to_le_bytes());
    b.extend(result);
    Message::binary(b)
}

/// `NewOrderAckResponse` 300.
fn sbe_ack() -> Vec<u8> {
    let mut b = sbe_header(24, 300);
    b.extend(7_i64.to_le_bytes());
    b.extend(i64::MIN.to_le_bytes());
    b.extend(1_700_000_001_000_000_i64.to_le_bytes());
    for text in ["BTCUSDT", "caller-order"] {
        b.push(u8::try_from(text.len()).unwrap());
        b.extend(text.as_bytes());
    }
    b
}

/// `ErrorResponse` 100 with the time to retry at, if there is one.
fn sbe_error(code: i16, retry_after_micros: Option<i64>) -> Vec<u8> {
    let mut b = sbe_header(18, 100);
    b.extend(code.to_le_bytes());
    b.extend(i64::MIN.to_le_bytes());
    b.extend(retry_after_micros.unwrap_or(i64::MIN).to_le_bytes());
    b.extend(6_u16.to_le_bytes());
    b.extend(b"denied");
    b.extend(0_u32.to_le_bytes());
    b
}

fn json_reply(id: &str, status: u16, member: &str, payload: &Value) -> Message {
    Message::text(
        json!({"id": id, "status": status, member: payload,
            "rateLimits": [{"rateLimitType": "REQUEST_WEIGHT", "interval": "MINUTE",
                "intervalNum": 1, "limit": 6000, "count": 42}]})
        .to_string(),
    )
}

/// What the venue says of the order.
#[derive(Clone, Copy, Debug)]
enum Verdict {
    Accepted,
    Refused,
    /// An IP ban until 30 seconds from now.
    Banned,
}

impl Verdict {
    fn reply(self, id: &str, sbe: bool) -> Message {
        let until = NOW_MILLIS + 30_000;
        let order = json!({"symbol": "BTCUSDT", "orderId": 7, "orderListId": -1,
            "clientOrderId": "caller-order", "transactTime": NOW_MILLIS});
        match (self, sbe) {
            (Self::Accepted, true) => sbe_reply(id, 200, &sbe_ack()),
            (Self::Accepted, false) => json_reply(id, 200, "result", &order),
            (Self::Refused, true) => sbe_reply(id, 400, &sbe_error(-2010, None)),
            (Self::Refused, false) => {
                let error = json!({"code": -2010, "msg": "denied"});
                json_reply(id, 400, "error", &error)
            }
            (Self::Banned, true) => {
                let until = i64::try_from(until * 1000).unwrap();
                sbe_reply(id, 418, &sbe_error(-1003, Some(until)))
            }
            (Self::Banned, false) => {
                let error = json!({"code": -1003, "msg": "denied", "data": {"retryAfter": until}});
                json_reply(id, 418, "error", &error)
            }
        }
    }
}

// --- one request on one socket, answered once the clock has failed ---

/// Answer one request. The reply waits until `release` is sent, and the clock then fails.
async fn peer(
    clock: Arc<FailingClock>,
    reply: impl Fn(&str) -> Message + Send + 'static,
) -> (
    String,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
    JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (seen, received) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        let frame = ws.next().await.unwrap().unwrap();
        let request: Value = serde_json::from_slice(frame.as_payload()).unwrap();
        seen.send(()).unwrap();
        released.await.unwrap();
        clock.0.store(true, Ordering::SeqCst);
        let id = request["id"].as_str().unwrap();
        ws.send(reply(id)).await.unwrap();
        // The client ends this generation, and sends no further request on it.
        let frame = ws.next().await.unwrap().unwrap();
        assert!(frame.is_close(), "{frame:?}");
        ws.flush().await.unwrap();
    });
    (url, received, release, task)
}

fn order() -> spot::ws_requests::OrderPlace {
    spot::ws_requests::OrderPlace::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity("0.125".parse().unwrap())
        .new_client_order_id(spot::ClientOrderId::new("caller-order").unwrap())
}

/// What the caller is told of its order: the venue's order ID and the caller's own, or the
/// failure, with everything that belongs to the reply as a whole.
#[derive(Debug)]
struct Told {
    order: Result<(i64, String), Error>,
    meta: Option<ResponseMeta>,
    /// The whole reply, as the event that follows the answer has it.
    event: Value,
}

/// Place one order whose reply arrives without a readable clock, and check what must hold
/// whatever the reply says: the pool was held before the answer came, and the generation
/// ends after it, with the reply as an event before its gap.
async fn place(sbe: bool, late: bool, reply: impl Fn(&str) -> Message + Send + 'static) -> Told {
    let case = format!("sbe {sbe}, late {late}");
    let clock = Arc::new(FailingClock::default());
    let (url, received, release, peer) = peer(Arc::clone(&clock), reply).await;
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&url)
        .unwrap()
        // The other client of the pool has a host that accepts no connection.
        .rest_url("http://127.0.0.1:1")
        .unwrap()
        .clock(clock.clone())
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap());
    let other = spot::RestClient::new(config.clone()).unwrap();
    let pool = config.hold_control();
    let (client, mut events, driver) = if sbe {
        spot::WsClient::connect_sbe(config).await.unwrap()
    } else {
        spot::WsClient::connect(config).await.unwrap()
    };
    let driver = tokio::spawn(driver.run());
    let first = events.recv().await;
    assert!(matches!(first, Some(spot::ApiEvent::Established(_))));
    let call = tokio::spawn(async move {
        client
            .order_place(&order(), RequestId::new("order").unwrap(), deadline())
            .await
    });
    received.await.unwrap();
    let (order, meta) = if late {
        call.abort();
        assert!(call.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        let Some(spot::ApiEvent::LateResponse { id, result, .. }) = events.recv().await else {
            panic!("{case}: the late answer keeps its request")
        };
        assert_eq!(id.as_str(), "order");
        match result {
            Ok(response) => {
                let spot::event_payloads::ApiPayload::OrderPlace(order) = response.data else {
                    panic!("{case}: {:?}", response.data)
                };
                (
                    Ok((order.order_id, order.client_order_id.as_str().to_owned())),
                    Some(response.meta),
                )
            }
            Err(error) => failed(error),
        }
    } else {
        release.send(()).unwrap();
        match call.await.unwrap() {
            Ok(response) => (
                Ok((
                    response.data.order_id,
                    response.data.client_order_id.as_str().to_owned(),
                )),
                Some(response.meta),
            ),
            Err(error) => failed(error),
        }
    };
    assert!(pool.snapshot().unwrap().receipt_clock().is_some(), "{case}");
    clock.0.store(false, Ordering::SeqCst);
    let request = spot::rest_requests::Time::new();
    let refused = other.time(&request, deadline()).await;
    assert!(
        matches!(
            refused,
            Err(Error::ReceiptClockHold | Error::Admission { .. })
        ),
        "{case}: {refused:?}"
    );
    let Some(spot::ApiEvent::Unknown { payload, .. }) = events.recv().await else {
        panic!("{case}: the whole reply follows its answer")
    };
    let event = payload.as_value().clone();
    assert_eq!(event["id"], "order", "{case}");
    let gap = events.recv().await;
    assert!(
        matches!(
            gap,
            Some(spot::ApiEvent::Gap {
                error: Error::Gap("clock unavailable after response"),
                ..
            })
        ),
        "{case}: {gap:?}"
    );
    assert!(matches!(
        events.recv().await,
        Some(spot::ApiEvent::Retired(_))
    ));
    driver.await.unwrap().unwrap();
    peer.await.unwrap();
    Told { order, meta, event }
}

fn failed(error: Error) -> (Result<(i64, String), Error>, Option<ResponseMeta>) {
    let meta = match &error {
        Error::Transport { meta, .. } => meta.as_deref().cloned(),
        _ => None,
    };
    (Err(error), meta)
}

const WAYS: [(bool, bool); 4] = [(false, false), (false, true), (true, false), (true, true)];

/// The venue's acknowledgment proves that it has the order, whatever this client's clock does.
#[tokio::test]
async fn an_accepted_order_is_reported_accepted_without_a_readable_clock() {
    for (sbe, late) in WAYS {
        let case = format!("sbe {sbe}, late {late}");
        let told = place(sbe, late, move |id| Verdict::Accepted.reply(id, sbe)).await;
        let order = told
            .order
            .unwrap_or_else(|error| panic!("{case}: {error:?}"));
        assert_eq!(order, (7, "caller-order".to_owned()), "{case}");
        let meta = told.meta.unwrap();
        assert_eq!(meta.status, 200, "{case}");
        assert_eq!(meta.operation, "orderPlace", "{case}");
        assert_eq!(meta.client_order_ids["newClientOrderId"], "caller-order");
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 42, "{case}");
        assert_eq!(meta.rates.stated_weight_per_minute, Some(6000), "{case}");
        assert!(!meta.rates.stated_limits_unusable, "{case}");
        assert!(!meta.rates.retry_after_unusable, "{case}");
    }
}

/// A refusal keeps its code, and its outcome is the one documented for that code: `-2010` says
/// that there is no order to look for, and `-1003` does not.
#[tokio::test]
async fn a_refused_order_is_reported_refused_without_a_readable_clock() {
    for (verdict, status, code, outcome) in [
        (Verdict::Refused, 400, -2010, Outcome::Rejected),
        (Verdict::Banned, 418, -1003, Outcome::Unknown),
    ] {
        for (sbe, late) in WAYS {
            let case = format!("{verdict:?}, sbe {sbe}, late {late}");
            let told = place(sbe, late, move |id| verdict.reply(id, sbe)).await;
            let Err(Error::Venue(refusal)) = told.order else {
                panic!("{case}: {told:?}")
            };
            assert_eq!(refusal.outcome, outcome, "{case}");
            assert_eq!(refusal.status, status, "{case}");
            assert_eq!(refusal.code, Some(code), "{case}");
            assert_eq!(refusal.operation, "orderPlace", "{case}");
            assert_eq!(refusal.client_order_ids["newClientOrderId"], "caller-order");
            assert_eq!(refusal.rates.counters["x-mbx-used-weight-1m"], 42, "{case}");
            // The wait is measured from this client's clock. The event has the deadline itself.
            assert_eq!(refusal.rates.retry_after, None, "{case}");
            assert_eq!(refusal.rates.retry_after_unusable, status == 418, "{case}");
            let (deadline, unit) = if sbe {
                ("/error/retryAfter", 1000)
            } else {
                ("/error/data/retryAfter", 1)
            };
            let deadline = told.event.pointer(deadline).and_then(Value::as_u64);
            let until = (NOW_MILLIS + 30_000) * unit;
            assert_eq!(deadline, (status == 418).then_some(until), "{case}");
        }
    }
}

/// A reply that does not fit its model names the field at fault, as with a readable clock.
#[tokio::test]
async fn a_reply_that_does_not_fit_its_model_names_its_field_without_a_readable_clock() {
    for late in [false, true] {
        let told = place(false, late, |id| {
            let order = json!({"symbol": "BTCUSDT", "orderId": 7, "clientOrderId": "caller-order",
                "transactTime": 1, "fills": [{"price": "1"}, {"price": "synthetic"}]});
            json_reply(id, 200, "result", &order)
        })
        .await;
        let Err(Error::Transport {
            client_order_ids,
            outcome,
            failure,
            malformed: Some(malformed),
            ..
        }) = told.order
        else {
            panic!("late {late}: {told:?}")
        };
        assert_eq!(client_order_ids["newClientOrderId"], "caller-order");
        assert_eq!(outcome, Outcome::Unknown);
        assert_eq!(failure, Some(TransportFailure::ResponseDecodeFailed));
        assert_eq!(malformed.field, "fills[1].price");
        assert_eq!(malformed.expected, "an exact decimal");
        let meta = told.meta.unwrap();
        assert_eq!(meta.status, 200);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 42);
    }
}

/// Every product's WebSocket API has the same driver.
#[tokio::test]
async fn a_futures_order_is_reported_accepted_without_a_readable_clock() {
    let clock = Arc::new(FailingClock::default());
    let (url, _received, release, peer) = peer(Arc::clone(&clock), |id| {
        let order = json!({"symbol": "BTCUSDT", "orderId": 7, "clientOrderId": "caller-order"});
        json_reply(id, 200, "result", &order)
    })
    .await;
    release.send(()).unwrap();
    let config = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&url)
        .unwrap()
        .clock(clock)
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap());
    let (client, mut events, driver) = usdm::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    let answer = client
        .new_order(
            &usdm::ws_requests::NewOrder::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .side("BUY")
                .type_value("MARKET")
                .quantity("0.125".parse().unwrap())
                .new_client_order_id(binance_client::ClientOrderId::new("caller-order").unwrap()),
            RequestId::new("order").unwrap(),
            deadline(),
        )
        .await
        .unwrap();
    assert_eq!(answer.data.order_id, 7);
    assert_eq!(answer.meta.status, 200);
    assert_eq!(answer.meta.rates.counters["x-mbx-used-weight-1m"], 42);
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    peer.await.unwrap();
}
