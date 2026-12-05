// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The pool hold observer is told of REST, SAPI and WebSocket API answers and of
//! holds of unknown length, and a stream handshake tells it nothing.
//!
//! Binance documents a `418` ban as lasting "from 2 minutes to 3 days" and offers no
//! other way to learn that one without timing has ended
//! (<https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#http-418>,
//! checked 2026-11-30). A caller that times the release itself observes the pool to
//! learn when a hold begins and when the venue answers again.

#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{HoldCause, HoldEvent, HoldObserver, WeightPools, spot, wallet};
use futures_util::{SinkExt, StreamExt};
use std::sync::{Arc, Mutex};
use support::{FixedClock, HttpFixture, deadline};
use tokio_websockets::{Limits, ServerBuilder};

/// Records every event the pool reports, in arrival order.
struct Recorder(Mutex<Vec<HoldEvent>>);

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }

    fn events(&self) -> Vec<HoldEvent> {
        self.0.lock().unwrap().clone()
    }
}

impl HoldObserver for Recorder {
    fn observe(&self, event: HoldEvent) {
        self.0.lock().unwrap().push(event);
    }
}

fn spot_config(pools: &WeightPools, fixture: &HttpFixture) -> spot::Config {
    spot::Config::with_pools(spot::Environment::Production, pools)
        .unwrap()
        .rest_url(&fixture.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
}

#[tokio::test]
async fn a_rest_ban_reports_held_and_a_later_answer_reports_answered() {
    let pools = WeightPools::new();
    let banned = HttpFixture::new(
        418,
        "",
        "{\"code\":-1003,\"msg\":\"fixture ban\"}",
        None,
        false,
    )
    .await;
    let venue = HttpFixture::new(200, "", "{\"serverTime\":1}", None, false).await;
    let config = spot_config(&pools, &banned);
    let recorder = Recorder::new();
    config.set_hold_observer(recorder.clone()).unwrap();
    let banned_client = spot::RestClient::new(config.clone()).unwrap();
    let request = spot::rest_requests::Time::new();

    assert!(banned_client.time(&request, deadline()).await.is_err());

    assert_eq!(recorder.events(), [HoldEvent::Held(HoldCause::Ban)]);

    // Released, the pool's next REST answer is reported as an answer.
    config.release_unknown_ban().unwrap();
    let released = spot::RestClient::new(spot_config(&pools, &venue)).unwrap();
    released.time(&request, deadline()).await.unwrap();

    assert_eq!(
        recorder.events(),
        [HoldEvent::Held(HoldCause::Ban), HoldEvent::Answered]
    );
    banned.finish().await;
    venue.finish().await;
}

#[tokio::test]
async fn a_sapi_answer_reports_answered_on_the_sapi_pool() {
    let fixture = HttpFixture::new(200, "", "{\"status\":0}", None, false).await;
    let config = wallet::Config::with_pools(&WeightPools::new())
        .unwrap()
        .rest_url(&fixture.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)));
    let recorder = Recorder::new();
    config.set_hold_observer(recorder.clone()).unwrap();
    let client = wallet::RestClient::new(config).unwrap();

    client
        .system_status(&wallet::rest_requests::SystemStatus::new(), deadline())
        .await
        .unwrap();

    assert_eq!(recorder.events(), [HoldEvent::Answered]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_stream_handshake_reports_the_observer_nothing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut peer = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap()
            .1;
        while let Some(message) = peer.next().await {
            if message.unwrap().is_close() {
                peer.flush().await.unwrap();
                break;
            }
        }
    });
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)));
    let recorder = Recorder::new();
    config.set_hold_observer(recorder.clone()).unwrap();
    let (client, mut events, driver) = spot::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();

    // No answer and no hold: a handshake is neither, and a socket reconnect must
    // not reset a caller's untimed-ban release backoff.
    assert_eq!(recorder.events(), []);
}
