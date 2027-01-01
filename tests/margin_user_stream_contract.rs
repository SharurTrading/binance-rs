// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The Margin v2 listen key and user-data stream, against loopback fixtures.
//!
//! Sources, checked 2026-12-22:
//! <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/user-data-stream>
//! <https://developers.binance.com/en/docs/products/margin-trading/change-log>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    BudgetLimits, Budgets, Clock, Credentials, Error, Outcome, SensitiveString, WeightPools, margin,
};
use futures_util::{SinkExt, StreamExt};
use margin::event_payloads::UserPayload;
use margin::rest_requests::{
    CloseUserDataStreamV2, KeepaliveUserDataStreamV2, StartUserDataStreamV2,
};
use margin::{EventAccount, KeyEnd, KeyValidity, UserDataEvent, UserDataListenKey};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use support::HttpFixture;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};
use tokio_websockets::{Limits, Message, ServerBuilder, WebSocketStream};

const HOUR: Duration = Duration::from_hours(1);
const MINUTE: Duration = Duration::from_mins(1);

/// A monotonic reading and a wall reading, which starts on a five-minute boundary.
struct ManualClock(watch::Sender<Instant>, AtomicU64);
impl ManualClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(
            watch::Sender::new(Instant::now()),
            AtomicU64::new(1_798_000_200_000),
        ))
    }
    fn advance(&self, duration: Duration) {
        self.sleep(duration);
        self.0.send_modify(|time| *time += duration);
    }
    /// Suspend the machine: only wall time passes.
    fn sleep(&self, duration: Duration) {
        self.1.fetch_add(
            u64::try_from(duration.as_millis()).unwrap(),
            Ordering::SeqCst,
        );
    }
    fn deadline(&self) -> Instant {
        self.monotonic_now() + 5 * MINUTE
    }
}
impl Clock for ManualClock {
    fn now_millis(&self) -> Result<u64, Error> {
        Ok(self.1.load(Ordering::SeqCst))
    }
    fn monotonic_now(&self) -> Instant {
        *self.0.borrow()
    }
    fn wait_until(&self, deadline: Instant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let mut time = self.0.subscribe();
        Box::pin(async move {
            let _ = time.wait_for(|now| *now >= deadline).await;
        })
    }
}

fn rest_with(clock: &Arc<ManualClock>, url: &str, budgets: Budgets) -> margin::RestClient {
    margin::RestClient::new(
        margin::Config::with_pools(&WeightPools::new())
            .unwrap()
            .budgets(budgets)
            .clock(clock.clone())
            .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
            .timeout(10 * MINUTE)
            .unwrap()
            .rest_url(url)
            .unwrap(),
    )
    .unwrap()
}
fn rest(clock: &Arc<ManualClock>, url: &str) -> margin::RestClient {
    rest_with(clock, url, Budgets::new(BudgetLimits::spot()).unwrap())
}
async fn renew(clock: &Arc<ManualClock>) -> margin::ListenKeyRenewal {
    let fixture = HttpFixture::new(200, "", "", None, false).await;
    let renewal = rest(clock, &fixture.url)
        .keepalive_user_data_stream_v2(&KeepaliveUserDataStreamV2::new(), clock.deadline())
        .await
        .unwrap()
        .data;
    fixture.finish().await;
    renewal
}

mod listen_key {
    use super::*;

