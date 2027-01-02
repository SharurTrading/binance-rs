// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A reply that cannot be fully decoded keeps its evidence: status, rates, caller order IDs,
//! any cooldown, and the field at fault with the type expected there, never its value.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    Credentials, Error, MalformedField, Outcome, RequestId, Response, ResponseMeta, Symbol,
    TransportFailure, WeightPools, spot, usdm,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use support::{FixedClock, HttpFixture, deadline};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use tokio_websockets::{Limits, Message, ServerBuilder};

const NOW_MILLIS: u64 = 1_700_000_001_000;
const SECRET: &str = "SECRET-WIRE-VALUE";

/// The `malformed` evidence as its two texts.
fn named(malformed: Option<Box<MalformedField>>) -> (String, String) {
    let malformed = *malformed.expect("the field at fault must be named");
    (malformed.field, malformed.expected)
}

fn at(field: &str, expected: &str) -> (String, String) {
    (field.to_owned(), expected.to_owned())
}

/// The evidence of a transport failure, which must never show the value received.
struct Evidence {
    ids: std::collections::BTreeMap<String, String>,
    outcome: Outcome,
    failure: Option<TransportFailure>,
    malformed: Option<Box<MalformedField>>,
    meta: Option<Box<ResponseMeta>>,
}
fn evidence<T: std::fmt::Debug>(result: Result<T, Error>) -> Evidence {
    let error = result.unwrap_err();
    assert!(!format!("{error} {error:?}").contains(SECRET), "{error:?}");
    let Error::Transport {
        client_order_ids,
        outcome,
        failure,
        malformed,
        meta,
        ..
    } = error
    else {
        panic!("transport evidence required: {error:?}")
    };
    Evidence {
        ids: client_order_ids,
        outcome,
        failure,
        malformed,
        meta,
    }
}

// --- SBE frames, by the pinned schema 3:6 ---

fn sbe_header(block: u16, template: u16) -> Vec<u8> {
    [block, template, 3, 6].map(u16::to_le_bytes).concat()
}

/// `WebSocketResponse` 50 stating one minute weight count, around `result` as it is given.
/// `stated` is the result's length prefix.
fn sbe_reply(id: &str, status: u16, stated: usize, result: &[u8]) -> Vec<u8> {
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
    b.extend(u32::try_from(stated).unwrap().to_le_bytes());
    b.extend(result);
    b
}

/// `ErrorResponse` 100 with retry timing, cut off inside its message text.
fn sbe_error_without_its_text(retry_after_micros: i64) -> Vec<u8> {
    let mut b = sbe_header(18, 100);
    b.extend((-1003_i16).to_le_bytes());
    b.extend(i64::MIN.to_le_bytes());
    b.extend(retry_after_micros.to_le_bytes());
    b.extend(300_u16.to_le_bytes());
    b.extend(SECRET.as_bytes());
    b
}

/// `NewOrderAckResponse` 300 whose 24-byte block stops after the order ID.
fn sbe_cut_ack() -> Vec<u8> {
    let mut b = sbe_header(24, 300);
    b.extend(7_i64.to_le_bytes());
    b
}

fn sbe_time() -> Vec<u8> {
    let mut b = sbe_header(8, 102);
    b.extend(1_790_471_000_123_456_i64.to_le_bytes());
    b
}

// --- a scripted WebSocket API peer ---

type Reply = Box<dyn Fn(&str) -> Message + Send>;

/// Answer one request with each reply sent in, once the reply is sent in. Any request
/// beyond those fails the peer, so a resent mutation or a send under a cooldown is seen.
async fn peer() -> (String, mpsc::UnboundedSender<Reply>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (replies, mut script) = mpsc::unbounded_channel::<Reply>();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        loop {
            let frame = ws.next().await.unwrap().unwrap();
            if frame.is_close() {
                ws.flush().await.unwrap();
                break;
            }
            let request: serde_json::Value = serde_json::from_slice(frame.as_payload()).unwrap();
            let reply = script.recv().await.expect("a request without a reply");
            ws.send(reply(request["id"].as_str().unwrap()))
                .await
                .unwrap();
        }
    });
    (url, replies, task)
}

