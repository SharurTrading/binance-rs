// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What the Demo probes record reaches the disk in the order it arrived, as Binance wrote it,
//! and without the account's own values.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    reason = "synthetic protocol assertions"
)]

#[allow(dead_code, reason = "shared fixtures; only the HTTP one is used here")]
mod support;

#[allow(
    dead_code,
    reason = "shared recorder; the probes name their fixtures by date"
)]
#[path = "support/recording.rs"]
mod recording;

#[path = "support/recording_folder.rs"]
mod recording_folder;

use binance_client::usdm::{
    Config, Environment, RestClient, WsClient, rest_requests::QueryAlgoOrder, ws_requests,
};
use binance_client::{Credentials, RequestId, WeightPools};
use futures_util::{SinkExt, StreamExt};
use recording::{INCOMPLETE_NOTE, QUIET, Recorder, SCRUB_NOTE, Target, told};
use recording_folder::Folder;
use serde_json::{Value, json};
use std::time::Duration;
use support::{FixedClock, HttpFixture, deadline};
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

// Made-up values with the shape of real ones.
const ORDER: &str = "8389765519993908929";
const CLIENT: &str = "web_K7pQ2mXv9";
const ALIAS: &str = "TmXqRsAuVz";
const WALLET: &str = "18273.64550912";
const RUN: &str = "demo-gte-gtc-usdm";
const ENDPOINT: &str = "https://demo-fapi.binance.com";

fn frames() -> [String; 3] {
    let now = jiff::Timestamp::now().as_millisecond();
    [
        format!(
            r#"{{"orderId":{ORDER}, "symbol":"BTCUSDT","status":"NEW","clientOrderId":"{CLIENT}"}}"#
        ),
        format!(
            r#"{{"e":"ORDER_TRADE_UPDATE","T":{now},"E":{now},"i":"{ALIAS}","o":{{"s":"BTCUSDT","c":"{CLIENT}","S":"BUY","i":{ORDER}}}}}"#
        ),
        format!(
            r#"{{"e":"ACCOUNT_UPDATE","T":{now},"E":{now},"a":{{"B":[{{"a":"USDT","wb":"{WALLET}","cw":"0"}}],"P":[],"m":"ORDER"}}}}"#
        ),
    ]
}

fn assert_no_account_value(text: &str) {
    for value in [ORDER, CLIENT, ALIAS, WALLET] {
        assert!(!text.contains(value), "an account value survived");
    }
}

async fn assert_passes_the_check(test: &str, recorder: &Recorder) {
    let folder = Folder::new(test, RUN);
    folder
        .target()
        .end_run(recorder, [], "usdm", ENDPOINT, Ok(()))
        .await
        .unwrap();
    assert_no_account_value(&folder.text());
}

fn demo_client(url: &str) -> RestClient {
    RestClient::new(
        Config::with_pools(Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(url)
            .unwrap()
            .clock(std::sync::Arc::new(FixedClock(1_700_000_001_000)))
            .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap()),
    )
    .unwrap()
}

/// Field names in the order they are written.
fn names(frame: &str) -> Vec<&str> {
    frame
        .split('"')
        .skip(1)
        .step_by(2)
        .zip(frame.split('"').skip(2).step_by(2))
        .filter(|(_, after)| after.trim_start().starts_with(':'))
        .map(|(name, _)| name)
        .collect()
}

/// A loopback user stream that sends these frames and then stays open, or closes.
async fn user_stream(frames: Vec<String>, close: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws/<listenKey>", listener.local_addr().unwrap())
        .replace("<listenKey>", "synthetic-listen-key");
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut socket) = ServerBuilder::new().accept(stream).await.unwrap();
        for frame in frames {
            socket.send(Message::text(frame)).await.unwrap();
        }
        if close {
            socket.send(Message::close(None, "")).await.unwrap();
        }
        while socket.next().await.is_some() {}
    });
    url
}