    #[tokio::test]
    async fn each_operation_sends_one_api_key_only_request_without_parameters() {
        let clock = ManualClock::new();
        for (method, body) in [
            ("POST", r#"{"listenKey":"synthetic-listen-key"}"#),
            ("PUT", ""),
            ("DELETE", ""),
        ] {
            let mut fixture = HttpFixture::new(200, "", body, None, false).await;
            let client = rest(&clock, &fixture.url);
            match method {
                "POST" => {
                    let key = client
                        .start_user_data_stream_v2(&StartUserDataStreamV2::new(), clock.deadline())
                        .await
                        .unwrap()
                        .data;
                    assert_eq!(key.secret().as_str(), "synthetic-listen-key");
                }
                "PUT" => {
                    client
                        .keepalive_user_data_stream_v2(
                            &KeepaliveUserDataStreamV2::new(),
                            clock.deadline(),
                        )
                        .await
                        .unwrap();
                }
                _ => {
                    client
                        .close_user_data_stream_v2(&CloseUserDataStreamV2::new(), clock.deadline())
                        .await
                        .unwrap();
                }
            }
            let request = fixture.requests.recv().await.unwrap();
            let (head, sent_body) = request.split_once("\r\n\r\n").unwrap();
            assert_eq!(
                head.lines().next().unwrap(),
                format!("{method} /sapi/v2/margin/listen-key HTTP/1.1")
            );
            assert!(
                head.to_lowercase()
                    .contains("\r\nx-mbx-apikey: synthetic-key\r\n")
            );
            assert_eq!(sent_body, "");
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
    }

    #[tokio::test]
    async fn missing_credentials_refuse_before_any_connection() {
        let clock = ManualClock::new();
        let fixture = HttpFixture::new(200, "", "", None, false).await;
        let client = margin::RestClient::new(
            margin::Config::with_pools(&WeightPools::new())
                .unwrap()
                .clock(clock.clone())
                .rest_url(&fixture.url)
                .unwrap(),
        )
        .unwrap();
        let error = client
            .start_user_data_stream_v2(&StartUserDataStreamV2::new(), clock.deadline())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::CredentialsRequired));
        assert_eq!(fixture.connections_accepted(), 0);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn each_operation_costs_one_of_the_ip_limit_shared_by_all_accounts() {
        let clock = ManualClock::new();
        // The venue reports 11,999 of the documented 12,000 used, so one unit remains.
        let fixture = HttpFixture::new(
            200,
            "X-SAPI-USED-IP-WEIGHT-1M: 11999\r\n",
            r#"{"listenKey":"synthetic-listen-key"}"#,
            None,
            false,
        )
        .await;
        for operation in ["POST", "PUT", "DELETE"] {
            let budgets = Budgets::new(BudgetLimits::spot()).unwrap();
            let first = rest_with(&clock, &fixture.url, budgets.clone());
            let other_account = rest_with(&clock, &fixture.url, budgets.for_account());
            let call = async |client: &margin::RestClient| {
                let deadline = clock.deadline();
                match operation {
                    "POST" => client
                        .start_user_data_stream_v2(&StartUserDataStreamV2::new(), deadline)
                        .await
                        .map(drop),
                    "PUT" => client
                        .keepalive_user_data_stream_v2(&KeepaliveUserDataStreamV2::new(), deadline)
                        .await
                        .map(drop),
                    _ => client
                        .close_user_data_stream_v2(&CloseUserDataStreamV2::new(), deadline)
                        .await
                        .map(drop),
                }
            };
            call(&first).await.unwrap();
            call(&other_account).await.unwrap();
            assert!(
                matches!(call(&first).await, Err(Error::Admission { .. })),
                "{operation}"
            );
        }
        assert_eq!(fixture.connections_accepted(), 6);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn an_issued_key_that_cannot_be_used_is_an_unknown_outcome_without_retry() {
        let clock = ManualClock::new();
        for body in [
            "{}",
            r#"{"listenKey":""}"#,
            r#"{"listenKey":".."}"#,
            r#"{"listenKey":"two words"}"#,
        ] {
            let fixture = HttpFixture::new(200, "", body, None, false).await;
            let error = rest(&clock, &fixture.url)
                .start_user_data_stream_v2(&StartUserDataStreamV2::new(), clock.deadline())
                .await
                .unwrap_err();
            assert_eq!(error.outcome(), Some(Outcome::Unknown), "{body}");
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
    }

    #[tokio::test]
    async fn only_a_documented_refusal_rejects_a_renewal() {
        let clock = ManualClock::new();
        for (status, body, length, outcome) in [
            (400, r#"{"code":-1125,"msg":"m"}"#, None, Outcome::Rejected),
            (400, r#"{"code":-3038,"msg":"m"}"#, None, Outcome::Rejected),
            (400, r#"{"code":-9999,"msg":"m"}"#, None, Outcome::Unknown),
            (503, r#"{"code":-1125,"msg":"m"}"#, None, Outcome::Unknown),
            (200, "{", Some(100), Outcome::Unknown),
        ] {
            let fixture = HttpFixture::new(status, "", body, length, false).await;
            let error = rest(&clock, &fixture.url)
                .keepalive_user_data_stream_v2(&KeepaliveUserDataStreamV2::new(), clock.deadline())
                .await
                .unwrap_err();
            assert_eq!(error.outcome(), Some(outcome), "{status} {body}");
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
    }

    /// Answer one renewal only when told to.
    async fn delayed_venue() -> (String, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sent, received) = oneshot::channel();
        let (answer, permit) = oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            assert!(stream.read(&mut buffer).await.unwrap() > 0);
            sent.send(()).unwrap();
            if permit.await.is_ok() {
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .await;
            }
        });
        (url, received, answer)
    }

    #[tokio::test]
    async fn a_delayed_renewal_reply_counts_its_hour_from_the_request() {
        let clock = ManualClock::new();
        let start = clock.monotonic_now();
        let (url, received, answer) = delayed_venue().await;
        let client = rest(&clock, &url);
        let request = KeepaliveUserDataStreamV2::new();
        let call = client.keepalive_user_data_stream_v2(&request, clock.deadline());
        tokio::pin!(call);
        tokio::select! {
            result = &mut call => panic!("answered early: {result:?}"),
            sent = received => sent.unwrap(),
        }
        clock.advance(4 * MINUTE);
        answer.send(()).unwrap();
        let renewal = call.await.unwrap().data;
        assert_eq!(renewal.requested_at(), start);
        assert_eq!(renewal.valid_until().instant(), start + HOUR);
        assert_eq!(renewal.valid_until().unix_millis(), 1_798_003_800_000);
    }

    #[tokio::test]
    async fn a_renewal_reply_past_its_deadline_is_unknown_and_never_retried() {
        let clock = ManualClock::new();
        let mut fixture = HttpFixture::hold_headers().await;
        let client = rest(&clock, &fixture.url);
        let request = KeepaliveUserDataStreamV2::new();
        let call = client.keepalive_user_data_stream_v2(&request, clock.deadline());
        tokio::pin!(call);
        tokio::select! {
            result = &mut call => panic!("answered early: {result:?}"),
            sent = fixture.requests.recv() => assert!(sent.is_some()),
        }
        clock.advance(5 * MINUTE);
        assert_eq!(call.await.unwrap_err().outcome(), Some(Outcome::Unknown));
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn an_external_key_must_name_one_path_segment() {
        for bad in ["", ".", "..", "a b", "a\nb"] {
            assert!(matches!(
                UserDataListenKey::new(SensitiveString::new(bad)),
                Err(Error::Validation(_))
            ));
        }
    }
}

/// A venue socket served by its own task, which answers the client's close.
struct Venue {
    /// Path of the upgrade and whether it carried an API key.
    upgrade: (String, bool),
    outgoing: mpsc::UnboundedSender<Message>,
    task: JoinHandle<()>,
}
impl Venue {
    fn serve(upgrade: (String, bool), mut ws: WebSocketStream<TcpStream>) -> Self {
        let (outgoing, mut messages) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    Some(message) = messages.recv() => ws.send(message).await.unwrap(),
                    frame = ws.next() => match frame {
                        Some(Ok(message)) if !message.is_close() => {}
                        _ => break,
                    },
                }
            }
            let _ = ws.flush().await;
        });
        Self {
            upgrade,
            outgoing,
            task,
        }
    }
    fn send(&self, event: &Value) {
        self.outgoing
            .send(Message::text(event.to_string()))
            .unwrap();
    }
    fn close(&self) {
        self.outgoing
            .send(Message::close(None, "venue maintenance"))
            .unwrap();
    }
}
struct Fixture {
    clock: Arc<ManualClock>,
    stream: margin::UserDataStream,
    events: margin::UserDataEvents,
    driver: JoinHandle<Result<(), Error>>,
    venue: Venue,
}
async fn connect_key(clock: Arc<ManualClock>, key: &UserDataListenKey) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let accept = tokio::spawn(async move {
        let (request, ws) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        Venue::serve(
            (
                request.uri().to_string(),
                request.headers().contains_key("x-mbx-apikey"),
            ),
            ws,
        )
    });
    let config = margin::WsConfig::with_pools(&WeightPools::new())
        .unwrap()
        .user_data_url(&url)
        .unwrap()
        .clock(clock.clone());
    let (stream, mut events, driver) = margin::UserDataStream::connect(config, key).await.unwrap();
    let driver = tokio::spawn(driver.run());
    let generation = stream.generation();
    assert!(matches!(events.recv().await, Some(UserDataEvent::Established(g)) if g == generation));
    Fixture {
        clock,
        stream,
        events,
        driver,
        venue: accept.await.unwrap(),
    }
}
async fn connect() -> Fixture {
    let key = UserDataListenKey::new(SensitiveString::new("synthetic-listen-key")).unwrap();
    connect_key(ManualClock::new(), &key).await
}
impl Fixture {
    async fn next(&mut self) -> UserDataEvent {
        tokio::time::timeout(Duration::from_secs(10), self.events.recv())
            .await
            .unwrap()
            .unwrap()
    }
    /// Drain the boundary, then join the driver and the venue.
    async fn retired(mut self) {
        let generation = self.stream.generation();
        let event = self.next().await;
        assert!(
            matches!(event, UserDataEvent::Retired(g) if g == generation),
            "{event:?}"
        );
        assert!(self.events.recv().await.is_none());
        self.driver.await.unwrap().unwrap();
        self.venue.task.await.unwrap();
    }
    async fn close(self) {
        self.stream.close().await.unwrap();
        self.retired().await;
    }
    /// Prove the generation still delivers.
    async fn assert_open(&mut self) {
        self.venue.send(&balance(77));
        let event = self.next().await;
        assert!(
            matches!(&event, UserDataEvent::Data { payload: UserPayload::BalanceUpdate(b), .. } if b.upper_e == 77),
            "{event:?}"
        );
    }
}
fn balance(time: i64) -> Value {
    json!({"e":"balanceUpdate","E":time,"a":"BTC","d":"100.00000000","T":1})
}
fn execution(symbol: &str) -> Value {
    // The Margin schema's documented field examples; no field names an account.
    json!({"e":"executionReport","E":1_499_405_658_658_i64,"s":symbol,"c":"caller-1","S":"BUY",
        "o":"LIMIT","f":"GTC","q":"1.00000000","p":"0.10264410","P":"0.00000000","F":"0.00000000",
        "g":-1,"C":"","x":"NEW","X":"NEW","r":"NONE","i":4_293_153,"l":"0.00000000",
        "z":"0.00000000","L":"0.00000000","n":"0","N":null,"T":1_499_405_658_657_i64,"t":-1,
        "I":8_641_984,"w":true,"m":false,"M":false,"O":1_499_405_658_657_i64,"Z":"0.00000000",
        "Y":"0.00000000","Q":"0.00000000","W":1_499_405_658_657_i64,"V":"NONE"})
}

mod stream {
    use super::*;