fn spot_config(pools: &WeightPools) -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, pools)
        .unwrap()
        .clock(Arc::new(FixedClock(NOW_MILLIS)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
}

struct Session {
    client: spot::WsClient,
    events: spot::ApiEvents,
    driver: JoinHandle<Result<(), Error>>,
    replies: mpsc::UnboundedSender<Reply>,
    peer: JoinHandle<()>,
}
impl Session {
    async fn open(pools: &WeightPools, sbe: bool) -> Self {
        let (url, replies, peer) = peer().await;
        let config = spot_config(pools).websocket_url(&url).unwrap();
        let (client, mut events, driver) = if sbe {
            spot::WsClient::connect_sbe(config).await.unwrap()
        } else {
            spot::WsClient::connect(config).await.unwrap()
        };
        let driver = tokio::spawn(driver.run());
        let first = events.recv().await;
        assert!(matches!(first, Some(spot::ApiEvent::Established(_))));
        Self {
            client,
            events,
            driver,
            replies,
            peer,
        }
    }
    fn reply(&self, reply: impl Fn(&str) -> Message + Send + 'static) {
        assert!(self.replies.send(Box::new(reply)).is_ok());
    }
    async fn order(
        &self,
        id: &str,
    ) -> Result<Response<spot::ws_models::OrderPlaceResponse>, Error> {
        self.client
            .order_place(
                &spot::ws_requests::OrderPlace::new()
                    .symbol(Symbol::new("BTCUSDT").unwrap())
                    .side("BUY")
                    .type_value("MARKET")
                    .quantity("0.125".parse().unwrap())
                    .new_client_order_id(spot::ClientOrderId::new("caller-order").unwrap()),
                RequestId::new(id).unwrap(),
                deadline(),
            )
            .await
    }
    async fn time(&self, id: &str) -> Result<Response<spot::ws_models::TimeResponse>, Error> {
        self.client
            .time(
                &spot::ws_requests::Time::new(),
                RequestId::new(id).unwrap(),
                deadline(),
            )
            .await
    }
    /// Close, and require that nothing but the retirement was left to deliver.
    async fn finish(mut self) {
        self.client.close().await.unwrap();
        let last = self.events.recv().await;
        assert!(matches!(last, Some(spot::ApiEvent::Retired(_))), "{last:?}");
        self.driver.await.unwrap().unwrap();
        self.peer.await.unwrap();
    }
}

/// Whatever is wrong with the result, the envelope settles the request at once and the
/// socket stays usable.
#[tokio::test]
async fn an_sbe_envelope_settles_its_request_whatever_is_wrong_with_the_result() {
    let ack = sbe_cut_ack();
    let mut foreign = sbe_time();
    foreign[2..4].copy_from_slice(&999_u16.to_le_bytes());
    let mut older = sbe_time();
    older[6..8].copy_from_slice(&5_u16.to_le_bytes());
    let mut trailing = sbe_time();
    trailing.push(0);
    for (case, stated, result, field) in [
        (
            "cut inside the result",
            ack.len(),
            ack.clone(),
            "orderListId",
        ),
        ("cut short of its stated length", 400, ack, "(reply)"),
        ("an empty result", 0, Vec::new(), "(reply)"),
        ("an unknown template", foreign.len(), foreign, "(reply)"),
        ("an older schema", older.len(), older, "(reply)"),
        (
            "bytes after the result",
            trailing.len(),
            trailing,
            "(reply)",
        ),
    ] {
        let session = Session::open(&WeightPools::new(), true).await;
        session.reply(move |id| Message::binary(sbe_reply(id, 200, stated, &result)));
        let error = session.order("order").await;
        let evidence = evidence(error);
        assert_eq!(evidence.outcome, Outcome::Unknown, "{case}");
        assert_eq!(evidence.ids["newClientOrderId"], "caller-order", "{case}");
        assert_eq!(
            evidence.failure,
            Some(TransportFailure::BinaryDecodeFailed),
            "{case}"
        );
        let (at, expected) = named(evidence.malformed);
        assert_eq!(at, field, "{case}");
        assert!(!expected.is_empty(), "{case}");
        let meta = evidence.meta.expect("the envelope states a status");
        assert_eq!(meta.status, 200, "{case}");
        assert_eq!(meta.client_order_ids, evidence.ids, "{case}");
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 42, "{case}");
        assert_eq!(meta.rates.stated_weight_per_minute, Some(6000), "{case}");

        let time = sbe_time();
        session.reply(move |id| Message::binary(sbe_reply(id, 200, time.len(), &time)));
        let time = session.time("time").await.unwrap();
        assert_eq!(time.data.server_time, Some(1_790_471_000_123_456), "{case}");
        session.finish().await;
    }
}

