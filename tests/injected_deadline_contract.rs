// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Transport deadline contracts on a clock independent of the runtime timer.

#[cfg(test)]
#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    ClientOrderId, Clock, Decimal, Error, Outcome, Symbol, TransportFailure, spot, usdm,
};
use futures_util::FutureExt as _;
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use support::{HttpFixture, config};
use tokio::{sync::watch, time::Instant};

struct ManualClock(watch::Sender<Instant>);

impl ManualClock {
    fn new() -> Self {
        let (time, _) = watch::channel(Instant::now());
        Self(time)
    }

    fn advance(&self, duration: Duration) {
        self.0.send_modify(|time| *time += duration);
    }
}

impl Clock for ManualClock {
    fn now_millis(&self) -> Result<u64, Error> {
        Ok(1_700_000_001_000)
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

#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "synthetic loopback fixture setup and outcome assertions"
)]
async fn stalled_mutation(body: bool) {
    let mut fixture = if body {
        HttpFixture::new(200, "X-MBX-USED-WEIGHT-1M: 22\r\n", "{", Some(100), true).await
    } else {
        HttpFixture::hold_headers().await
    };
    let clock = Arc::new(ManualClock::new());
    let client = usdm::RestClient::new(
        config()
            .clock(clock.clone())
            .rest_url(&fixture.url)
            .unwrap()
            .timeout(Duration::from_secs(10))
            .unwrap(),
    )
    .unwrap();
    let order = usdm::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::new(1, 3))
        .new_client_order_id(ClientOrderId::new("fixture/deadline:1").unwrap());
    let response = client.new_order(&order, clock.monotonic_now() + Duration::from_secs(60));
    tokio::pin!(response);
    tokio::select! {
        result = &mut response => panic!("response completed early: {result:?}"),
        wire = fixture.requests.recv() => assert!(wire.unwrap().starts_with("POST /fapi/v1/order HTTP/1.1")),
    }
    if body {
        tokio::select! {
            result = &mut response => panic!("response completed before the held body: {result:?}"),
            () = async { while client.pool_usage().unwrap().request_weight.used != 22 { tokio::task::yield_now().await; } } => {}
        }
    }
    clock.advance(Duration::from_secs(9));
    assert!(response.as_mut().now_or_never().is_none());
    clock.advance(Duration::from_secs(1));
    let observed = response.as_mut().now_or_never();
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    let error = observed
        .expect("injected deadline did not end the request")
        .unwrap_err();
    assert!(
        matches!(error, Error::Transport { outcome: Outcome::Unknown, client_order_ids, failure: Some(failure), meta, .. }
        if client_order_ids["newClientOrderId"] == "fixture/deadline:1"
        && if body { failure == TransportFailure::ResponseBodyTimeout && meta.as_ref().is_some_and(|meta| meta.rates.counters["x-mbx-used-weight-1m"] == 22) }
        else { failure == TransportFailure::ResponseHeadersTimeout && meta.is_none() })
    );
}

#[tokio::test]
async fn injected_deadline_ends_held_response_headers_once() {
    stalled_mutation(false).await;
}

#[tokio::test]
async fn injected_deadline_ends_held_response_body_and_preserves_rate_evidence() {
    stalled_mutation(true).await;
}

#[tokio::test]
async fn recovery_upgrade_stalls_until_injected_deadline() {
    let mut fixture = HttpFixture::hold_headers().await;
    let clock = Arc::new(ManualClock::new());
    let url = fixture.url.replacen("http://", "ws://", 1);
    let config =
        spot::Config::with_pools(spot::Environment::Demo, &binance_client::WeightPools::new())
            .unwrap()
            .clock(clock.clone())
            .websocket_url(&url)
            .unwrap()
            .timeout(Duration::from_secs(10))
            .unwrap();
    let response = spot::WsClient::connect_for_recovery(config);
    tokio::pin!(response);
    tokio::select! {
        result = &mut response => panic!("upgrade completed early: {:?}", result.err()),
        wire = fixture.requests.recv() => assert!(wire.unwrap().starts_with("GET ")),
    }
    clock.advance(Duration::from_secs(9));
    assert!(response.as_mut().now_or_never().is_none());
    clock.advance(Duration::from_secs(1));
    let observed = response.as_mut().now_or_never();
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    let error = observed
        .expect("injected deadline did not end the upgrade")
        .err()
        .unwrap();
    assert!(matches!(
        error,
        Error::Transport {
            operation: "connect",
            outcome: Outcome::ReadFailed,
            failure: Some(TransportFailure::ResponseHeadersTimeout),
            ..
        }
    ));
}