    fn until(validity: KeyValidity) -> Instant {
        let KeyValidity::Until(until) = validity else {
            panic!("live validity: {validity:?}")
        };
        until.instant()
    }

    #[tokio::test]
    async fn the_key_opens_the_documented_private_route_without_credentials() {
        let fixture = connect().await;
        assert_eq!(
            fixture.venue.upgrade,
            ("/private/ws/synthetic-listen-key".to_owned(), false)
        );
        fixture.close().await;
    }

    #[tokio::test]
    async fn an_event_that_states_no_account_is_unknown_and_never_cross() {
        let mut fixture = connect().await;
        // The venue sends cross and isolated events in one format on one stream.
        let events = [
            execution("BTCUSDT"),
            json!({"e":"listStatus","E":2,"s":"BTCUSDT","g":2,"c":"OTO","l":"EXEC_STARTED",
                "L":"EXECUTING","r":"NONE","C":"list-1","T":3,
                "O":[{"s":"BTCUSDT","i":17,"c":"leg-1"}]}),
            balance(4),
            json!({"e":"outboundAccountPosition","E":5,"u":5,
                "B":[{"a":"BTC","f":"1.0","l":"0.5"}]}),
            json!({"e":"futureKind","E":6,"isIsolated":true}),
            // Cross only on the older risk stream; undocumented on this one.
            json!({"e":"MARGIN_LEVEL_STATUS_CHANGE","E":7,"l":"1.1","s":"MARGIN_CALL"}),
            json!({"e":"USER_LIABILITY_CHANGE","E":8,"a":"BTC","t":"BORROW","p":"1","i":"0"}),
        ];
        for event in &events {
            fixture.venue.send(event);
        }
        for event in events {
            let UserDataEvent::Data {
                account, payload, ..
            } = fixture.next().await
            else {
                panic!("{event}")
            };
            assert_eq!(account, EventAccount::Unknown, "{event}: {payload:?}");
        }
        fixture.close().await;
    }