/// A frame that ends right after its request ID still states everything the envelope does.
#[tokio::test]
async fn an_sbe_reply_cut_before_its_result_length_settles_its_request() {
    let session = Session::open(&WeightPools::new(), true).await;
    session.reply(|id| {
        let mut frame = sbe_reply(id, 200, 0, &[]);
        frame.truncate(frame.len() - 4);
        Message::binary(frame)
    });
    let evidence = evidence(session.order("order").await);
    assert_eq!(evidence.outcome, Outcome::Unknown);
    assert_eq!(evidence.failure, Some(TransportFailure::BinaryDecodeFailed));
    assert_eq!(evidence.meta.unwrap().status, 200);
    session.finish().await;
}

/// A status that refuses on rate holds the whole pool before the caller learns of it, with
/// the venue's own timing when that part of the reply decodes and with none invented when
/// it does not.
#[tokio::test]
async fn an_sbe_cooldown_applies_to_every_client_of_the_pool_when_the_body_is_damaged() {
    let held = Duration::from_secs(30);
    let until = i64::try_from((NOW_MILLIS + 30_000) * 1000).unwrap();
    let timed = sbe_error_without_its_text(until);
    for (status, result, cooldown) in [
        (418, timed.clone(), Some(held)),
        (429, timed.clone(), Some(held)),
        // The cut takes the retry timing with it.
        (418, timed[..12].to_vec(), None),
        (429, timed[..12].to_vec(), None),
        (418, Vec::new(), None),
        (429, Vec::new(), None),
    ] {
        let case = format!("{status} with {} bytes", result.len());
        let pools = WeightPools::new();
        let session = Session::open(&pools, true).await;
        // The other client has the same pool, and its host accepts no connection.
        let other =
            spot::RestClient::new(spot_config(&pools).rest_url("http://127.0.0.1:1").unwrap())
                .unwrap();
        session.reply(move |id| Message::binary(sbe_reply(id, status, 200, &result)));
        let evidence = evidence(session.order("order").await);
        // No documented refusal of this order was read.
        assert_eq!(evidence.outcome, Outcome::Unknown, "{case}");
        assert_eq!(
            evidence.failure,
            Some(TransportFailure::BinaryDecodeFailed),
            "{case}"
        );
        let meta = evidence.meta.unwrap();
        assert_eq!(meta.status, status, "{case}");
        assert_eq!(meta.rates.retry_after, cooldown, "{case}");

        let elsewhere = other
            .time(&spot::rest_requests::Time::new(), deadline())
            .await
            .map(|_| ());
        let here = session.time("held").await.map(|_| ());
        for refused in [elsewhere, here] {
            match (refused, cooldown) {
                (Err(Error::Admission { retry_after }), Some(held)) => {
                    assert_eq!(retry_after, held, "{case}");
                }
                (Err(Error::CooldownTimingUnknown), None) => {}
                (other, _) => panic!("{case}: {other:?}"),
            }
        }
        session.finish().await;
    }
}

/// A 418 that matches no request is a record loss, and it holds the pool all the same.
#[tokio::test]
async fn an_unmatched_ban_holds_the_pool_whether_or_not_its_body_decodes() {
    for sbe in [true, false] {
        let pools = WeightPools::new();
        let mut session = Session::open(&pools, sbe).await;
        session.reply(move |_| {
            if sbe {
                Message::binary(sbe_reply("another-request", 418, 200, &[]))
            } else {
                Message::text(
                    json!({"id": null, "status": 418, "error": {"code": -1003, "msg": "banned"}})
                        .to_string(),
                )
            }
        });
        let client = session.client.clone();
        let pending = tokio::spawn(async move {
            client
                .time(
                    &spot::ws_requests::Time::new(),
                    RequestId::new("unanswered").unwrap(),
                    deadline(),
                )
                .await
        });
        let event = session.events.recv().await.unwrap();
        match event {
            spot::ApiEvent::RecordLoss {
                error: Error::BinaryDecode { malformed, .. },
                ..
            } if sbe => assert_eq!(named(malformed).0, "(reply)"),
            spot::ApiEvent::Unknown { .. } if !sbe => {}
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            session.time("held").await,
            Err(Error::CooldownTimingUnknown)
        ));
        pending.abort();
        session.finish().await;
    }
}

/// What happens to an SBE frame on its way.
type Damage = fn(&mut Vec<u8>);