#[tokio::test]
async fn recovery_read_respects_the_callers_shorter_injected_bound() {
    let mut fixture = HttpFixture::hold_headers().await;
    let clock = Arc::new(ManualClock::new());
    let client = usdm::RestClient::new(
        config()
            .clock(clock.clone())
            .rest_url(&fixture.url)
            .unwrap(),
    )
    .unwrap();
    let request = usdm::rest_requests::CheckServerTime::new();
    let response = client
        .check_server_time_for_recovery(&request, clock.monotonic_now() + Duration::from_secs(2));
    tokio::pin!(response);
    tokio::select! {
        result = &mut response => panic!("response completed early: {result:?}"),
        wire = fixture.requests.recv() => assert!(wire.unwrap().starts_with("GET /fapi/v1/time")),
    }
    clock.advance(Duration::from_secs(2));
    let observed = response.as_mut().now_or_never();
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    assert!(matches!(
        observed.expect("shorter caller bound did not end the read"),
        Err(Error::Transport {
            outcome: Outcome::ReadFailed,
            failure: Some(TransportFailure::ResponseHeadersTimeout),
            ..
        })
    ));
}

#[tokio::test]
async fn injected_websocket_expiration_refuses_queued_work_and_keeps_late_attribution() {
    use binance_client::{RequestId, usdm::event_payloads::ApiPayload};
    use futures_util::{SinkExt, StreamExt};
    use tokio_websockets::{Message, ServerBuilder};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let clock = Arc::new(ManualClock::new());
    let accept = async {
        let (stream, _) = listener.accept().await.unwrap();
        ServerBuilder::new().accept(stream).await.unwrap().1
    };
    let connect =
        usdm::WsClient::connect(config().clock(clock.clone()).websocket_url(&url).unwrap());
    let (client, mut peer) = tokio::join!(connect, accept);
    let (client, mut events, driver) = client.unwrap();
    let order = usdm::ws_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new("fixture/deadline:2").unwrap());
    let due = clock.monotonic_now() + Duration::from_secs(1);
    let sent = client.new_order(&order, RequestId::new("sent").unwrap(), due);
    let queued = client.new_order(&order, RequestId::new("queued").unwrap(), due);
    let driver = driver.run();
    tokio::pin!(sent, queued, driver);
    assert!(sent.as_mut().now_or_never().is_none());
    tokio::select! {
        result = &mut driver => panic!("driver retired too early: {result:?}"),
        frame = peer.next() => {
            let frame = frame.unwrap().unwrap();
            let value = serde_json::from_slice::<serde_json::Value>(frame.as_payload()).unwrap();
            assert_eq!(value["id"], "sent");
        }
    }
    assert!(matches!(
        events.recv().await,
        Some(usdm::ApiEvent::Established(_))
    ));
    assert!(queued.as_mut().now_or_never().is_none());
    clock.advance(Duration::from_secs(1));
    assert!(driver.as_mut().now_or_never().is_none());
    let sent_error = sent
        .as_mut()
        .now_or_never()
        .expect("sent call did not expire")
        .unwrap_err();
    let queued_error = queued
        .as_mut()
        .now_or_never()
        .expect("queued call did not expire")
        .unwrap_err();
    assert_eq!(sent_error.outcome(), Some(Outcome::Unknown));
    assert_eq!(queued_error.outcome(), Some(Outcome::NotSent));
    peer.send(Message::text(
        r#"{"id":"sent","status":200,"result":{"orderId":42}}"#,
    ))
    .await
    .unwrap();
    tokio::select! {
        result = &mut driver => panic!("driver retired before late answer: {result:?}"),
        event = events.recv() => match event.unwrap() {
            usdm::ApiEvent::LateResponse { id, result, .. } => {
                assert_eq!(id.as_str(), "sent");
                let reply = result.unwrap();
                assert_eq!(reply.meta.client_order_ids["newClientOrderId"], "fixture/deadline:2");
                assert!(matches!(reply.data, ApiPayload::NewOrder(value) if value.order_id == 42));
            }
            other => panic!("late answer lost: {other:?}"),
        }
    }
    let close = client.close();
    let serve_close = async {
        let next = peer.next().await.unwrap().unwrap();
        assert!(next.is_close(), "unexpected second request");
        peer.flush().await.unwrap();
    };
    let (closed, retired, ()) = tokio::join!(close, &mut driver, serve_close);
    closed.unwrap();
    retired.unwrap();
    assert!(matches!(
        events.recv().await,
        Some(usdm::ApiEvent::Retired(_))
    ));
    assert!(events.recv().await.is_none());
}
