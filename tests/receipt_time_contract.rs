// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A lost receipt clock holds shared admission without dating received quota evidence.

#[cfg(test)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

#[cfg(test)]
mod tests {
    use crate::support::deadline;
    use binance_client::{
        ClientOrderId, Clock, Credentials, Decimal, Error, ExitReserve, HoldCause, HoldEvent,
        HoldObserver, Outcome, RequestId, Response, Symbol, TransportFailure, WeightPools, spot,
        usdm,
    };
    use futures_util::{SinkExt, StreamExt};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        task::JoinHandle,
    };
    use tokio_util::sync::CancellationToken;
    use tokio_websockets::{Limits, Message, ServerBuilder};

    const SENT: u64 = 1_700_000_039_000;
    const RECEIVED: u64 = 1_700_000_041_000;

    struct ReceiptClock {
        now: AtomicU64,
        fail_once: AtomicBool,
    }

    impl ReceiptClock {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                now: AtomicU64::new(SENT),
                fail_once: AtomicBool::new(false),
            })
        }

        fn fail_receipt(&self) {
            self.now.store(RECEIVED, Ordering::SeqCst);
            self.fail_once.store(true, Ordering::SeqCst);
        }
    }

    impl Clock for ReceiptClock {
        fn now_millis(&self) -> Result<u64, Error> {
            if self.fail_once.swap(false, Ordering::SeqCst) {
                Err(Error::Configuration("synthetic receipt clock unavailable"))
            } else {
                Ok(self.now.load(Ordering::SeqCst))
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Reply {
        Http {
            status: u16,
            body: &'static str,
            retry: &'static str,
        },
        Upgrade,
    }

    struct Venue {
        url: String,
        count: Arc<AtomicUsize>,
        stop: CancellationToken,
        task: JoinHandle<()>,
    }

    impl Venue {
        async fn new(clock: Arc<ReceiptClock>, reply: Reply) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let count = Arc::new(AtomicUsize::new(0));
            let accepted = Arc::clone(&count);
            let stop = CancellationToken::new();
            let cancelled = stop.clone();
            let task = tokio::spawn(async move {
                loop {
                    let (mut stream, _) = tokio::select! {
                        () = cancelled.cancelled() => break,
                        connection = listener.accept() => connection.unwrap(),
                    };
                    let first = accepted.fetch_add(1, Ordering::SeqCst) == 0;
                    match reply {
                        Reply::Http {
                            status,
                            body,
                            retry,
                        } => {
                            read_request(&mut stream).await;
                            if first {
                                clock.fail_receipt();
                            }
                            let response = format!(
                                "HTTP/1.1 {status} synthetic\r\nConnection: close\r\nContent-Length: {}\r\nX-MBX-USED-WEIGHT-1M: 17\r\nSet-Cookie: synthetic-private-header\r\n{retry}\r\n{body}",
                                body.len()
                            );
                            stream.write_all(response.as_bytes()).await.unwrap();
                            stream.shutdown().await.unwrap();
                        }
                        Reply::Upgrade => {
                            if first {
                                clock.fail_receipt();
                            }
                            let (_, mut peer) = ServerBuilder::new()
                                .limits(Limits::unlimited())
                                .add_header(
                                    "x-mbx-used-weight-1m".parse().unwrap(),
                                    "17".parse().unwrap(),
                                )
                                .unwrap()
                                .accept(stream)
                                .await
                                .unwrap();
                            loop {
                                let message = tokio::select! {
                                    () = cancelled.cancelled() => break,
                                    message = peer.next() => message,
                                };
                                match message {
                                    Some(Ok(message)) if message.is_close() => {
                                        peer.flush().await.unwrap();
                                        break;
                                    }
                                    None | Some(Err(_)) => break,
                                    Some(Ok(_)) => (),
                                }
                            }
                        }
                    }
                }
            });
            Self {
                url,
                count,
                stop,
                task,
            }
        }

        fn connections(&self) -> usize {
            self.count.load(Ordering::SeqCst)
        }

        async fn finish(self) {
            self.stop.cancel();
            self.task.await.unwrap();
        }
    }

    async fn read_request(stream: &mut TcpStream) {
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let read = stream.read(&mut chunk).await.unwrap();
            assert_ne!(read, 0);
            bytes.extend_from_slice(&chunk[..read]);
            if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let header = std::str::from_utf8(&bytes[..end]).unwrap();
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
    }

    fn evidence(error: &Error, status: u16, outcome: Outcome, operation: &str) {
        assert_eq!(error.outcome(), Some(outcome));
        let Error::Transport {
            failure: Some(TransportFailure::RateEvidenceFailed),
            meta: Some(meta),
            ..
        } = error
        else {
            panic!("missing received rate evidence: {error:?}")
        };
        assert_eq!(meta.status, status);
        assert_eq!(meta.operation, operation);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 17);
        assert_eq!(
            meta.rates.retry_after,
            if status == 429 {
                Some(Duration::from_secs(2))
            } else {
                None
            }
        );
        assert!(!meta.rates.retry_after_unusable);
        assert!(!format!("{error:?}").contains("synthetic-private"));
    }

    /// The venue's answer and its rates reach the caller although their receipt time is unknown.
    fn answered(
        result: Result<Response<usdm::rest_models::CheckServerTimeResponse>, Error>,
        status: u16,
    ) {
        let (stated, rates) = match result {
            Ok(time) => {
                assert_eq!(time.data.server_time, Some(1_700_000_041_000));
                (time.meta.status, time.meta.rates)
            }
            Err(Error::Venue(refusal)) => {
                assert_eq!(refusal.operation, "checkServerTime");
                (refusal.status, refusal.rates)
            }
            Err(error) => panic!("the venue's answer was lost: {error:?}"),
        };
        assert_eq!(stated, status);
        assert_eq!(rates.counters["x-mbx-used-weight-1m"], 17);
        let delay = (status == 429).then_some(Duration::from_secs(2));
        assert_eq!(rates.retry_after, delay);
        assert!(!rates.retry_after_unusable);
    }

    macro_rules! http_read {
        ($name:ident, $status:literal, $retry:literal) => {
            #[tokio::test]
            async fn $name() {
                let clock = ReceiptClock::new();
                let venue = Venue::new(
                    Arc::clone(&clock),
                    Reply::Http {
                        status: $status,
                        body: "{\"serverTime\":1700000041000}",
                        retry: $retry,
                    },
                )
                .await;
                let owner = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
                    .unwrap()
                    .rest_url(&venue.url)
                    .unwrap()
                    .clock(clock.clone());
                let observer = owner.clone();
                let client = usdm::RestClient::new(owner.clone()).unwrap();
                let sibling = usdm::RestClient::new(owner).unwrap();
                let request = usdm::rest_requests::CheckServerTime::new();
                let first = client.check_server_time(&request, deadline()).await;
                let second = sibling.check_server_time(&request, deadline()).await;
                assert_eq!(venue.connections(), 1);
                answered(first, $status);
                assert!(matches!(second, Err(Error::ReceiptClockHold)), "{second:?}");
                assert_eq!(observer.pool_usage().unwrap().request_weight.used, 0);
                clock.now.store(1_700_000_161_000, Ordering::SeqCst);
                assert!(matches!(
                    sibling.check_server_time(&request, deadline()).await,
                    Err(Error::ReceiptClockHold)
                ));
                assert_eq!(venue.connections(), 1);
                venue.finish().await;
            }
        };
    }

    http_read!(
        a_successful_http_read_with_no_receipt_clock_holds_quota_across_a_window,
        200,
        ""
    );
    http_read!(
        an_http_retry_after_with_no_receipt_clock_never_expires_from_send_time,
        429,
        "Retry-After: 2\r\n"
    );

    #[tokio::test]
    async fn a_single_untimed_http_ban_still_holds_after_its_receipt_clock_recovers() {
        let clock = ReceiptClock::new();
        let venue = Venue::new(
            Arc::clone(&clock),
            Reply::Http {
                status: 418,
                body: "{\"code\":-1003,\"msg\":\"synthetic ban\"}",
                retry: "",
            },
        )
        .await;
        let owner = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock);
        let control = owner.hold_control();
        let client = usdm::RestClient::new(owner).unwrap();
        let request = usdm::rest_requests::CheckServerTime::new();
        let first = client.check_server_time(&request, deadline()).await;
        answered(first, 418);
        let held = control.snapshot().unwrap();
        assert_eq!(held.venue().unwrap().cause(), HoldCause::Ban);
        let both_active = client.check_server_time(&request, deadline()).await;
        assert!(
            matches!(both_active, Err(Error::CooldownTimingUnknown)),
            "{both_active:?}"
        );
        assert!(
            control
                .release_if_current(held.receipt_clock().unwrap())
                .unwrap()
        );

        let next = client.check_server_time(&request, deadline()).await;

        assert!(
            matches!(next, Err(Error::CooldownTimingUnknown)),
            "{next:?}"
        );
        assert_eq!(control.snapshot().unwrap().venue(), held.venue());
        assert_eq!(venue.connections(), 1);
        venue.finish().await;
    }

    #[tokio::test]
    async fn a_known_http_retry_delay_survives_explicit_release_after_a_receipt_clock_failure() {
        let clock = ReceiptClock::new();
        let venue = Venue::new(
            Arc::clone(&clock),
            Reply::Http {
                status: 429,
                body: "{\"code\":-1003,\"msg\":\"synthetic cooldown\"}",
                retry: "Retry-After: 2\r\n",
            },
        )
        .await;
        let owner = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock.clone());
        let control = owner.hold_control();
        let client = usdm::RestClient::new(owner).unwrap();
        let request = usdm::rest_requests::CheckServerTime::new();
        let first = client.check_server_time(&request, deadline()).await;
        answered(first, 429);
        let released = control.release_all().unwrap();
        assert_eq!(
            released.receipt_clock().unwrap().cause(),
            HoldCause::ReceiptClock
        );
        assert!(released.venue().is_none());

        let next = client.check_server_time(&request, deadline()).await;
        assert!(
            matches!(next, Err(Error::Admission { retry_after }) if retry_after == Duration::from_secs(2)),
            "{next:?}"
        );
        clock.now.store(1_700_000_042_999, Ordering::SeqCst);
        let before_expiry = client.check_server_time(&request, deadline()).await;
        assert!(
            matches!(before_expiry, Err(Error::Admission { retry_after }) if retry_after == Duration::from_millis(1)),
            "{before_expiry:?}"
        );
        assert_eq!(venue.connections(), 1);

        clock.now.store(1_700_000_043_000, Ordering::SeqCst);
        let at_expiry = client.check_server_time(&request, deadline()).await;
        assert!(matches!(at_expiry, Err(Error::Venue(_))), "{at_expiry:?}");
        assert_eq!(venue.connections(), 2);
        venue.finish().await;
    }

    #[tokio::test]
    async fn an_accepted_order_is_reported_accepted_without_a_readable_clock() {
        let clock = ReceiptClock::new();
        let venue = Venue::new(Arc::clone(&clock), Reply::Http { status: 200, body: "{\"orderId\":7,\"clientOrderId\":\"receipt-order\",\"symbol\":\"BTCUSDT\",\"status\":\"NEW\"}", retry: "" }).await;
        let owner = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock)
            .credentials(
                Credentials::hmac("synthetic-api-key", "synthetic-private-secret").unwrap(),
            );
        let client = usdm::RestClient::new(owner).unwrap();
        let request = usdm::rest_requests::NewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(ClientOrderId::new("receipt-order").unwrap());
        let first = client.new_order(&request, deadline()).await;
        let second = client
            .check_server_time(&usdm::rest_requests::CheckServerTime::new(), deadline())
            .await;
        assert_eq!(venue.connections(), 1);
        let first = first.unwrap();
        assert_eq!(first.data.order_id, 7);
        assert_eq!(first.meta.status, 200);
        assert_eq!(first.meta.rates.counters["x-mbx-used-weight-1m"], 17);
        assert_eq!(
            first.meta.client_order_ids["newClientOrderId"],
            "receipt-order"
        );
        assert!(matches!(second, Err(Error::ReceiptClockHold)));
        venue.finish().await;
    }

    async fn websocket_error(owner: spot::Config, recovery: bool) -> Option<Error> {
        let result = if recovery {
            spot::WsClient::connect_for_recovery(owner).await
        } else {
            spot::WsClient::connect(owner).await
        };
        match result {
            Err(error) => Some(error),
            Ok((client, mut events, driver)) => {
                let driver = tokio::spawn(driver.run());
                client.close().await.unwrap();
                while events.recv().await.is_some() {}
                driver.await.unwrap().unwrap();
                None
            }
        }
    }

    macro_rules! websocket_receipt {
        ($name:ident, $reply:expr, $status:literal, $recovery:literal) => {
            #[tokio::test]
            async fn $name() {
                let clock = ReceiptClock::new();
                let venue = Venue::new(Arc::clone(&clock), $reply).await;
                let url = venue.url.replacen("http://", "ws://", 1);
                let owner = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
                    .unwrap()
                    .websocket_url(&url)
                    .unwrap()
                    .clock(clock.clone());
                if $recovery {
                    owner
                        .set_exit_reserve(ExitReserve::default().request_weight(10_000))
                        .unwrap();
                }
                let observer = owner.clone();
                let first = websocket_error(owner.clone(), $recovery).await;
                let second = websocket_error(owner.clone(), $recovery).await;
                assert_eq!(venue.connections(), 1);
                let first = first.unwrap();
                evidence(&first, $status, Outcome::ReadFailed, "connect");
                assert!(
                    matches!(second, Some(Error::ReceiptClockHold)),
                    "{second:?}"
                );
                assert_eq!(observer.pool_usage().unwrap().request_weight.used, 0);
                clock.now.store(1_700_000_161_000, Ordering::SeqCst);
                assert!(matches!(
                    websocket_error(owner, $recovery).await,
                    Some(Error::ReceiptClockHold)
                ));
                assert_eq!(venue.connections(), 1);
                venue.finish().await;
            }
        };
    }

    websocket_receipt!(
        ordinary_accepted_upgrade_without_receipt_time_holds_shared_admission,
        Reply::Upgrade,
        101,
        false
    );
    websocket_receipt!(
        recovery_accepted_upgrade_without_receipt_time_holds_shared_admission,
        Reply::Upgrade,
        101,
        true
    );
    websocket_receipt!(
        ordinary_rejected_upgrade_without_receipt_time_never_ages_retry_after_from_send_time,
        Reply::Http {
            status: 429,
            body: "synthetic-private-refusal",
            retry: "Retry-After: 2\r\n"
        },
        429,
        false
    );
    websocket_receipt!(
        recovery_rejected_upgrade_without_receipt_time_never_ages_retry_after_from_send_time,
        Reply::Http {
            status: 429,
            body: "synthetic-private-refusal",
            retry: "Retry-After: 2\r\n"
        },
        429,
        true
    );

    /// Records every hold event the pool reports.
    #[derive(Default)]
    struct HoldRecorder(Mutex<Vec<HoldEvent>>);

    impl HoldRecorder {
        fn events(&self) -> Vec<HoldEvent> {
            self.0.lock().unwrap().clone()
        }
    }

    impl HoldObserver for HoldRecorder {
        fn observe(&self, event: HoldEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    async fn websocket_api_receipt_failure(
        status: u16,
        contents: serde_json::Value,
    ) -> (spot::Config, Arc<ReceiptClock>, Arc<HoldRecorder>) {
        let clock = ReceiptClock::new();
        let timed = contents.get("retryAfter").is_some();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&connections);
        let observed = Arc::clone(&clock);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            let mut peer = ServerBuilder::new()
                .limits(Limits::unlimited())
                .accept(stream)
                .await
                .unwrap()
                .1;
            let request: serde_json::Value =
                serde_json::from_slice(peer.next().await.unwrap().unwrap().as_payload()).unwrap();
            observed.fail_receipt();
            let reply = if status == 200 {
                serde_json::json!({ "id": request["id"], "status": status, "result": contents })
            } else {
                serde_json::json!({ "id": request["id"], "status": status, "error": contents })
            };
            peer.send(Message::text(reply.to_string())).await.unwrap();
            while let Some(message) = peer.next().await {
                if message.unwrap().is_close() {
                    peer.flush().await.unwrap();
                    break;
                }
            }
        });
        let owner = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
            .unwrap()
            .websocket_url(&url)
            .unwrap()
            .clock(clock.clone());
        let recorder = Arc::new(HoldRecorder::default());
        owner.set_hold_observer(recorder.clone()).unwrap();
        let (client, mut events, driver) = spot::WsClient::connect(owner.clone()).await.unwrap();
        let driver = tokio::spawn(driver.run());

        let reply = client
            .time(
                &spot::ws_requests::Time::new(),
                RequestId::new("clock").unwrap(),
                deadline(),
            )
            .await;
        // The counts cannot be assigned to a window, and the wait for a deadline is measured
        // from the clock that failed. Everything else that the reply states is the caller's.
        let (answered, rates) = match reply {
            Ok(reply) => {
                assert_eq!(reply.data.server_time, Some(1_700_000_041_000));
                (reply.meta.status, reply.meta.rates)
            }
            Err(Error::Venue(refusal)) => {
                assert_eq!(refusal.code, Some(-1003));
                (refusal.status, refusal.rates)
            }
            Err(error) => panic!("the reply was read: {error:?}"),
        };
        assert_eq!(answered, status);
        assert_eq!(rates.retry_after, None);
        assert_eq!(rates.retry_after_unusable, timed);
        // The generation retires with the gap for that request, reported to the
        // event consumer; a gap is the caller's answer, not the driver's result.
        drop(client);
        let mut gap = None;
        while let Some(event) = events.recv().await {
            if let spot::ApiEvent::Gap { error, .. } = event {
                gap = Some(error);
            }
        }
        driver.await.unwrap().unwrap();
        assert!(
            matches!(gap, Some(Error::Gap("clock unavailable after response"))),
            "{gap:?}"
        );
        assert_eq!(owner.pool_usage().unwrap().request_weight.used, 0);
        // The held pool refuses the next socket before any wire byte, until the
        // caller resolves the timing.
        assert_eq!(connections.load(Ordering::SeqCst), 1);
        assert!(matches!(
            websocket_error(owner.clone(), false).await,
            Some(Error::CooldownTimingUnknown | Error::ReceiptClockHold)
        ));
        assert_eq!(connections.load(Ordering::SeqCst), 1);
        server.await.unwrap();
        (owner, clock, recorder)
    }

    #[tokio::test]
    async fn a_websocket_api_reply_without_receipt_time_holds_shared_admission() {
        let (owner, _, recorder) = websocket_api_receipt_failure(
            200,
            serde_json::json!({"serverTime": 1_700_000_041_000_u64}),
        )
        .await;

        assert_eq!(
            recorder.events(),
            [HoldEvent::Held(HoldCause::ReceiptClock)]
        );
        assert!(owner.hold_control().snapshot().unwrap().venue().is_none());
        assert!(matches!(
            websocket_error(owner, false).await,
            Some(Error::ReceiptClockHold)
        ));
    }

    #[tokio::test]
    async fn an_undated_websocket_ban_survives_its_receipt_clock_recovery() {
        let (owner, _, _) = websocket_api_receipt_failure(
            418,
            serde_json::json!({"code": -1003, "msg": "synthetic ban"}),
        )
        .await;

        let control = owner.hold_control();
        let held = control.snapshot().unwrap();
        assert_eq!(held.venue().unwrap().cause(), HoldCause::Ban);
        assert!(
            control
                .release_if_current(held.receipt_clock().unwrap())
                .unwrap()
        );
        let next = websocket_error(owner, false).await;
        assert!(
            matches!(next, Some(Error::CooldownTimingUnknown)),
            "{next:?}"
        );
    }

    #[tokio::test]
    async fn retry_timing_expired_before_websocket_admission_is_unusable_without_a_receipt_clock() {
        let (owner, _, _) = websocket_api_receipt_failure(
            429,
            serde_json::json!({"code": -1003, "retryAfter": 1_700_000_038_999_u64}),
        )
        .await;

        let control = owner.hold_control();
        let held = control.snapshot().unwrap();
        assert_eq!(
            held.venue().unwrap().cause(),
            HoldCause::UnusableRetryTiming
        );
        assert!(
            control
                .release_if_current(held.receipt_clock().unwrap())
                .unwrap()
        );
        let next = websocket_error(owner, false).await;
        assert!(
            matches!(next, Some(Error::CooldownTimingUnknown)),
            "{next:?}"
        );
    }

    #[tokio::test]
    async fn a_known_websocket_retry_deadline_survives_explicit_release_of_the_receipt_clock() {
        let (owner, clock, _) = websocket_api_receipt_failure(
            418,
            serde_json::json!({"code": -1003, "retryAfter": 1_700_000_043_000_u64}),
        )
        .await;
        let released = owner.hold_control().release_all().unwrap();
        assert_eq!(
            released.receipt_clock().unwrap().cause(),
            HoldCause::ReceiptClock
        );
        assert!(released.venue().is_none());
        let next = websocket_error(owner.clone(), false).await;
        assert!(
            matches!(next, Some(Error::Admission { retry_after }) if retry_after == Duration::from_secs(2)),
            "{next:?}"
        );

        let venue = crate::support::HttpFixture::new(
            200,
            "",
            "{\"serverTime\":1700000043000}",
            None,
            false,
        )
        .await;
        let client = spot::RestClient::new(owner.rest_url(&venue.url).unwrap()).unwrap();
        clock.now.store(1_700_000_043_000, Ordering::SeqCst);
        client
            .time(&spot::rest_requests::Time::new(), deadline())
            .await
            .unwrap();
        venue.finish().await;
    }
}