/// The status stands ahead of the rate limits and the ID, so a refusal holds the pool when
/// either of those is damaged, and so it does when the flag before the status is damaged too.
/// The reply names no request, and is a record loss as well.
#[tokio::test]
async fn an_sbe_refusal_holds_the_pool_when_the_rest_of_its_envelope_is_damaged() {
    // Header 8, block 3, group header 4, one entry of 19, then the ID behind its length.
    let damages: [(&str, Damage); 5] = [
        ("id", |frame| frame.truncate(40)),
        ("rateLimits", |frame| frame.truncate(12)),
        ("rateLimits", |frame| frame.truncate(20)),
        ("rateLimits[0].count", |frame| {
            frame[26..34].copy_from_slice(&i64::MIN.to_le_bytes());
        }),
        ("sbeSchemaIdVersionDeprecated", |frame| {
            frame[8] = 2;
            frame.truncate(40);
        }),
    ];
    for (status, held) in [(418, true), (429, true), (503, false)] {
        for (field, damage) in damages {
            let case = format!("{status} with a damaged {field}");
            let pools = WeightPools::new();
            let mut session = Session::open(&pools, true).await;
            session.reply(move |id| {
                let mut frame = sbe_reply(id, status, 0, &[]);
                damage(&mut frame);
                Message::binary(frame)
            });
            let client = session.client.clone();
            let pending = tokio::spawn(async move {
                let id = RequestId::new("unanswered").unwrap();
                let request = spot::ws_requests::Time::new();
                client.time(&request, id, deadline()).await
            });
            let Some(spot::ApiEvent::RecordLoss {
                error: Error::BinaryDecode { malformed, .. },
                ..
            }) = session.events.recv().await
            else {
                panic!("{case}: a record loss is required")
            };
            assert_eq!(named(malformed).0, field, "{case}");

            // The other client has the same pool, and its host accepts no connection.
            let config = spot_config(&pools).rest_url("http://127.0.0.1:1").unwrap();
            let other = spot::RestClient::new(config).unwrap();
            let request = spot::rest_requests::Time::new();
            let elsewhere = other.time(&request, deadline()).await.map(|_| ());
            assert_eq!(
                matches!(elsewhere, Err(Error::CooldownTimingUnknown)),
                held,
                "{case}: {elsewhere:?}"
            );
            pending.abort();
            session.finish().await;
        }
    }
}

/// The deprecation flag is the only part of a reply ahead of its status. An unreadable one
/// hides neither the status nor the request that the reply answers.
#[tokio::test]
async fn an_sbe_reply_with_an_unreadable_deprecation_flag_settles_its_request() {
    for flag in [2, u8::MAX] {
        let session = Session::open(&WeightPools::new(), true).await;
        session.reply(move |id| {
            let time = sbe_time();
            let mut frame = sbe_reply(id, 200, time.len(), &time);
            frame[8] = flag;
            Message::binary(frame)
        });
        let evidence = evidence(session.order("order").await);
        assert_eq!(evidence.outcome, Outcome::Unknown);
        assert_eq!(evidence.failure, Some(TransportFailure::BinaryDecodeFailed));
        assert_eq!(
            named(evidence.malformed),
            at("sbeSchemaIdVersionDeprecated", "a boolean")
        );
        let meta = evidence.meta.unwrap();
        assert_eq!(meta.status, 200);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 42);
        session.finish().await;
    }
}

/// `ErrorResponse` 100 with nothing missing and no timing.
fn sbe_error(code: i16) -> Vec<u8> {
    let mut b = sbe_header(18, 100);
    b.extend(code.to_le_bytes());
    b.extend(i64::MIN.to_le_bytes());
    b.extend(i64::MIN.to_le_bytes());
    b.extend(6_u16.to_le_bytes());
    b.extend(b"denied");
    b.extend(0_u32.to_le_bytes());
    b
}