    #[tokio::test]
    async fn only_the_two_kinds_documented_as_cross_only_state_cross() {
        let mut fixture = connect().await;
        for event in [
            json!({"e":"marginLevelChange","E":1,"l":"1.2","s":"MARGIN_CALL"}),
            json!({"e":"liabilityChange","E":2,"t":"BORROW",
                "L":[{"a":"USDT","p":"520.00054700","i":"0.00000000"}]}),
        ] {
            fixture.venue.send(&event);
            let event = fixture.next().await;
            assert!(
                matches!(
                    event,
                    UserDataEvent::Data {
                        account: EventAccount::Cross,
                        ..
                    }
                ),
                "{event:?}"
            );
        }
        fixture.close().await;
    }

    #[tokio::test]
    async fn a_cross_only_kind_with_an_undocumented_field_is_unknown() {
        let mut fixture = connect().await;
        let item = json!({"a":"USDT","p":"1","i":"0"});
        let mut marked = item.clone();
        marked["sy"] = json!("BTCUSDT");
        for event in [
            json!({"e":"marginLevelChange","E":1,"l":"1.2","s":"MARGIN_CALL",
                "isIsolated":true,"sy":"BTCUSDT"}),
            json!({"e":"marginLevelChange","E":1,"l":"1.2","s":"MARGIN_CALL","isIsolated":null}),
            json!({"e":"liabilityChange","E":2,"t":"BORROW","L":[item],"isIsolated":true}),
            json!({"e":"liabilityChange","E":3,"t":"BORROW","L":[item, marked]}),
        ] {
            fixture.venue.send(&event);
            let received = fixture.next().await;
            assert!(
                matches!(
                    received,
                    UserDataEvent::Data {
                        account: EventAccount::Unknown,
                        ..
                    }
                ),
                "{event}: {received:?}"
            );
        }
        fixture.close().await;
    }