#[tokio::test]
async fn a_run_is_written_in_arrival_order_with_stand_ins_and_never_twice() {
    let folder = Folder::new("run", RUN);
    let recorder = Recorder::default();
    let frames = frames();
    let url = user_stream(frames.to_vec(), false).await;
    let listener = recorder.listen(&url, Duration::from_millis(300)).await;
    listener.finish().await.unwrap();

    let (target, second) = (folder.target(), folder.target());
    target
        .end_run(&recorder, [], "usdm", ENDPOINT, Ok(()))
        .await
        .unwrap();

    let text = folder.text();
    assert_no_account_value(&text);
    let written = folder.written();
    assert_eq!(written["scrub"], SCRUB_NOTE);
    let raw: Vec<_> = written["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["raw"].as_str().unwrap())
        .collect();
    assert_eq!(raw.len(), frames.len());
    for (raw, sent) in raw.iter().zip(&frames) {
        assert_eq!(names(raw), names(sent));
        assert_eq!(raw.len(), sent.len());
    }
    let (reply, event): (Value, Value) = (
        serde_json::from_str(raw[0]).unwrap(),
        serde_json::from_str(raw[1]).unwrap(),
    );
    assert_eq!(reply["orderId"], event["o"]["i"]);
    assert_eq!(reply["clientOrderId"], event["o"]["c"]);

    assert!(Target::new(folder.file()).is_err());
    let again = second.end_run(&recorder, [], "usdm", ENDPOINT, Ok(()));
    assert!(again.await.is_err());
    assert_eq!(folder.text(), text);
}

#[test]
fn a_field_nobody_classified_stops_the_recording_without_showing_it() {
    let folder = Folder::new("unclassified", RUN);
    let raw = format!(r#"{{"orderId":{ORDER},"brandNewField":"{CLIENT}"}}"#);
    let error = folder
        .target()
        .save_with::<()>(
            json!({"credentialed":true,"scrub":SCRUB_NOTE,"endpoint":ENDPOINT,"events":[{"raw":raw}]}),
            Ok(()),
        )
        .unwrap_err();
    assert!(error.contains("$.events[0].raw.brandNewField"), "{error}");
    assert_no_account_value(&error);
    assert!(!folder.file().exists());
}

#[test]
fn a_credential_in_a_reply_is_not_written_and_not_shown() {
    let key = "aB3dE6gH".repeat(8);
    let mail = ["someone", "mail.binance.com"].join("@");
    let replies = [
        json!({"code":-1000,"msg":key}),
        json!({"code":-1000,"msg":"a1b2c3d4".repeat(8)}),
        json!({"code":-1000,"msg":mail}),
        json!({"symbol":key.to_uppercase()}),
    ];
    for reply in replies {
        let folder = Folder::new("credential", RUN);
        let error = folder
            .target()
            .save_with::<()>(
                json!({"credentialed":true,"scrub":SCRUB_NOTE,"endpoint":ENDPOINT,"events":[{"raw":reply.to_string()}]}),
                Ok(()),
            )
            .unwrap_err();
        for value in [key.as_str(), "a1b2c3d4a1b2", "someone", "AB3DE6GH"] {
            assert!(!error.contains(value), "the refusal shows a credential");
        }
        assert!(!folder.file().exists());
    }
}

/// The algo ID as text is a type change that the typed model refuses.
#[tokio::test]
async fn a_reply_the_client_cannot_read_is_recorded_before_the_run_fails() {
    let body = format!(r#"{{"algoStatus":"NEW","algoId":"{ORDER}"}}"#);
    let fixture = HttpFixture::new(200, "", &body, None, false).await;
    let folder = Folder::new("undecodable", RUN);
    let (target, recorder) = (folder.target(), Recorder::default());
    let relay = recorder.rest(&fixture.url).await;
    let client = demo_client(&relay.url);
    let request = QueryAlgoOrder::new().algo_id(7);
    let outcome = told(client.query_algo_order(&request, deadline()).await);
    let ended = target
        .end_run(&recorder, [relay], "usdm", ENDPOINT, outcome)
        .await;

    assert!(ended.unwrap_err().contains("ResponseDecodeFailed"));
    let text = folder.text();
    assert_no_account_value(&text);
    let written = folder.written();
    assert_eq!(written["note"], INCOMPLETE_NOTE);
    assert_eq!(
        written["events"],
        json!([{"reply":"GET algoOrder","httpStatus":200,
            "raw":r#"{"algoStatus":"NEW","algoId":"1000000000000000001"}"#}])
    );
    fixture.finish().await;
}

#[tokio::test]
async fn a_run_that_recorded_nothing_writes_nothing_and_keeps_its_failure() {
    let folder = Folder::new("nothing", RUN);
    let ended = folder
        .target()
        .end_run::<()>(
            &Recorder::default(),
            [],
            "usdm",
            ENDPOINT,
            Err("refused".into()),
        )
        .await;
    let error = ended.unwrap_err();
    assert!(error.contains("refused") && error.contains("nothing was recorded"));
    assert!(!folder.file().exists());
}

#[tokio::test]
async fn the_rest_relay_records_orders_funding_and_listings_but_no_other_call() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let recorder = Recorder::default();
    let relay = recorder.rest(&fixture.url).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for path in [
        "/fapi/v1/order/test",
        "/fapi/v1/time",
        "/dapi/v1/fundingInfo",
        "/fapi/v1/listenKey",
        "/fapi/v2/positionRisk",
        "/fapi/v1/exchangeInfo",
        "/fapi/v1/order?symbol=BTCUSDT",
    ] {
        let reply = client.get(format!("{}{path}", relay.url)).send().await;
        assert_eq!(reply.unwrap().status(), 200, "{path}");
    }
    relay.finish().await;
    fixture.finish().await;
    let events = recorder.events();
    let replies: Vec<_> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| &event["reply"])
        .collect();
    assert_eq!(
        replies,
        [
            "GET order/test",
            "GET fundingInfo",
            "GET exchangeInfo",
            "GET order"
        ]
    );
}

/// A cleanup lists the open algo orders as often as it needs to, so only the relay of the run
/// itself may keep that reply.
#[tokio::test]
async fn a_rest_relay_records_another_call_only_where_the_probe_names_it() {
    let fixture = HttpFixture::new(200, "", "[]", None, false).await;
    let recorder = Recorder::default();
    let run = recorder.rest_with(&fixture.url, &["openAlgoOrders"]).await;
    let cleanup = recorder.rest(&fixture.url).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for relay in [&cleanup, &run, &cleanup] {
        let url = format!("{}/dapi/v1/openAlgoOrders?symbol=BTCUSD_PERP", relay.url);
        assert_eq!(client.get(url).send().await.unwrap().status(), 200);
    }
    for relay in [run, cleanup] {
        relay.finish().await;
    }
    fixture.finish().await;
    assert_eq!(
        recorder.events(),
        json!([{"reply":"GET openAlgoOrders","httpStatus":200,"raw":"[]"}])
    );
}

#[test]
fn a_target_is_refused_before_the_probe_runs_when_its_name_is_not_declared() {
    let folder = Folder::new("undeclared", RUN);
    assert!(Target::new(folder.0.join("something-else-2027-02-03.json")).is_err());
}

#[test]
fn every_probe_writes_under_a_declared_name() {
    for run in [
        "demo-gte-gtc-usdm",
        "demo-gte-gtc-coinm",
        "demo-coinm-ws-order-echo",
        "demo-coinm-algo-lifecycle",
        "demo-coinm-post-only-refusal",
        "demo-spot-execution-reports",
        "usdm-cross-margin-account-update",
        "coinm-cross-margin-account-update",
        "demo-usdm-test-order",
        "demo-coinm-funding-info",
        "exchange-info",
    ] {
        let folder = Folder::new(run, RUN);
        assert!(
            Target::new(folder.0.join(format!("{run}-2027-02-03.json"))).is_ok(),
            "{run}"
        );
    }
}

#[tokio::test]
async fn a_user_stream_that_ends_early_is_not_a_complete_recording() {
    let recorder = Recorder::default();
    let url = user_stream(frames().to_vec(), true).await;
    let listener = recorder.listen(&url, QUIET).await;
    assert!(listener.finish().await.is_err());
}

#[tokio::test]
async fn the_rest_relay_passes_a_signed_request_on_once_and_records_the_reply_as_sent() {
    let body = format!(r#"{{"algoStatus":"NEW", "algoId":{ORDER}}}"#);
    let mut fixture =
        HttpFixture::new(200, "X-MBX-USED-WEIGHT-1M: 7\r\n", &body, None, false).await;
    let recorder = Recorder::default();
    let relay = recorder.rest(&fixture.url).await;
    let client = demo_client(&relay.url);
    let request = QueryAlgoOrder::new().algo_id(7);
    let reply = client.query_algo_order(&request, deadline()).await.unwrap();

    assert_eq!(reply.data.algo_id.to_string(), ORDER);
    let sent = fixture.requests.recv().await.unwrap();
    assert!(sent.starts_with("GET /fapi/v1/algoOrder?"), "{sent}");
    assert!(
        sent.to_lowercase()
            .contains("x-mbx-apikey: synthetic-api-key")
    );
    assert!(sent.contains("signature="));
    assert_eq!(fixture.connections_accepted(), 1);
    assert_eq!(
        recorder.events(),
        json!([{"reply":"GET algoOrder","httpStatus":200,"raw":body}])
    );
    assert_passes_the_check("rest", &recorder).await;
    relay.finish().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_lost_reply_stays_ambiguous_and_is_not_sent_again_by_the_relay() {
    let fixture = HttpFixture::new(200, "", "{}", Some(99), false).await;
    let recorder = Recorder::default();
    let relay = recorder.rest(&fixture.url).await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    let url = format!("{}/fapi/v1/order?symbol=BTCUSDT", relay.url);
    assert!(client.post(url).send().await.is_err());
    assert_eq!(fixture.connections_accepted(), 1);
    assert_eq!(recorder.events(), json!([]));
    relay.finish().await;
    fixture.finish().await;
}

#[tokio::test]
async fn the_websocket_relay_records_each_reply_under_the_method_it_answers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let venue = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut socket) = ServerBuilder::new().accept(stream).await.unwrap();
        let request = socket.next().await.unwrap().unwrap();
        let request: Value = serde_json::from_str(request.as_text().unwrap()).unwrap();
        let reply = format!(
            r#"{{"id":{},"status":200,"result":{{"orderId":{ORDER},"symbol":"BTCUSDT"}}}}"#,
            request["id"]
        );
        socket.send(Message::text(reply.clone())).await.unwrap();
        while socket.next().await.is_some() {}
        reply
    });
    let recorder = Recorder::default();
    let relay = recorder.websocket_api(&venue).await;
    let config = Config::with_pools(Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&relay.url)
        .unwrap()
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
    let (client, mut events, driver) = WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    let _ = events.recv().await;
    let order = client
        .query_order(
            &ws_requests::QueryOrder::new()
                .symbol(binance_client::Symbol::new("BTCUSDT").unwrap())
                .order_id(7),
            RequestId::new("made-up-request").unwrap(),
            deadline(),
        )
        .await;
    assert_eq!(order.unwrap().data.order_id.to_string(), ORDER);
    client.close().await.unwrap();
    driver.await.unwrap().unwrap();
    relay.finish().await;
    let reply = server.await.unwrap();
    assert_eq!(
        recorder.events(),
        json!([{"reply":"order.status","raw":reply}])
    );
    assert_passes_the_check("websocket", &recorder).await;
}

/// Accepts one WebSocket API session, sends these frames and then drops the connection, without
/// a closing handshake.
async fn api_that_drops(frames: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut socket) = ServerBuilder::new().accept(stream).await.unwrap();
        for frame in frames {
            socket.send(Message::text(frame)).await.unwrap();
        }
    });
    url
}