/// Binance reports a revoked API key under a null request ID, which SBE sends as an empty
/// text. It ends the session as it does in JSON, also when only its code can be read.
#[tokio::test]
async fn an_sbe_reply_that_revokes_the_session_ends_it() {
    type Frame = fn() -> Vec<u8>;
    let refused = |status, code| {
        let error = sbe_error(code);
        sbe_reply("", status, error.len(), &error)
    };
    let revoked: [(&str, bool, Frame); 3] = [
        ("whole", false, || {
            let error = sbe_error(-2015);
            sbe_reply("", 401, error.len(), &error)
        }),
        ("cut inside the message text", true, || {
            let error = sbe_error(-2015);
            sbe_reply("", 401, error.len(), &error[..30])
        }),
        // An empty first text with unread bytes at the end is refused in a newer version.
        ("newer version with appended data", true, || {
            let error = sbe_error(-2015);
            let mut frame = sbe_reply("", 401, error.len(), &error);
            frame[6..8].copy_from_slice(&7_u16.to_le_bytes());
            frame.extend([0; 4]);
            frame
        }),
    ];
    for (case, lost, frame) in revoked {
        let mut session = Session::open(&WeightPools::new(), true).await;
        session.reply(move |_| Message::binary(frame()));
        let evidence = evidence(session.order("order").await);
        assert_eq!(evidence.outcome, Outcome::Unknown, "{case}");
        assert_eq!(evidence.ids["newClientOrderId"], "caller-order", "{case}");
        if lost {
            let loss = session.events.recv().await;
            assert!(
                matches!(loss, Some(spot::ApiEvent::RecordLoss { .. })),
                "{case}: {loss:?}"
            );
        }
        let gap = session.events.recv().await;
        assert!(
            matches!(
                gap,
                Some(spot::ApiEvent::Gap {
                    error: Error::Gap("WebSocket authentication revoked"),
                    ..
                })
            ),
            "{case}: {gap:?}"
        );
        let last = session.events.recv().await;
        assert!(matches!(last, Some(spot::ApiEvent::Retired(_))), "{case}");
        session.driver.await.unwrap().unwrap();
        session.peer.await.unwrap();
    }

    // Another refusal without an ID leaves the session open, and its ID reads as in JSON.
    for (status, code) in [(401, -1022), (400, -2015)] {
        let frame = refused(status, code);
        let mut session = Session::open(&WeightPools::new(), true).await;
        session.reply(move |_| Message::binary(frame.clone()));
        let client = session.client.clone();
        let pending = tokio::spawn(async move {
            let id = RequestId::new("unanswered").unwrap();
            let request = spot::ws_requests::Time::new();
            client.time(&request, id, deadline()).await
        });
        let Some(spot::ApiEvent::Unknown { payload, .. }) = session.events.recv().await else {
            panic!("the refusal must be delivered")
        };
        assert_eq!(payload.as_value()["id"], serde_json::Value::Null);
        pending.abort();
        session.finish().await;
    }
}

/// Only a reply without a request ID reports a revoked key. The same status and code under the
/// ID of a sent request refuse that request alone, and the session goes on.
#[tokio::test]
async fn a_refused_key_under_the_id_of_a_request_answers_that_request_alone() {
    for sbe in [true, false] {
        let session = Session::open(&WeightPools::new(), sbe).await;
        session.reply(move |id| {
            if sbe {
                let error = sbe_error(-2015);
                Message::binary(sbe_reply(id, 401, error.len(), &error))
            } else {
                let error = json!({"code": -2015, "msg": "denied"});
                Message::text(json!({"id": id, "status": 401, "error": error}).to_string())
            }
        });
        let refused = session.order("order").await.unwrap_err();
        let Error::Venue(refused) = refused else {
            panic!("the refusal must answer its request: {refused:?}")
        };
        assert_eq!((refused.status, refused.code), (401, Some(-2015)));
        assert_eq!(refused.client_order_ids["newClientOrderId"], "caller-order");

        session.reply(move |id| {
            if sbe {
                let time = sbe_time();
                Message::binary(sbe_reply(id, 200, time.len(), &time))
            } else {
                let time = json!({"serverTime": 1_790_471_000_123_456_i64});
                Message::text(json!({"id": id, "status": 200, "result": time}).to_string())
            }
        });
        let time = session.time("time").await.unwrap();
        assert_eq!(time.data.server_time, Some(1_790_471_000_123_456));
        session.finish().await;
    }

    // The same holds when the SBE refusal is damaged after its code.
    let session = Session::open(&WeightPools::new(), true).await;
    session.reply(|id| {
        let error = sbe_error(-2015);
        Message::binary(sbe_reply(id, 401, error.len(), &error[..30]))
    });
    let refused = evidence(session.order("order").await);
    assert_eq!(refused.outcome, Outcome::Unknown);
    assert_eq!(refused.meta.unwrap().status, 401);
    session.finish().await;
}