    // Recorded on Spot Demo on 2026-12-26; Margin documents the same report.
    #[tokio::test]
    async fn an_execution_report_without_a_client_order_id_is_delivered() {
        let mut fixture = connect().await;
        let mut report = execution("BTCUSDT");
        report["c"] = Value::Null;
        report["C"] = json!("caller-1");
        report["x"] = json!("EXPIRED");
        report["X"] = json!("EXPIRED");
        fixture.venue.send(&report);

        let UserDataEvent::Data {
            payload: UserPayload::ExecutionReport(report),
            ..
        } = fixture.next().await
        else {
            panic!("execution report")
        };
        assert_eq!(report.c, None);
        assert_eq!(report.i, binance_client::margin::OrderId::new(4_293_153));
        fixture.close().await;
    }

    #[tokio::test]
    async fn events_keep_source_order_unknown_kinds_and_unknown_fields() {
        let mut fixture = connect().await;
        let generation = fixture.stream.generation();
        let mut report = execution("BTCUSDT");
        report["futureField"] = json!("kept");
        fixture.venue.send(&report);
        fixture.venue.send(&json!({"e":"futureKind","x":1}));
        fixture.venue.send(&json!({"note":"no kind"}));
        fixture
            .venue
            .send(&json!({"e":"balanceUpdate","E":1,"a":"BTC","d":"NaN","T":1}));
        fixture.venue.send(&balance(9));

        let UserDataEvent::Data {
            generation: source,
            payload: UserPayload::ExecutionReport(report),
            ..
        } = fixture.next().await
        else {
            panic!("execution report first")
        };
        assert_eq!(source, generation);
        assert_eq!(report.extra.as_value(), &json!({"futureField":"kept"}));
        for expected in [json!({"e":"futureKind","x":1}), json!({"note":"no kind"})] {
            let UserDataEvent::Data {
                payload: UserPayload::Unknown(message),
                ..
            } = fixture.next().await
            else {
                panic!("unknown evidence kept: {expected}")
            };
            assert_eq!(message.as_value(), &expected);
        }
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::RecordLoss { error: Error::MalformedEvent { kind, field, expected }, .. }
                if kind == "balanceUpdate" && field == "d" && expected == "an exact decimal"
        ));
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::Data { payload: UserPayload::BalanceUpdate(b), .. } if b.upper_e == 9
        ));
        fixture.close().await;
    }

    /// Deliver `last` behind an ordinary event and return the end it reports.
    async fn ended_by(last: Value) -> KeyEnd {
        let mut fixture = connect().await;
        fixture.venue.send(&balance(1));
        fixture.venue.send(&last);
        // Accepted before the consumer reads the end, so it must still arrive.
        fixture.venue.send(&balance(2));
        while fixture.stream.queue_stats().unwrap().accepted < 4 {
            tokio::task::yield_now().await;
        }
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::Data { payload: UserPayload::BalanceUpdate(b), .. } if b.upper_e == 1
        ));
        let renewal = renew(&fixture.clock).await;
        let event = fixture.next().await;
        let UserDataEvent::KeyEnded { generation, end } = event else {
            panic!("explicit key end: {event:?}")
        };
        // Before the driver runs again, so reading the end is what ended the key.
        assert!(matches!(
            fixture.stream.record_renewal(&renewal),
            Err(Error::Closed)
        ));
        assert_eq!(fixture.stream.key_validity(), KeyValidity::Ended);
        assert_eq!(generation, fixture.stream.generation());
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::Data { payload: UserPayload::BalanceUpdate(b), .. } if b.upper_e == 2
        ));
        fixture.retired().await;
        end
    }

    #[tokio::test]
    async fn the_documented_termination_ends_the_generation_after_its_accepted_events() {
        let message = json!({"e":"eventStreamTerminated","E":1_793_646_860_552_i64});
        assert_eq!(
            ended_by(message.clone()).await,
            KeyEnd::Terminated {
                event_time: Some(1_793_646_860_552),
                payload: message.into(),
            }
        );
    }

    #[tokio::test]
    async fn an_expiry_message_ends_the_generation_whatever_its_fields() {
        for (message, listen_key, rest) in [
            (
                json!({"e":"listenKeyExpired","E":"1699596037418","listenKey":"synthetic-listen-key"}),
                Some(SensitiveString::new("synthetic-listen-key")),
                json!({"e":"listenKeyExpired","E":"1699596037418"}),
            ),
            (
                json!({"e":"listenKeyExpired","E":1_699_596_037_418_i64}),
                None,
                json!({"e":"listenKeyExpired","E":1_699_596_037_418_i64}),
            ),
            (
                json!({"e":"listenKeyExpired","listenKey":[1]}),
                None,
                json!({"e":"listenKeyExpired","listenKey":[1]}),
            ),
        ] {
            assert_eq!(
                ended_by(message).await,
                KeyEnd::Expired {
                    listen_key,
                    payload: rest.into()
                }
            );
        }
    }

    #[tokio::test]
    async fn an_unrenewed_key_is_never_given_an_invented_validity_or_age() {
        let mut fixture = connect().await;
        assert_eq!(fixture.stream.key_validity(), KeyValidity::Unstated);
        fixture.clock.advance(48 * HOUR);
        fixture.assert_open().await;
        assert_eq!(fixture.stream.key_validity(), KeyValidity::Unstated);
        fixture.close().await;
    }

    #[tokio::test]
    async fn a_recorded_renewal_that_lapses_ends_the_generation_explicitly() {
        let mut fixture = connect().await;
        let start = fixture.clock.monotonic_now();
        let renewal = renew(&fixture.clock).await;
        assert_eq!(
            until(fixture.stream.record_renewal(&renewal).unwrap()),
            start + HOUR
        );
        fixture.clock.advance(59 * MINUTE);
        fixture.assert_open().await;
        fixture.venue.send(&balance(5));
        while fixture.stream.queue_stats().unwrap().accepted < 3 {
            tokio::task::yield_now().await;
        }
        let late = renew(&fixture.clock).await;
        fixture.clock.advance(MINUTE);
        while !matches!(fixture.stream.key_validity(), KeyValidity::Lapsed(_)) {
            tokio::task::yield_now().await;
        }
        assert!(matches!(
            fixture.stream.record_renewal(&late),
            Err(Error::Closed)
        ));
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::Data { payload: UserPayload::BalanceUpdate(b), .. } if b.upper_e == 5
        ));
        let event = fixture.next().await;
        assert!(
            matches!(&event, UserDataEvent::KeyEnded { end: KeyEnd::RenewalLapsed { valid_until }, .. }
                if valid_until.instant() == start + HOUR),
            "{event:?}"
        );
        fixture.retired().await;
    }

    #[tokio::test]
    async fn a_later_renewal_extends_the_key_and_an_older_one_never_shortens_it() {
        let mut fixture = connect().await;
        let start = fixture.clock.monotonic_now();
        let older = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&older).unwrap();
        fixture.clock.advance(30 * MINUTE);
        let newer = renew(&fixture.clock).await;
        let extended = start + HOUR + 30 * MINUTE;
        assert_eq!(
            until(fixture.stream.record_renewal(&newer).unwrap()),
            extended
        );
        assert_eq!(
            until(fixture.stream.record_renewal(&older).unwrap()),
            extended
        );
        fixture.clock.advance(HOUR);
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::KeyEnded { .. }
        ));
        fixture.retired().await;

        let mut fixture = connect().await;
        let first = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&first).unwrap();
        fixture.clock.advance(30 * MINUTE);
        let second = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&second).unwrap();
        // Past the first hour, inside the second.
        fixture.clock.advance(31 * MINUTE);
        fixture.assert_open().await;
        fixture.close().await;
    }

    #[tokio::test]
    async fn a_key_slept_through_is_never_reported_as_valid() {
        let fixture = connect().await;
        let renewal = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&renewal).unwrap();
        fixture.clock.sleep(HOUR);
        assert_eq!(
            fixture.stream.key_validity(),
            KeyValidity::Lapsed(renewal.valid_until())
        );
        let mut fixture = fixture;
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::KeyEnded {
                end: KeyEnd::RenewalLapsed { .. },
                ..
            }
        ));
        fixture.retired().await;
    }

    #[tokio::test]
    async fn a_driver_notices_a_slept_through_key_within_a_minute_of_waking() {
        let mut fixture = connect().await;
        let renewal = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&renewal).unwrap();
        fixture.assert_open().await;
        fixture.clock.sleep(HOUR);
        fixture.clock.advance(MINUTE);
        // Nothing but the driver looks at the validity.
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::KeyEnded { end: KeyEnd::RenewalLapsed { valid_until }, .. }
                if valid_until == renewal.valid_until()
        ));
        fixture.retired().await;
    }

    #[tokio::test]
    async fn a_generation_without_a_driver_has_no_live_key() {
        for renewed in [false, true] {
            let fixture = connect().await;
            let renewal = renew(&fixture.clock).await;
            if renewed {
                fixture.stream.record_renewal(&renewal).unwrap();
            }
            fixture.driver.abort();
            assert!(fixture.driver.await.unwrap_err().is_cancelled());
            assert_eq!(fixture.stream.key_validity(), KeyValidity::Ended);
            assert!(matches!(
                fixture.stream.record_renewal(&renewal),
                Err(Error::Closed)
            ));
        }
    }

    #[tokio::test]
    async fn a_cancelled_renewal_leaves_no_evidence_and_the_old_validity_stands() {
        let mut fixture = connect().await;
        let start = fixture.clock.monotonic_now();
        let recorded = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&recorded).unwrap();
        fixture.clock.advance(30 * MINUTE);
        let mut venue = HttpFixture::hold_headers().await;
        {
            let client = rest(&fixture.clock, &venue.url);
            let request = KeepaliveUserDataStreamV2::new();
            let call = client.keepalive_user_data_stream_v2(&request, fixture.clock.deadline());
            tokio::pin!(call);
            tokio::select! {
                result = &mut call => panic!("answered early: {result:?}"),
                sent = venue.requests.recv() => assert!(sent.is_some()),
            }
        }
        assert_eq!(until(fixture.stream.key_validity()), start + HOUR);
        fixture.clock.advance(30 * MINUTE);
        assert!(matches!(
            fixture.next().await,
            UserDataEvent::KeyEnded {
                end: KeyEnd::RenewalLapsed { .. },
                ..
            }
        ));
        assert_eq!(venue.connections_accepted(), 1);
        venue.finish().await;
        fixture.retired().await;
    }

    #[tokio::test]
    async fn a_renewal_older_than_the_key_is_refused() {
        let clock = ManualClock::new();
        let earlier = renew(&clock).await;
        clock.advance(MINUTE);
        let issue =
            HttpFixture::new(200, "", r#"{"listenKey":"synthetic-new"}"#, None, false).await;
        let key = rest(&clock, &issue.url)
            .start_user_data_stream_v2(&StartUserDataStreamV2::new(), clock.deadline())
            .await
            .unwrap()
            .data;
        issue.finish().await;
        let fixture = connect_key(clock, &key).await;
        assert!(matches!(
            fixture.stream.record_renewal(&earlier),
            Err(Error::Validation(_))
        ));
        assert_eq!(fixture.stream.key_validity(), KeyValidity::Unstated);
        let current = renew(&fixture.clock).await;
        fixture.stream.record_renewal(&current).unwrap();
        fixture.close().await;
    }

    #[tokio::test]
    async fn venue_loss_is_a_gap_and_is_not_reported_as_a_key_end() {
        let mut fixture = connect().await;
        fixture.venue.send(&balance(1));
        fixture.venue.close();
        assert!(matches!(fixture.next().await, UserDataEvent::Data { .. }));
        let event = fixture.next().await;
        assert!(
            matches!(
                event,
                UserDataEvent::Gap {
                    error: Error::Gap(_),
                    ..
                }
            ),
            "{event:?}"
        );
        let generation = fixture.stream.generation();
        assert!(matches!(fixture.next().await, UserDataEvent::Retired(g) if g == generation));
        assert!(fixture.events.recv().await.is_none());
        fixture.driver.await.unwrap().unwrap();
        assert_eq!(fixture.stream.key_validity(), KeyValidity::Ended);
    }

    #[tokio::test]
    async fn shutdown_delivers_the_accepted_prefix_and_joins() {
        let mut fixture = connect().await;
        for time in 1..=3 {
            fixture.venue.send(&balance(time));
        }
        while fixture.stream.queue_stats().unwrap().accepted < 4 {
            tokio::task::yield_now().await;
        }
        fixture.stream.close().await.unwrap();
        for time in 1..=3 {
            assert!(matches!(
                fixture.next().await,
                UserDataEvent::Data { payload: UserPayload::BalanceUpdate(b), .. }
                    if b.upper_e == time
            ));
        }
        let late = renew(&fixture.clock).await;
        let stream = fixture.stream.clone();
        fixture.retired().await;
        assert!(matches!(stream.record_renewal(&late), Err(Error::Closed)));
        assert!(matches!(stream.close().await, Err(Error::Closed)));
    }

    #[tokio::test]
    async fn connections_are_charged_to_the_five_minute_limit_before_any_socket() {
        let mut limits = BudgetLimits::spot();
        limits.connections_per_five_minutes = Some(1);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (accepted, mut connections) = mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let upgraded = ServerBuilder::new().accept(stream).await.unwrap();
                accepted.send(upgraded).unwrap();
            }
        });
        let config = margin::WsConfig::with_pools(&WeightPools::new())
            .unwrap()
            .budgets(Budgets::new(limits).unwrap())
            .user_data_url(&url)
            .unwrap()
            .clock(ManualClock::new());
        let key = UserDataListenKey::new(SensitiveString::new("synthetic-listen-key")).unwrap();
        let first = margin::UserDataStream::connect(config.clone(), &key)
            .await
            .unwrap();
        assert!(matches!(
            margin::UserDataStream::connect(config, &key).await,
            Err(Error::Admission { .. })
        ));
        drop(first);
        assert!(connections.recv().await.is_some());
        assert!(connections.try_recv().is_err());
        server.abort();
    }

    #[test]
    fn an_insecure_remote_stream_host_is_refused() {
        let config = margin::WsConfig::with_pools(&WeightPools::new()).unwrap();
        assert!(config.user_data_url("ws://stream.example").is_err());
    }
}
