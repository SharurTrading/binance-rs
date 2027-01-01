// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Local HTTP fault injection: outcome evidence, signing, and pre-wire refusal.

#[cfg(test)]
mod support;
use binance_client::usdm::{
    RestClient,
    rest_models::PlaceMultipleOrdersBatchOrdersInputItem,
    rest_requests::{CancelOrder, CheckServerTime, NewOrder, PlaceMultipleOrders},
    wire::BatchResult,
};
use binance_client::{
    BudgetLimits, Budgets, ClientOrderId, Decimal, Error, Outcome, Signer, Symbol, TransportFailure,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
#[cfg(test)]
mod tests {
    use super::*;
    use support::{HttpFixture, KeepAliveFault, config, deadline};

    use binance_client::{Clock, Credentials, RequestAdmission, WeightPools, coinm, spot, usdm};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::Instant;

    const FIXTURE_TIME: u64 = 1_700_000_001_000;

    struct ExpiringClock {
        now: Instant,
        deadline: Instant,
        expire_on_poll: usize,
        monotonic_polls: AtomicUsize,
    }

    impl Clock for ExpiringClock {
        fn now_millis(&self) -> Result<u64, Error> {
            Ok(FIXTURE_TIME)
        }

        fn monotonic_now(&self) -> Instant {
            if self.monotonic_polls.fetch_add(1, Ordering::SeqCst) >= self.expire_on_poll {
                self.deadline
            } else {
                self.now
            }
        }
    }

    struct FailingWallClock {
        fail_on_sample: usize,
        samples: AtomicUsize,
    }

    impl Clock for FailingWallClock {
        fn now_millis(&self) -> Result<u64, Error> {
            if self.samples.fetch_add(1, Ordering::SeqCst) == self.fail_on_sample {
                Err(Error::Configuration("synthetic clock failure"))
            } else {
                Ok(FIXTURE_TIME)
            }
        }
    }

    #[tokio::test]
    async fn spot_receipt_distinguishes_identical_expiration_before_and_after_admission() {
        let fixture = HttpFixture::new(200, "", "[]", None, false).await;
        let request = spot::rest_requests::AggTrades::new().symbol(Symbol::new("BTCUSDT").unwrap());
        for (expire_on_poll, expected, used) in [
            (0, RequestAdmission::NotAdmitted, 0),
            (1, RequestAdmission::Admitted, 4),
        ] {
            let now = Instant::now();
            let expires = now + Duration::from_secs(3);
            let client = spot::RestClient::new(
                spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
                    .unwrap()
                    .rest_url(&fixture.url)
                    .unwrap()
                    .clock(Arc::new(ExpiringClock {
                        now,
                        deadline: expires,
                        expire_on_poll,
                        monotonic_polls: AtomicUsize::new(0),
                    })),
            )
            .unwrap();
            let receipt = client.agg_trades_with_admission(&request, expires).await;
            assert!(matches!(receipt.result, Err(Error::Expired("aggTrades"))));
            assert_eq!(receipt.admission, expected);
            assert_eq!(client.pool_usage().unwrap().request_weight.used, used);
        }
        assert_eq!(fixture.connections_accepted(), 0);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn futures_history_receipts_distinguish_identical_clock_failures() {
        let fixture = HttpFixture::new(200, "", "[]", None, false).await;
        let usdm_request =
            usdm::rest_requests::OldTradesLookup::new().symbol(Symbol::new("BTCUSDT").unwrap());
        let coinm_request = coinm::rest_requests::OldTradesLookup::new()
            .symbol(Symbol::new("BTCUSD_PERP").unwrap());
        for (fail_on_sample, expected, used) in [
            (0, RequestAdmission::NotAdmitted, 0),
            (2, RequestAdmission::Admitted, 200),
        ] {
            let clock = || {
                Arc::new(FailingWallClock {
                    fail_on_sample,
                    samples: AtomicUsize::new(0),
                })
            };
            let usdm_client =
                RestClient::new(config().rest_url(&fixture.url).unwrap().clock(clock())).unwrap();
            let coinm_client = coinm::RestClient::new(
                coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
                    .unwrap()
                    .rest_url(&fixture.url)
                    .unwrap()
                    .credentials(
                        Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap(),
                    )
                    .clock(clock()),
            )
            .unwrap();
            let usdm_receipt = usdm_client
                .old_trades_lookup_with_admission(&usdm_request, deadline())
                .await;
            let coinm_receipt = coinm_client
                .old_trades_lookup_with_admission(&coinm_request, deadline())
                .await;
            assert!(matches!(
                usdm_receipt.result,
                Err(Error::Configuration("synthetic clock failure"))
            ));
            assert!(matches!(
                coinm_receipt.result,
                Err(Error::Configuration("synthetic clock failure"))
            ));
            assert_eq!(usdm_receipt.admission, expected);
            assert_eq!(coinm_receipt.admission, expected);
            assert_eq!(usdm_client.pool_usage().unwrap().request_weight.used, used);
            assert_eq!(coinm_client.pool_usage().unwrap().request_weight.used, used);
        }
        assert_eq!(fixture.connections_accepted(), 0);
        fixture.finish().await;
    }

    struct ConcurrentRefusalClock {
        entered: Arc<tokio::sync::Notify>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Clock for ConcurrentRefusalClock {
        fn now_millis(&self) -> Result<u64, Error> {
            self.entered.notify_one();
            tokio::task::block_in_place(|| {
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            });
            Err(Error::Configuration("synthetic clock failure"))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_futures_receipts_are_independent_of_shared_pool_changes() {
        let fixture = HttpFixture::new(200, "", "[]", None, false).await;
        let budgets = Budgets::new(BudgetLimits::usdm().weight_per_minute(20)).unwrap();
        let entered = Arc::new(tokio::sync::Notify::new());
        let (release, released) = std::sync::mpsc::channel();
        let usdm_client = RestClient::new(
            config()
                .rest_url(&fixture.url)
                .unwrap()
                .budgets(budgets.clone())
                .clock(Arc::new(ConcurrentRefusalClock {
                    entered: entered.clone(),
                    release: Mutex::new(released),
                })),
        )
        .unwrap();
        let coinm_client = coinm::RestClient::new(
            coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
                .unwrap()
                .rest_url(&fixture.url)
                .unwrap()
                .budgets(budgets.for_account())
                .clock(Arc::new(support::FixedClock(FIXTURE_TIME))),
        )
        .unwrap();
        let pending = tokio::spawn(async move {
            let request = usdm::rest_requests::CompressedAggregateTradesList::new()
                .symbol(Symbol::new("BTCUSDT").unwrap());
            usdm_client
                .compressed_aggregate_trades_list_with_admission(&request, deadline())
                .await
        });
        tokio::time::timeout(Duration::from_secs(3), entered.notified())
            .await
            .expect("the first request must enter its clock");
        let request = coinm::rest_requests::CompressedAggregateTradesList::new()
            .symbol(Symbol::new("BTCUSD_PERP").unwrap());
        let admitted = coinm_client
            .compressed_aggregate_trades_list_with_admission(&request, deadline())
            .await;
        release.send(()).unwrap();
        let refused = pending.await.unwrap();
        assert_eq!(admitted.admission, RequestAdmission::Admitted);
        assert_eq!(admitted.result.unwrap().data, []);
        assert_eq!(refused.admission, RequestAdmission::NotAdmitted);
        assert!(matches!(
            refused.result,
            Err(Error::Configuration("synthetic clock failure"))
        ));
        let limit_refusal = coinm_client
            .compressed_aggregate_trades_list_with_admission(&request, deadline())
            .await;
        assert_eq!(limit_refusal.admission, RequestAdmission::NotAdmitted);
        assert!(matches!(limit_refusal.result, Err(Error::Admission { .. })));
        assert_eq!(coinm_client.pool_usage().unwrap().request_weight.used, 20);
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    fn order() -> NewOrder {
        NewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::new(1, 3))
            .new_client_order_id(ClientOrderId::new("fixture/order:1").unwrap())
    }
    fn cancel() -> CancelOrder {
        CancelOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .orig_client_order_id(ClientOrderId::new("fixture/order:1").unwrap())
    }

    #[tokio::test]
    async fn rest_venue_failure_preserves_exact_message_without_logging_it() {
        let message =
            "synthetic IP=192.0.2.17 signed-url=fixture-url token=fixture-token\n订单时间偏差";
        let body = serde_json::json!({"code": -1021, "msg": message}).to_string();
        let fixture =
            HttpFixture::new(400, "X-MBX-USED-WEIGHT-1M: 7\r\n", &body, None, false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client.new_order(&order(), deadline()).await.unwrap_err();
        let debug = format!("{error:?}");
        let display = error.to_string();
        for sentinel in ["192.0.2.17", "fixture-url", "fixture-token"] {
            assert!(!debug.contains(sentinel));
            assert!(!display.contains(sentinel));
        }
        let Error::Venue(failure) = error else {
            panic!("missing venue failure")
        };
        assert_eq!(failure.code, Some(-1021));
        assert_eq!(failure.status, 400);
        assert_eq!(failure.outcome, Outcome::Rejected);
        assert_eq!(failure.rates.counters["x-mbx-used-weight-1m"], 7);
        assert_eq!(
            failure.client_order_ids["newClientOrderId"],
            "fixture/order:1"
        );
        assert_eq!(
            failure
                .message
                .as_ref()
                .map(binance_client::VenueMessage::expose_sensitive_text),
            Some(message)
        );
        fixture.finish().await;
    }

    #[tokio::test]
    async fn signed_mutation_has_exact_wire_bytes_and_no_secret_in_errors() {
        let mut fixture=HttpFixture::new(200,"","{\"orderId\":7,\"clientOrderId\":\"fixture/order:1\",\"executedQty\":\"0.001000000000000000000001\"}",None,false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let response = client.new_order(&order(), deadline()).await.unwrap();
        assert_eq!(response.data.order_id, 7);
        assert_eq!(
            response.data.executed_qty.unwrap(),
            Decimal::from_str_exact("0.001000000000000000000001").unwrap()
        );
        let request = fixture.requests.recv().await.unwrap();
        assert!(request.starts_with("POST /fapi/v1/order HTTP/1.1"));
        assert!(
            request
                .to_lowercase()
                .contains("x-mbx-apikey: synthetic-api-key")
        );
        let body = request.split("\r\n\r\n").nth(1).unwrap();
        let (payload, signature) = body.rsplit_once("&signature=").unwrap();
        assert_eq!(
            payload,
            "newClientOrderId=fixture%2Forder%3A1&quantity=0.001&side=BUY&symbol=BTCUSDT&timestamp=1700000001000&type=MARKET"
        );
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"synthetic-secret");
        let expected = aws_lc_rs::hmac::sign(&key, payload.as_bytes())
            .as_ref()
            .iter()
            .fold(String::new(), |mut text, b| {
                use std::fmt::Write as _;
                write!(&mut text, "{b:02x}").unwrap();
                text
            });
        assert_eq!(signature, expected);
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn response_body_truncation_is_unknown_once_and_retains_headers() {
        let fixture = HttpFixture::new(
            200,
            "X-MBX-USED-WEIGHT-1M: 22\r\nRetry-After: 2\r\n",
            "{\"orderId\":",
            Some(100),
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client.new_order(&order(), deadline()).await.unwrap_err();
        assert_eq!(error.outcome(), Some(Outcome::Unknown));
        if let Error::Transport {
            failure: Some(TransportFailure::ResponseBodyFailed),
            meta: Some(meta),
            ..
        } = error
        {
            assert_eq!(meta.status, 200);
            assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 22);
            assert_eq!(meta.rates.retry_after, Some(Duration::from_secs(2)));
        } else {
            panic!("header evidence lost");
        }
        assert!(matches!(
            client.new_order(&order(), deadline()).await,
            Err(Error::Admission { .. })
        ));
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn stalled_body_obeys_transport_timeout_and_never_retries() {
        let mut fixture =
            HttpFixture::new(200, "X-MBX-USED-WEIGHT-1M: 22\r\n", "{", Some(100), true).await;
        let client = RestClient::new(
            config()
                .rest_url(&fixture.url)
                .unwrap()
                .timeout(Duration::from_secs(5))
                .unwrap(),
        )
        .unwrap();
        let request_client = client.clone();
        let pending = tokio::spawn(async move {
            request_client
                .new_order(
                    &order(),
                    tokio::time::Instant::now() + Duration::from_secs(10),
                )
                .await
        });
        let sent = tokio::time::timeout(Duration::from_secs(3), fixture.requests.recv())
            .await
            .expect("request must reach fixture")
            .unwrap();
        assert!(sent.starts_with("POST /fapi/v1/order"));
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if client.pool_usage().unwrap().request_weight.used >= 22 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("client must observe response headers");
        assert_eq!(client.pool_usage().unwrap().request_weight.used, 22);
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(6)).await;
        let error = pending.await.unwrap().unwrap_err();
        assert!(matches!(
            error,
            Error::Transport {
                outcome: Outcome::Unknown,
                failure: Some(TransportFailure::ResponseBodyTimeout),
                meta: Some(_),
                ..
            }
        ));
        assert_eq!(fixture.connections_accepted(), 1);
        assert!(fixture.requests.try_recv().is_err());
        fixture.finish().await;
    }

    #[tokio::test]
    async fn stalled_headers_report_timeout_without_response_metadata() {
        let mut fixture = HttpFixture::hold_headers().await;
        let client = RestClient::new(
            config()
                .rest_url(&fixture.url)
                .unwrap()
                .timeout(Duration::from_secs(5))
                .unwrap(),
        )
        .unwrap();
        let pending = tokio::spawn(async move {
            client
                .check_server_time(
                    &CheckServerTime::new(),
                    tokio::time::Instant::now() + Duration::from_secs(10),
                )
                .await
        });
        let sent = tokio::time::timeout(Duration::from_secs(3), fixture.requests.recv())
            .await
            .expect("request must reach fixture")
            .unwrap();
        assert!(sent.starts_with("GET /fapi/v1/time"));
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(6)).await;
        let error = pending.await.unwrap().unwrap_err();
        assert!(matches!(
            error,
            Error::Transport {
                operation: "checkServerTime",
                outcome: Outcome::ReadFailed,
                failure: Some(TransportFailure::ResponseHeadersTimeout),
                meta: None,
                ..
            }
        ));
        assert_eq!(fixture.connections_accepted(), 1);
        assert!(fixture.requests.try_recv().is_err());
        fixture.finish().await;
    }

    #[tokio::test]
    async fn truncated_read_body_retains_headers_and_reports_body_failure() {
        let mut fixture = HttpFixture::new(
            200,
            "X-MBX-USED-WEIGHT-1M: 19\r\n",
            "{\"serverTime\":",
            Some(100),
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client
            .check_server_time(&CheckServerTime::new(), deadline())
            .await
            .unwrap_err();
        let Error::Transport {
            operation,
            outcome,
            failure,
            meta: Some(meta),
            ..
        } = error
        else {
            panic!("read failure lost transport evidence")
        };
        assert_eq!(operation, "checkServerTime");
        assert_eq!(outcome, Outcome::ReadFailed);
        assert_eq!(failure, Some(TransportFailure::ResponseBodyFailed));
        assert_eq!(meta.status, 200);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 19);
        assert!(
            fixture
                .requests
                .recv()
                .await
                .unwrap()
                .starts_with("GET /fapi/v1/time")
        );
        assert!(fixture.requests.try_recv().is_err());
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn malformed_json_read_reports_json_decode_without_sensitive_text() {
        let mut fixture = HttpFixture::new(
            200,
            "X-MBX-USED-WEIGHT-1M: 11\r\n",
            "{\"serverTime\":\"fixture-secret-sentinel\"",
            None,
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client
            .check_server_time(&CheckServerTime::new(), deadline())
            .await
            .unwrap_err();
        assert!(!format!("{error:?}").contains("fixture-secret-sentinel"));
        assert!(!error.to_string().contains("fixture-secret-sentinel"));
        let Error::Transport {
            outcome: Outcome::ReadFailed,
            failure: Some(TransportFailure::JsonDecodeFailed),
            meta: Some(meta),
            ..
        } = error
        else {
            panic!("malformed JSON lost its safe category")
        };
        assert_eq!(meta.status, 200);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 11);
        assert!(
            fixture
                .requests
                .recv()
                .await
                .unwrap()
                .starts_with("GET /fapi/v1/time")
        );
        assert!(fixture.requests.try_recv().is_err());
        fixture.finish().await;
    }

    #[tokio::test]
    async fn valid_json_with_incompatible_read_payload_reports_response_decode() {
        let mut fixture = HttpFixture::new(
            200,
            "X-MBX-USED-WEIGHT-1M: 12\r\n",
            "{\"serverTime\":\"fixture-secret-sentinel\"}",
            None,
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client
            .check_server_time(&CheckServerTime::new(), deadline())
            .await
            .unwrap_err();
        assert!(!format!("{error:?}").contains("fixture-secret-sentinel"));
        let Error::Transport {
            outcome: Outcome::ReadFailed,
            failure: Some(TransportFailure::ResponseDecodeFailed),
            meta: Some(meta),
            ..
        } = error
        else {
            panic!("incompatible response lost its safe category")
        };
        assert_eq!(meta.status, 200);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 12);
        assert!(
            fixture
                .requests
                .recv()
                .await
                .unwrap()
                .starts_with("GET /fapi/v1/time")
        );
        assert!(fixture.requests.try_recv().is_err());
        fixture.finish().await;
    }

    #[tokio::test]
    async fn sequential_calls_reuse_one_keep_alive_connection() {
        let mut fixture = HttpFixture::keep_alive(200, "", "{\"orderId\":7}", None).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        client.new_order(&order(), deadline()).await.unwrap();
        client.cancel_order(&cancel(), deadline()).await.unwrap();
        let first = fixture.requests.recv().await.unwrap();
        let second = fixture.requests.recv().await.unwrap();
        assert!(first.starts_with("POST /fapi/v1/order"));
        assert!(second.starts_with("DELETE /fapi/v1/order"));
        assert_eq!(
            fixture.connections_accepted(),
            1,
            "calls must share the pooled connection"
        );
        fixture.finish().await;
    }
    #[tokio::test]
    async fn lost_acknowledgment_on_reused_connection_is_visible_and_never_resent() {
        // Drift pin for the pooled-transport safety argument: hyper may only
        // resend a request that never reached the connection's encoder. A
        // request the venue received (server read it fully, then closed
        // without responding) must surface as a visible unknown outcome
        // exactly once, with no response metadata and no second wire attempt
        // on a fresh connection.
        let mut fixture = HttpFixture::keep_alive(
            200,
            "",
            "{\"orderId\":7}",
            Some(KeepAliveFault::LostAcknowledgement(2)),
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        client.new_order(&order(), deadline()).await.unwrap();
        let error = client
            .cancel_order(&cancel(), deadline())
            .await
            .unwrap_err();
        let Error::Transport {
            client_order_ids,
            outcome,
            failure,
            meta,
            ..
        } = error
        else {
            panic!("a lost acknowledgment must surface as a transport failure");
        };
        assert_eq!(outcome, Outcome::Unknown);
        assert_eq!(failure, Some(TransportFailure::ResponseHeadersFailed));
        assert!(
            meta.is_none(),
            "a lost acknowledgment must carry no response metadata"
        );
        assert_eq!(
            client_order_ids["origClientOrderId"], "fixture/order:1",
            "the caller's order identity must survive for the venue read"
        );
        let first = fixture.requests.recv().await.unwrap();
        let second = fixture.requests.recv().await.unwrap();
        assert!(first.starts_with("POST /fapi/v1/order"));
        assert!(second.starts_with("DELETE /fapi/v1/order"));
        assert_eq!(
            fixture.connections_accepted(),
            1,
            "a lost acknowledgment must not redial"
        );
        assert!(
            fixture.requests.try_recv().is_err(),
            "no resend may follow a lost acknowledgment"
        );
        fixture.finish().await;
    }
    #[tokio::test]
    async fn stale_idle_connection_never_resends_a_potentially_sent_mutation() {
        // The server's FIN can reach the pool before or after dispatch. Both
        // schedules are valid: replace a known-dead idle connection, or expose
        // uncertainty after attempting a write. Neither permits a mutation retry.
        let mut fixture = HttpFixture::keep_alive(
            200,
            "",
            "{\"orderId\":7}",
            Some(KeepAliveFault::StaleIdle(1)),
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        client.new_order(&order(), deadline()).await.unwrap();
        let result = client.cancel_order(&cancel(), deadline()).await;
        let first = fixture.requests.recv().await.unwrap();
        assert!(first.starts_with("POST /fapi/v1/order"));
        match result {
            Ok(response) => {
                assert_eq!(response.data.order_id, 7);
                let second = fixture.requests.recv().await.unwrap();
                assert!(second.starts_with("DELETE /fapi/v1/order"));
                assert_eq!(fixture.connections_accepted(), 2);
            }
            Err(error) => {
                assert_eq!(error.outcome(), Some(Outcome::Unknown));
                let Error::Transport {
                    operation,
                    client_order_ids,
                    ..
                } = error
                else {
                    panic!("stale write failure lost transport evidence");
                };
                assert_eq!(operation, "cancelOrder");
                assert_eq!(
                    client_order_ids["origClientOrderId"].as_str(),
                    "fixture/order:1"
                );
                assert_eq!(
                    fixture.connections_accepted(),
                    1,
                    "an ambiguous write must not redial"
                );
            }
        }
        assert!(
            fixture.requests.try_recv().is_err(),
            "no duplicate delivery may follow idle socket loss"
        );
        fixture.finish().await;
    }

    #[tokio::test]
    async fn futures_503_classification_matches_the_pinned_general_info_snapshot() {
        // Machine-checks schema/futures-general-info.json: every documented 503
        // variant must classify exactly as its pinned documented outcome, so
        // neither an unevidenced message clause nor snapshot drift passes CI.
        let snapshot = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/schema/futures-general-info.json"
        ))
        .unwrap();
        let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
        let variants = snapshot["http_return_codes"]["503_variants"]
            .as_array()
            .unwrap();
        assert!(variants.len() >= 4);
        for variant in variants {
            let message = variant["msg"].as_str().unwrap();
            let expected = match variant["documented_outcome"].as_str().unwrap() {
                "failure" => Outcome::Rejected,
                "execution-unknown" => Outcome::Unknown,
                other => panic!("unknown pinned outcome {other}"),
            };
            let body = serde_json::json!({"code": variant.get("code").cloned().unwrap_or(serde_json::json!(-1000)), "msg": message}).to_string();
            let fixture = HttpFixture::new(503, "", &body, None, false).await;
            let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
            let error = client.new_order(&order(), deadline()).await.unwrap_err();
            assert_eq!(error.outcome(), Some(expected), "variant {message}");
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
        // A 503 body without a documented definitive message or code stays
        // execution-unknown for a mutation, including the documented 5XX
        // retry-later message and a bare unclassified code.
        for body in [
            "{\"code\":-1000,\"msg\":\"Request occur unknown error.\"}",
            "{\"code\":-1000}",
        ] {
            let fixture = HttpFixture::new(503, "", body, None, false).await;
            let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
            let error = client.new_order(&order(), deadline()).await.unwrap_err();
            assert_eq!(error.outcome(), Some(Outcome::Unknown));
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
    }

    #[tokio::test]
    async fn throttled_503_message_rejects_a_futures_mutation() {
        // Pinned in schema/futures-general-info.json as a documented failure:
        // the system-level throttle states the request was refused, so the
        // clause, not a code list, must carry this classification.
        let fixture = HttpFixture::new(
            503,
            "",
            "{\"code\":-1008,\"msg\":\"Request throttled by system-level protection. Reduce-only/close-position orders are exempt. Please try again.\"}",
            None,
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client.new_order(&order(), deadline()).await.unwrap_err();
        let Error::Venue(failure) = error else {
            panic!("missing venue failure")
        };
        assert_eq!(failure.code, Some(-1008));
        assert_eq!(failure.status, 503);
        assert_eq!(failure.outcome, Outcome::Rejected);
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn server_busy_503_message_leaves_a_futures_mutation_unknown() {
        // -1008 SERVER_BUSY states no disposition of the request, so only a
        // general-info message pinned as a failure may classify a 503 body.
        let fixture = HttpFixture::new(
            503,
            "",
            "{\"code\":-1008,\"msg\":\"Server is currently overloaded with other requests. Please try again in a few minutes.\"}",
            None,
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client.new_order(&order(), deadline()).await.unwrap_err();
        let Error::Venue(failure) = error else {
            panic!("missing venue failure")
        };
        assert_eq!(failure.code, Some(-1008));
        assert_eq!(failure.status, 503);
        assert_eq!(failure.outcome, Outcome::Unknown);
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn server_busy_at_429_leaves_a_futures_mutation_unknown() {
        // A rate-limit status classifies only through a documented refusal
        // code; -1008 SERVER_BUSY is documented as stating no disposition.
        let fixture = HttpFixture::new(
            429,
            "",
            "{\"code\":-1008,\"msg\":\"Server is currently overloaded with other requests. Please try again in a few minutes.\"}",
            None,
            false,
        )
        .await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client.new_order(&order(), deadline()).await.unwrap_err();
        let Error::Venue(failure) = error else {
            panic!("missing venue failure")
        };
        assert_eq!(failure.code, Some(-1008));
        assert_eq!(failure.status, 429);
        assert_eq!(failure.outcome, Outcome::Unknown);
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn rejection_and_unknown_codes_remain_distinct_and_redacted() {
        for (status, body, outcome) in [
            (
                503,
                "{\"code\":-1000,\"msg\":\"Unknown error, please check your request or try again later.\"}",
                Outcome::Unknown,
            ),
            (503, "{\"msg\":\"Service Unavailable.\"}", Outcome::Rejected),
            (
                400,
                "{\"code\":-1022,\"msg\":\"synthetic-api-key synthetic-secret\"}",
                Outcome::Rejected,
            ),
            (
                400,
                "{\"code\":-1135,\"msg\":\"future unknown code\"}",
                Outcome::Unknown,
            ),
        ] {
            let fixture = HttpFixture::new(status, "", body, None, false).await;
            let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
            let error = client.new_order(&order(), deadline()).await.unwrap_err();
            assert_eq!(error.outcome(), Some(outcome));
            let debug = format!("{error:?}");
            assert!(!debug.contains("synthetic-api-key"));
            assert!(!debug.contains("synthetic-secret"));
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
    }

    #[tokio::test]
    async fn clones_and_accounts_share_the_documented_ip_budget() {
        let fixture = HttpFixture::new(
            200,
            "X-MBX-USED-WEIGHT-1M: 2\r\n",
            "{\"serverTime\":1700000001000}",
            None,
            false,
        )
        .await;
        let budgets = Budgets::new(BudgetLimits::usdm().weight_per_minute(2)).unwrap();
        let first = RestClient::new(
            config()
                .rest_url(&fixture.url)
                .unwrap()
                .budgets(budgets.clone()),
        )
        .unwrap();
        let second = RestClient::new(
            config()
                .rest_url(&fixture.url)
                .unwrap()
                .budgets(budgets.for_account()),
        )
        .unwrap();
        first
            .check_server_time(&CheckServerTime::new(), deadline())
            .await
            .unwrap();
        assert!(matches!(
            first
                .clone()
                .check_server_time(&CheckServerTime::new(), deadline())
                .await,
            Err(Error::Admission { .. })
        ));
        assert!(matches!(
            second
                .check_server_time(&CheckServerTime::new(), deadline())
                .await,
            Err(Error::Admission { .. })
        ));
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn invalid_and_expired_requests_never_reach_the_wire() {
        let fixture = HttpFixture::new(200, "", "{}", None, false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        assert_eq!(
            client
                .new_order(&NewOrder::new(), deadline())
                .await
                .unwrap_err()
                .outcome(),
            Some(Outcome::NotSent)
        );
        assert_eq!(
            client
                .new_order(&order(), tokio::time::Instant::now())
                .await
                .unwrap_err()
                .outcome(),
            Some(Outcome::NotSent)
        );
        assert_eq!(fixture.connections_accepted(), 0);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn mixed_batch_preserves_order_and_per_member_outcome() {
        let fixture=HttpFixture::new(200,"","[{\"orderId\":7},{\"code\":-2010,\"msg\":\"Order rejected\"},{\"code\":-9999,\"msg\":\"future code\"}]",None,false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let batch = (0..3)
            .map(|i| {
                PlaceMultipleOrdersBatchOrdersInputItem::new()
                    .symbol(Symbol::new("BTCUSDT").unwrap())
                    .side("BUY")
                    .type_value("MARKET")
                    .quantity(Decimal::ONE)
                    .new_client_order_id(ClientOrderId::new(format!("fixture-{i}")).unwrap())
            })
            .collect();
        let response = client
            .place_multiple_orders(&PlaceMultipleOrders::new().batch_orders(batch), deadline())
            .await
            .unwrap();
        assert_eq!(response.data.len(), 3);
        assert!(matches!(&response.data[0],BatchResult::Success(v) if v.order_id==7));
        assert!(
            matches!(&response.data[1],BatchResult::Failure(v) if v.outcome()==Outcome::Rejected)
        );
        assert!(
            matches!(&response.data[2],BatchResult::Failure(v) if v.outcome()==Outcome::Unknown)
        );
        fixture.finish().await;
    }

    struct ExternalSigner(Arc<Mutex<Vec<Vec<u8>>>>);
    impl Signer for ExternalSigner {
        fn sign(&self, bytes: &[u8]) -> Result<String, Error> {
            self.0.lock().unwrap().push(bytes.to_vec());
            Ok("fixture+/=".into())
        }
    }
    #[tokio::test]
    async fn external_signature_is_encoded_once_and_delete_body_is_preserved() {
        let mut fixture = HttpFixture::new(200, "", "{\"orderId\":7}", None, false).await;
        let payloads = Arc::new(Mutex::new(Vec::new()));
        let credentials = binance_client::Credentials::external(
            "synthetic",
            Arc::new(ExternalSigner(payloads.clone())),
        )
        .unwrap();
        let client = RestClient::new(
            config()
                .credentials(credentials)
                .rest_url(&fixture.url)
                .unwrap(),
        )
        .unwrap();
        client.cancel_order(&cancel(), deadline()).await.unwrap();
        let request = fixture.requests.recv().await.unwrap();
        assert!(request.starts_with("DELETE /fapi/v1/order"));
        assert!(request.ends_with("&signature=fixture%2B%2F%3D"));
        assert_eq!(
            payloads.lock().unwrap()[0],
            b"origClientOrderId=fixture%2Forder%3A1&symbol=BTCUSDT&timestamp=1700000001000"
        );
        fixture.finish().await;
    }

    #[tokio::test]
    async fn gtd_is_checked_against_injected_venue_time_before_wire() {
        let fixture = HttpFixture::new(200, "", "{\"orderId\":7}", None, false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let request = order()
            .type_value("LIMIT")
            .price(Decimal::from(100))
            .time_in_force("GTD")
            .good_till_date(1_700_000_601_000);
        assert_eq!(
            client
                .new_order(&request, deadline())
                .await
                .unwrap_err()
                .outcome(),
            Some(Outcome::NotSent)
        );
        assert_eq!(fixture.connections_accepted(), 0);
        client
            .new_order(&request.good_till_date(1_700_000_602_000), deadline())
            .await
            .unwrap();
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn gtd_of_a_batch_member_is_checked_against_injected_venue_time_before_wire() {
        let fixture = HttpFixture::new(200, "", "[{\"orderId\":7}]", None, false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let batch = |good_till_date| {
            PlaceMultipleOrders::new().batch_orders(vec![
                PlaceMultipleOrdersBatchOrdersInputItem::new()
                    .symbol(Symbol::new("BTCUSDT").unwrap())
                    .side("BUY")
                    .type_value("LIMIT")
                    .quantity(Decimal::ONE)
                    .price(Decimal::from(100))
                    .time_in_force("GTD")
                    .good_till_date(good_till_date)
                    .new_client_order_id(ClientOrderId::new("gtd-member").unwrap()),
            ])
        };
        let refused = client
            .place_multiple_orders(&batch(1_700_000_601_000), deadline())
            .await
            .unwrap_err();
        assert!(
            matches!(
                refused,
                Error::Validation(
                    "GTD expiry must exceed venue time by 600 seconds and precede year 10000"
                )
            ),
            "{refused:?}"
        );
        assert_eq!(fixture.connections_accepted(), 0);
        client
            .place_multiple_orders(&batch(1_700_000_602_000), deadline())
            .await
            .unwrap();
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn test_order_empty_ack_is_valid_and_does_not_claim_an_executed_order() {
        let fixture = HttpFixture::new(200, "", "{}", None, false).await;
        let client = RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let request = binance_client::usdm::rest_requests::TestOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(ClientOrderId::new("test-only").unwrap());
        assert!(
            client
                .test_order(&request, deadline())
                .await
                .unwrap()
                .data
                .order_id
                .is_none()
        );
        fixture.finish().await;
    }
}