/// An answer after the caller stopped waiting carries the same evidence.
#[tokio::test]
async fn a_late_reply_that_does_not_decode_names_its_field() {
    for sbe in [true, false] {
        let mut session = Session::open(&WeightPools::new(), sbe).await;
        let client = session.client.clone();
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let call = tokio::spawn(async move {
            client
                .order_place(
                    &spot::ws_requests::OrderPlace::new()
                        .symbol(Symbol::new("BTCUSDT").unwrap())
                        .side("BUY")
                        .type_value("MARKET")
                        .quantity("0.125".parse().unwrap())
                        .new_client_order_id(spot::ClientOrderId::new("caller-order").unwrap()),
                    RequestId::new("late").unwrap(),
                    tokio::time::Instant::now() + Duration::from_millis(50),
                )
                .await
        });
        let early = evidence(call.await.unwrap());
        assert_eq!((early.outcome, early.failure), (Outcome::Unknown, None));
        assert_eq!(early.malformed, None);
        release.send(()).unwrap();
        session.reply(move |id| {
            gate.try_recv().unwrap();
            if sbe {
                let ack = sbe_cut_ack();
                Message::binary(sbe_reply(id, 200, ack.len(), &ack))
            } else {
                let fills = json!([{"price": "1"}, {"price": SECRET}]);
                let result = json!({"orderId": 7, "clientOrderId": "caller-order", "symbol": "BTCUSDT", "transactTime": 1, "fills": fills});
                Message::text(json!({"id": id, "status": 200, "result": result}).to_string())
            }
        });
        let Some(spot::ApiEvent::LateResponse { id, result, .. }) = session.events.recv().await
        else {
            panic!("the late answer must keep its request")
        };
        assert_eq!(id.as_str(), "late");
        let late = evidence(result);
        assert_eq!(late.outcome, Outcome::Unknown);
        assert_eq!(late.ids["newClientOrderId"], "caller-order");
        assert_eq!(late.meta.unwrap().status, 200);
        if sbe {
            assert_eq!(late.failure, Some(TransportFailure::BinaryDecodeFailed));
            assert_eq!(named(late.malformed), at("orderListId", "a 64-bit integer"));
        } else {
            assert_eq!(late.failure, Some(TransportFailure::ResponseDecodeFailed));
            assert_eq!(
                named(late.malformed),
                at("fills[1].price", "an exact decimal")
            );
        }
        session.finish().await;
    }
}

#[tokio::test]
async fn a_websocket_reply_that_does_not_fit_its_model_names_its_field() {
    let session = Session::open(&WeightPools::new(), false).await;
    session.reply(|id| {
        let fills = json!([{"price": SECRET}]);
        let result = json!({"orderId": 7, "clientOrderId": "caller-order", "symbol": "BTCUSDT", "transactTime": 1, "fills": fills});
        Message::text(json!({"id": id, "status": 200, "result": result}).to_string())
    });
    let spot_reply = evidence(session.order("order").await);
    assert_eq!(spot_reply.outcome, Outcome::Unknown);
    assert_eq!(
        spot_reply.failure,
        Some(TransportFailure::ResponseDecodeFailed)
    );
    assert_eq!(
        named(spot_reply.malformed),
        at("fills[0].price", "an exact decimal")
    );
    // A cancel answers with one of two models. The field at fault is named within either.
    let list = json!({"orderListId": 1, "orders": [], "orderReports": [{"orderId": SECRET}]});
    for (result, field, expected) in [
        (json!({"orderId": SECRET}), "orderId", "i64"),
        (json!({"price": SECRET}), "price", "an exact decimal"),
        (list, "orderReports[0].orderId", "i64"),
    ] {
        session.reply(move |id| {
            Message::text(json!({"id": id, "status": 200, "result": result}).to_string())
        });
        let request = spot::ws_requests::OrderCancel::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .order_id(7);
        let id = RequestId::new(field).unwrap();
        let cancel = evidence(session.client.order_cancel(&request, id, deadline()).await);
        assert_eq!(cancel.outcome, Outcome::Unknown);
        assert_eq!(named(cancel.malformed), at(field, expected));
    }
    session.finish().await;

    let (url, replies, peer) = peer().await;
    let config = support::config().websocket_url(&url).unwrap();
    let (client, mut events, driver) = usdm::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    events.recv().await.unwrap();
    let reply: Reply = Box::new(|id| {
        Message::text(json!({"id": id, "status": 200, "result": {"orderId": SECRET}}).to_string())
    });
    assert!(replies.send(reply).is_ok());
    let request = usdm::ws_requests::QueryOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .order_id(7);
    let futures_reply = evidence(
        client
            .query_order(&request, RequestId::new("query").unwrap(), deadline())
            .await,
    );
    assert_eq!(futures_reply.outcome, Outcome::ReadFailed);
    assert_eq!(named(futures_reply.malformed).0, "orderId");
    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    peer.await.unwrap();
}