/// Spot sends the events of an account over the same connection as the replies. An event names
/// no request; only an error can come with an `id` of `null`.
#[tokio::test]
async fn the_websocket_relay_tells_a_spot_event_from_a_reply() {
    let event = r#"{"subscriptionId":0,"event":{"e":"executionReport","c":null}}"#;
    let refusal = r#"{"id":null,"status":400,"error":{"code":-1000,"msg":"unreadable"}}"#;
    let venue = api_that_drops(vec![event.to_owned(), refusal.to_owned()]).await;
    let recorder = Recorder::default();
    let relay = recorder.websocket_api(&venue).await;
    let mut client = recording::connect(&relay.url).await;
    for sent in [event, refusal] {
        let passed = client.next().await.unwrap().unwrap();
        assert_eq!(passed.as_text(), Some(sent));
    }
    relay.finish().await;
    assert_eq!(
        recorder.events(),
        json!([{"raw":event},{"reply":"unasked","raw":refusal}])
    );
}

/// A probe that waits for an event sends nothing meanwhile, so nothing else tells it.
#[tokio::test]
async fn a_client_of_the_websocket_relay_learns_that_binance_hung_up() {
    let venue = api_that_drops(Vec::new()).await;
    let relay = Recorder::default().websocket_api(&venue).await;
    let mut client = recording::connect(&relay.url).await;
    let end = tokio::time::timeout_at(deadline(), client.next()).await;
    let end = end.expect("the relay hides that the connection to Binance has ended");
    assert!(!matches!(end, Some(Ok(_))), "{end:?}");
    relay.finish().await;
}