/// The reply names its request and nothing that says how it went. The generation ends, and
/// the caller learns why. Retry timing holds the pool even beside an unusable status.
#[tokio::test]
async fn a_reply_without_a_status_or_a_result_says_which_it_lacks() {
    let refused = json!({"code": -1003, "msg": SECRET, "retryAfter": NOW_MILLIS + 30_000});
    let untimed = json!({"code": -1003, "msg": SECRET, "retryAfter": SECRET});
    for (reply, field, status) in [
        (json!({"status": SECRET, "error": refused}), "status", None),
        (json!({"error": refused}), "status", None),
        (json!({"error": untimed}), "status", None),
        (json!({"status": 200}), "(reply)", Some(200)),
    ] {
        let pools = WeightPools::new();
        let mut session = Session::open(&pools, false).await;
        let frame = reply.clone();
        session.reply(move |id| {
            let mut frame = frame.clone();
            frame["id"] = json!(id);
            Message::text(frame.to_string())
        });
        let evidence = evidence(session.order("order").await);
        assert_eq!(evidence.outcome, Outcome::Unknown, "{reply}");
        assert_eq!(evidence.ids["newClientOrderId"], "caller-order", "{reply}");
        assert_eq!(
            evidence.failure,
            Some(TransportFailure::ResponseDecodeFailed),
            "{reply}"
        );
        let expected = match field {
            "status" => "an HTTP status code",
            _ => "a result or an error",
        };
        assert_eq!(named(evidence.malformed), at(field, expected), "{reply}");
        // No status is made up for a reply that states none.
        assert_eq!(evidence.meta.map(|meta| meta.status), status, "{reply}");
        if status.is_none() {
            let config = spot_config(&pools).rest_url("http://127.0.0.1:1").unwrap();
            let other = spot::RestClient::new(config).unwrap();
            let request = spot::rest_requests::Time::new();
            let held = other.time(&request, deadline()).await.map(|_| ());
            match held {
                Err(Error::Admission { retry_after }) if reply["error"] == refused => {
                    assert_eq!(retry_after, Duration::from_secs(30), "{reply}");
                }
                // The timing that the venue sent cannot be used.
                Err(Error::CooldownTimingUnknown) if reply["error"] == untimed => {}
                other => panic!("{reply}: {other:?}"),
            }
        }
        let whole = session.events.recv().await;
        assert!(
            matches!(whole, Some(spot::ApiEvent::Unknown { .. })),
            "{whole:?}"
        );
        let gap = session.events.recv().await;
        assert!(matches!(gap, Some(spot::ApiEvent::Gap { .. })), "{gap:?}");
        session.peer.abort();
    }
}

#[tokio::test]
async fn a_rest_reply_that_does_not_decode_names_its_field() {
    let order = || {
        spot::rest_requests::NewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity("0.125".parse().unwrap())
            .new_client_order_id(spot::ClientOrderId::new("caller-order").unwrap())
    };
    let cut = format!("{{\"orderId\":7,\"{SECRET}\":\"{SECRET}");
    let wrong = json!({"orderId": 7, "clientOrderId": "caller-order", "symbol": "BTCUSDT", "transactTime": 1,
        "fills": [{"price": "1"}, {"price": SECRET}]})
    .to_string();
    for (body, failure, malformed) in [
        (
            cut,
            TransportFailure::JsonDecodeFailed,
            at("(reply)", "complete JSON"),
        ),
        (
            wrong,
            TransportFailure::ResponseDecodeFailed,
            at("fills[1].price", "an exact decimal"),
        ),
        (
            format!("\"{SECRET}\""),
            TransportFailure::ResponseDecodeFailed,
            at("(reply)", "struct NewOrderResponse"),
        ),
    ] {
        let fixture = HttpFixture::new(200, "", &body, None, false).await;
        let config = spot_config(&WeightPools::new())
            .rest_url(&fixture.url)
            .unwrap();
        let client = spot::RestClient::new(config).unwrap();
        let evidence = evidence(client.new_order(&order(), deadline()).await);
        assert_eq!(evidence.outcome, Outcome::Unknown);
        assert_eq!(evidence.ids["newClientOrderId"], "caller-order");
        assert_eq!(evidence.failure, Some(failure));
        assert_eq!(named(evidence.malformed), malformed);
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }
    let body = json!({"orderId": SECRET}).to_string();
    let fixture = HttpFixture::new(200, "", &body, None, false).await;
    let config = spot_config(&WeightPools::new())
        .rest_url(&fixture.url)
        .unwrap();
    let client = spot::RestClient::new(config).unwrap();
    let cancel = spot::rest_requests::DeleteOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .order_id(7);
    let evidence_of_cancel = evidence(client.delete_order(&cancel, deadline()).await);
    assert_eq!(evidence_of_cancel.outcome, Outcome::Unknown);
    assert_eq!(named(evidence_of_cancel.malformed), at("orderId", "i64"));
    fixture.finish().await;
    // The same over SBE, where every byte of this frame is text as well.
    let body = String::from_utf8(sbe_cut_ack()).unwrap();
    let headers = "Content-Type: application/sbe\r\n";
    let fixture = HttpFixture::new(200, headers, &body, None, false).await;
    let config = spot_config(&WeightPools::new())
        .rest_url(&fixture.url)
        .unwrap();
    let client = spot::RestClient::new_sbe(config).unwrap();
    let evidence = evidence(client.new_order(&order(), deadline()).await);
    assert_eq!(evidence.outcome, Outcome::Unknown);
    assert_eq!(evidence.failure, Some(TransportFailure::BinaryDecodeFailed));
    assert_eq!(
        named(evidence.malformed),
        at("orderListId", "a 64-bit integer")
    );
    fixture.finish().await;
}

/// The public decoder names the field of a damaged message, of a message inside another one,
/// and of a whole message that the caller's model refuses.
#[test]
fn the_public_sbe_decoder_names_the_field_at_fault() {
    fn refused<T: serde::de::DeserializeOwned + std::fmt::Debug>(
        bytes: &[u8],
    ) -> (&'static str, Option<u16>, (String, String)) {
        match spot::sbe::decode_api::<T>(bytes) {
            Err(Error::BinaryDecode {
                reason,
                template_id,
                malformed,
                ..
            }) => (reason, template_id, named(malformed)),
            other => panic!("{other:?}"),
        }
    }
    type Any = serde_json::Value;
    // Depth 200: one bid whose quantity is null.
    let mut depth = sbe_header(10, 200);
    depth.extend(42_i64.to_le_bytes());
    depth.extend([(-8_i8).cast_unsigned(), (-3_i8).cast_unsigned()]);
    depth.extend(16_u16.to_le_bytes());
    depth.extend(1_u32.to_le_bytes());
    depth.extend([1, i64::MIN].map(i64::to_le_bytes).concat());
    let (reason, template, at_field) = refused::<Any>(&depth);
    assert_eq!(reason, "null required binary field");
    assert_eq!(template, Some(200));
    assert!(at_field.0.starts_with("bids[0]"), "{at_field:?}");
    assert_eq!(at_field.1, "an exact decimal");

    // An error whose data is a cancel-replace with a cut leg.
    let leg = sbe_cut_ack();
    let mut data = sbe_header(2, 307);
    data.extend([0, 1]);
    data.extend(u16::try_from(leg.len()).unwrap().to_le_bytes());
    data.extend(&leg);
    let mut error = sbe_header(18, 100);
    error.extend((-2022_i16).to_le_bytes());
    error.extend([i64::MIN; 2].map(i64::to_le_bytes).concat());
    error.extend(0_u16.to_le_bytes());
    error.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    error.extend(&data);
    let (_, template, field) = refused::<Any>(&error);
    assert_eq!(template, Some(300));
    assert_eq!(
        field,
        at("data.cancelResponse.orderListId", "a 64-bit integer")
    );

    let (reason, template, field) = refused::<Vec<Any>>(&sbe_time());
    assert_eq!(reason, "native API model mismatch");
    assert_eq!(template, Some(102));
    assert_eq!(field, at("(reply)", "a sequence"));
    let (_, _, field) = refused::<std::collections::BTreeMap<String, bool>>(&sbe_time());
    assert_eq!(field, at("*", "a boolean"));

    for cut in 0..8 {
        let (_, _, field) = refused::<Any>(&sbe_time()[..cut]);
        assert_eq!(field, at("(reply)", "a message header"), "{cut}");
    }
}

/// Wherever a documented message is cut, the refusal names a member of that message.
#[test]
fn every_cut_of_every_api_message_names_where_it_ends() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let mut named_members = 0;
    for case in corpus["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        if !id.starts_with("api_") {
            continue;
        }
        let hex = case["hex"].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        for cut in 0..bytes.len() {
            let Err(Error::BinaryDecode { malformed, .. }) =
                spot::sbe::decode_api::<serde_json::Value>(&bytes[..cut])
            else {
                panic!("{id} cut at {cut} must be refused")
            };
            let (field, expected) = named(malformed);
            assert!(!expected.is_empty(), "{id} cut at {cut}");
            assert_ne!(expected, "the type its schema states", "{id} {field}");
            let known = |c: char| c.is_ascii_alphanumeric() || "._[]".contains(c);
            assert!(
                field == "(reply)" || field.chars().all(known),
                "{id} cut at {cut}: {field}"
            );
            named_members += usize::from(field != "(reply)");
        }
    }
    assert!(named_members > 1000, "{named_members}");
}
