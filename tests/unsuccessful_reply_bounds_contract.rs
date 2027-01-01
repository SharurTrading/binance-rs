// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! An unsuccessful reply cannot make the client keep unbounded data, and one cut short by
//! the bound is reported as such, never as the venue's verdict.

#[cfg(test)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{
    ClientOrderId, Credentials, Decimal, Error, ExitReserve, Outcome, Symbol, TransportFailure,
    VenueFailure, WeightPools, spot, usdm,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use support::{FixedClock, HttpFixture, config, deadline};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

/// The documented bound on the body of a reply outside `2xx`.
const BODY: usize = 1024 * 1024;
/// The documented bound on each venue text kept from a failure.
const TEXT: usize = 4096;
/// The documented bound on the head of a WebSocket upgrade reply.
const HEAD: usize = 64 * 1024;

/// A documented USDⓈ-M refusal, which a mutation reports as `Rejected`.
const REFUSAL: &str = r#"{"code":-2019,"msg":"synthetic-secret-refusal"}"#;

/// A documented refusal padded with JSON whitespace, so every prefix past the envelope is
/// itself a complete documented refusal.
fn padded_refusal(size: usize) -> Vec<u8> {
    let mut body = REFUSAL.as_bytes().to_vec();
    body.resize(size, b' ');
    body
}

fn reply(head: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes =
        format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// Answers the nth request it receives with the nth scripted reply, over keep-alive
/// connections, and records which connection carried each request. A client may hang up
/// before taking a whole reply.
struct Venue {
    url: String,
    carried_by: Arc<Mutex<Vec<usize>>>,
    task: JoinHandle<()>,
}

impl Venue {
    async fn new(script: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let carried_by = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&carried_by);
        let task = tokio::spawn(async move {
            let mut script = script.into_iter();
            let mut connection = 0;
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                connection += 1;
                while read_request(&mut stream).await {
                    record.lock().unwrap().push(connection);
                    let bytes = script.next().expect("an unscripted request arrived");
                    if stream.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            }
        });
        Self {
            url,
            carried_by,
            task,
        }
    }

    fn finish(self) -> Vec<usize> {
        assert!(!self.task.is_finished(), "the fixture failed");
        self.task.abort();
        self.carried_by.lock().unwrap().clone()
    }
}

/// Read one request; `false` once the client has gone.
async fn read_request(stream: &mut TcpStream) -> bool {
    let mut wire = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let Ok(size @ 1..) = stream.read(&mut buffer).await else {
            return false;
        };
        wire.extend_from_slice(&buffer[..size]);
        let Some(end) = wire.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        let length = std::str::from_utf8(&wire[..end])
            .unwrap()
            .lines()
            .find_map(|line| {
                let line = line.to_ascii_lowercase();
                Some(line.strip_prefix("content-length: ")?.parse().unwrap())
            })
            .unwrap_or(0);
        if wire.len() >= end + 4 + length {
            return true;
        }
    }
}

fn client(url: &str) -> usdm::RestClient {
    usdm::RestClient::new(config().rest_url(url).unwrap()).unwrap()
}

fn order() -> usdm::rest_requests::NewOrder {
    usdm::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::new(1, 3))
        .new_client_order_id(ClientOrderId::new("fixture/bound:1").unwrap())
}

fn venue_failure(error: Error) -> VenueFailure {
    match error {
        Error::Venue(failure) => *failure,
        other => panic!("expected the venue's own answer: {other:?}"),
    }
}

/// The reply was refused for its size: no verdict, no text, and the headers kept.
fn too_large(error: &Error, status: u16, expected: Outcome) {
    assert!(!format!("{error:?} {error}").contains("synthetic-secret"));
    let Error::Transport {
        outcome,
        failure: Some(TransportFailure::ResponseBodyTooLarge),
        meta: Some(meta),
        ..
    } = error
    else {
        panic!("the oversized reply was not reported as one: {error:?}");
    };
    assert_eq!(*outcome, expected);
    assert_eq!(meta.status, status);
    assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 7);
}

#[tokio::test]
async fn an_oversized_refusal_leaves_a_mutation_unknown_however_it_is_framed() {
    let body = padded_refusal(BODY + 1);
    let head = "HTTP/1.1 400 fixture\r\nX-MBX-USED-WEIGHT-1M: 7\r\n";
    let mut until_close = format!("{head}Connection: close\r\n\r\n").into_bytes();
    until_close.extend_from_slice(&body);
    let mut chunked = format!("{head}Transfer-Encoding: chunked\r\n\r\n").into_bytes();
    for chunk in body.chunks(1000) {
        chunked.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        chunked.extend_from_slice(chunk);
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let declared = reply("400 fixture\r\nX-MBX-USED-WEIGHT-1M: 7", &body);
    for wire in [declared, chunked, until_close] {
        let venue = Venue::new(vec![wire]).await;
        let error = client(&venue.url)
            .new_order(&order(), deadline())
            .await
            .unwrap_err();
        too_large(&error, 400, Outcome::Unknown);
        let Error::Transport {
            client_order_ids, ..
        } = error
        else {
            panic!("checked above")
        };
        assert_eq!(client_order_ids["newClientOrderId"], "fixture/bound:1");
        assert_eq!(venue.finish(), [1], "an oversized reply was retried");
    }
}

#[tokio::test]
async fn an_oversized_reply_to_a_read_is_a_failed_read_at_every_unsuccessful_status() {
    for status in [302, 400, 404, 503] {
        let venue = Venue::new(vec![reply(
            &format!("{status} fixture\r\nX-MBX-USED-WEIGHT-1M: 7"),
            &padded_refusal(BODY + 1),
        )])
        .await;
        let error = client(&venue.url)
            .check_server_time(&usdm::rest_requests::CheckServerTime::new(), deadline())
            .await
            .unwrap_err();
        too_large(&error, status, Outcome::ReadFailed);
        venue.finish();
    }
}

#[tokio::test]
async fn a_declared_oversized_body_is_refused_before_it_arrives() {
    // The venue sends the refusal, declares a byte too many and then stalls.
    let fixture = HttpFixture::new(
        400,
        "X-MBX-USED-WEIGHT-1M: 7\r\n",
        REFUSAL,
        Some(BODY + 1),
        true,
    )
    .await;
    let error = client(&fixture.url)
        .new_order(&order(), deadline())
        .await
        .unwrap_err();
    too_large(&error, 400, Outcome::Unknown);
    fixture.finish().await;
}

#[tokio::test]
async fn a_documented_refusal_of_exactly_the_bound_keeps_its_verdict() {
    let venue = Venue::new(vec![reply("400 fixture", &padded_refusal(BODY))]).await;
    let error = client(&venue.url)
        .new_order(&order(), deadline())
        .await
        .unwrap_err();
    let failure = venue_failure(error);
    assert_eq!(failure.outcome, Outcome::Rejected);
    assert_eq!(failure.code, Some(-2019));
    assert!(!failure.text_truncated);
    let message = failure.message.unwrap();
    assert_eq!(message.expose_sensitive_text(), "synthetic-secret-refusal");
    assert!(!message.is_truncated());
    venue.finish();
}

#[tokio::test]
async fn a_refusal_body_cut_short_by_the_connection_is_not_a_refusal() {
    // Every byte of the documented refusal arrives, then the connection drops early.
    let fixture = HttpFixture::new(400, "", REFUSAL, Some(REFUSAL.len() + 1), false).await;
    let error = client(&fixture.url)
        .new_order(&order(), deadline())
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Transport {
                outcome: Outcome::Unknown,
                failure: Some(TransportFailure::ResponseBodyFailed),
                ..
            }
        ),
        "{error:?}"
    );
    fixture.finish().await;
}

#[tokio::test]
async fn overlong_venue_text_is_cut_and_marked_without_changing_the_verdict() {
    // The bound falls inside the two-byte character, which is left out whole.
    let text = format!("{}é{}", "m".repeat(TEXT - 1), "x".repeat(5000));
    let body = serde_json::json!({"code": -2019, "msg": text}).to_string();
    let venue = Venue::new(vec![reply("400 fixture", body.as_bytes())]).await;
    let error = client(&venue.url)
        .new_order(&order(), deadline())
        .await
        .unwrap_err();
    let failure = venue_failure(error);
    assert_eq!(failure.outcome, Outcome::Rejected);
    assert_eq!(failure.code, Some(-2019));
    assert!(failure.text_truncated);
    let message = failure.message.unwrap();
    assert!(message.is_truncated());
    assert_eq!(message.expose_sensitive_text(), "m".repeat(TEXT - 1));
    venue.finish();
}

#[tokio::test]
async fn a_successful_reply_has_no_such_bound() {
    let mut body = br#"{"serverTime":1700000001000}"#.to_vec();
    body.resize(BODY * 2, b' ');
    let venue = Venue::new(vec![reply("200 fixture", &body)]).await;
    let response = client(&venue.url)
        .check_server_time(&usdm::rest_requests::CheckServerTime::new(), deadline())
        .await
        .unwrap();
    assert_eq!(response.meta.status, 200);
    venue.finish();
}

#[tokio::test]
async fn bytes_left_unread_never_answer_the_next_request() {
    // The unread tail is a complete reply accepting an order nobody has sent yet.
    let forged = reply("200 forged", br#"{"orderId":666}"#);
    let mut body = padded_refusal(BODY * 4);
    for copy in body[BODY..].chunks_exact_mut(forged.len()) {
        copy.copy_from_slice(&forged);
    }
    let venue = Venue::new(vec![
        reply("400 fixture\r\nX-MBX-USED-WEIGHT-1M: 7", &body),
        reply("200 fixture", br#"{"orderId":7}"#),
    ])
    .await;
    let client = client(&venue.url);
    let error = client.new_order(&order(), deadline()).await.unwrap_err();
    too_large(&error, 400, Outcome::Unknown);
    let second = client.new_order(&order(), deadline()).await.unwrap();
    assert_eq!(second.data.order_id, 7);
    assert_eq!(venue.finish(), [1, 2], "the connection was reused");
}

#[tokio::test]
async fn an_oversized_rate_limit_reply_still_holds_the_pool() {
    let venue = Venue::new(vec![reply(
        "429 fixture\r\nX-MBX-USED-WEIGHT-1M: 7\r\nRetry-After: 2",
        &padded_refusal(BODY + 1),
    )])
    .await;
    let client = client(&venue.url);
    let error = client.new_order(&order(), deadline()).await.unwrap_err();
    too_large(&error, 429, Outcome::Unknown);
    let second = client.new_order(&order(), deadline()).await.unwrap_err();
    assert!(
        matches!(second, Error::Admission { retry_after } if retry_after == Duration::from_secs(2)),
        "{second:?}"
    );
    assert_eq!(venue.finish(), [1]);
}

#[tokio::test]
async fn the_position_mode_exchange_has_the_same_bound() {
    for (size, oversized) in [(BODY, false), (BODY + 1, true)] {
        let venue = Venue::new(vec![reply(
            "400 fixture\r\nX-MBX-USED-WEIGHT-1M: 7",
            &padded_refusal(size),
        )])
        .await;
        let owner = config().rest_url(&venue.url).unwrap();
        owner
            .set_exit_reserve(ExitReserve::default().request_weight(10_000))
            .unwrap();
        let error = usdm::RestClient::new(owner)
            .unwrap()
            .change_position_mode_for_recovery(
                &usdm::rest_requests::ChangePositionMode::new().dual_side_position("true"),
                deadline(),
            )
            .await
            .unwrap_err();
        if oversized {
            too_large(&error, 400, Outcome::Unknown);
        } else {
            assert_eq!(venue_failure(error).outcome, Outcome::Rejected);
        }
        venue.finish();
    }
}

fn spot_config() -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

#[tokio::test]
async fn an_oversized_binary_error_reply_is_refused_before_it_is_decoded() {
    let venue = Venue::new(vec![reply(
        "400 fixture\r\nX-MBX-USED-WEIGHT-1M: 7\r\nContent-Type: application/sbe",
        &vec![0; BODY + 1],
    )])
    .await;
    let error = spot::RestClient::new_sbe(spot_config().rest_url(&venue.url).unwrap())
        .unwrap()
        .time(&spot::rest_requests::Time::new(), deadline())
        .await
        .unwrap_err();
    too_large(&error, 400, Outcome::ReadFailed);
    venue.finish();
}

/// A cancel/replace whose cancel failed and whose new order filled `fills` times.
fn partly_replaced(fills: usize) -> String {
    let fill = serde_json::json!({"price": "4000.00000000", "qty": "1.00000000",
        "commission": "4.00000000", "commissionAsset": "USDT", "tradeId": 1_234_567_890_u64});
    serde_json::json!({
        "code": -2021,
        "msg": "Order cancel-replace partially failed.",
        "data": {
            "cancelResult": "FAILURE",
            "newOrderResult": "SUCCESS",
            "cancelResponse": {"code": -2011, "msg": "Unknown order sent."},
            "newOrderResponse": {
                "symbol": "BTCUSDT", "orderId": 11, "orderListId": -1,
                "clientOrderId": "fixture-new", "transactTime": 1_684_804_350_068_u64,
                "price": "0.00000000", "origQty": "9000.00000000",
                "executedQty": "9000.00000000", "origQuoteOrderQty": "0.00000000",
                "cummulativeQuoteQty": "36000000.00000000", "status": "FILLED",
                "timeInForce": "GTC", "type": "MARKET", "side": "BUY",
                "workingTime": 1_684_804_350_068_u64, "fills": vec![fill; fills],
                "selfTradePreventionMode": "NONE"
            }
        }
    })
    .to_string()
}

/// What a client makes of `body` as the `409` reply to a cancel/replace.
async fn replace_failure(body: &str) -> VenueFailure {
    let venue = Venue::new(vec![reply("409 fixture", body.as_bytes())]).await;
    let error = spot::RestClient::new(spot_config().rest_url(&venue.url).unwrap())
        .unwrap()
        .order_cancel_replace(
            &spot::rest_requests::OrderCancelReplace::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .side("BUY")
                .type_value("MARKET")
                .quantity(Decimal::new(9000, 0))
                .cancel_replace_mode("ALLOW_FAILURE")
                .cancel_order_id(3)
                .cancel_new_client_order_id(spot::ClientOrderId::new("fixture-cancel").unwrap())
                .new_client_order_id(spot::ClientOrderId::new("fixture-new").unwrap()),
            deadline(),
        )
        .await
        .unwrap_err();
    venue.finish();
    venue_failure(error)
}

#[tokio::test]
async fn a_partly_successful_replace_with_thousands_of_fills_stays_within_the_bound() {
    let failure = replace_failure(&partly_replaced(8000)).await;
    assert_eq!(failure.outcome, Outcome::Partial);
    assert_eq!(failure.partial.unwrap().legs["newOrder"].order_id, Some(11));
}

#[tokio::test]
async fn an_overlong_leg_identity_is_left_out_and_marked_never_cut() {
    for (length, kept) in [(TEXT, true), (TEXT + 1, false)] {
        let id = "i".repeat(length);
        let mut body: serde_json::Value = serde_json::from_str(&partly_replaced(1)).unwrap();
        for response in ["cancelResponse", "newOrderResponse"] {
            body["data"][response]["clientOrderId"] = id.as_str().into();
        }
        let failure = replace_failure(&body.to_string()).await;
        assert_eq!(format!("{failure:?}").contains("iiii"), kept);
        let partial = failure.partial.unwrap();
        for leg in partial.legs.values() {
            assert_eq!(leg.client_order_id.as_deref(), kept.then_some(id.as_str()));
            assert_eq!(leg.client_order_id_omitted, !kept);
        }
        // A refusal needs no identity. An acceptance that cannot be tied to one is unknown.
        assert_eq!(partial.legs["cancel"].outcome, Outcome::Rejected);
        let (leg, whole) = if kept {
            (Outcome::Accepted, Outcome::Partial)
        } else {
            (Outcome::Unknown, Outcome::Unknown)
        };
        assert_eq!(partial.legs["newOrder"].outcome, leg);
        assert_eq!(partial.legs["newOrder"].order_id, Some(11));
        assert_eq!(failure.outcome, whole);
    }
}

async fn upgrade_error(wire: Vec<u8>) -> (Error, Error) {
    let venue = Venue::new(vec![wire]).await;
    let config = spot_config()
        .websocket_url(&venue.url.replacen("http://", "ws://", 1))
        .unwrap();
    let first = spot::WsClient::connect(config.clone()).await.err().unwrap();
    let second = spot::WsClient::connect(config).await.err().unwrap();
    assert_eq!(venue.finish(), [1], "a held pool sent another upgrade");
    (first, second)
}

#[tokio::test]
async fn an_upgrade_reply_whose_head_never_ends_is_refused_with_the_evidence_received() {
    let evidence = "HTTP/1.1 429 fixture\r\nRetry-After: 2\r\nX-MBX-USED-WEIGHT-1M: 7\r\n";
    let filler = "x-filler: synthetic-secret\r\n".repeat(30);
    // One endless header, and the same after more headers than the upgrade codec reads.
    for prefix in [evidence.to_owned(), format!("{evidence}{filler}")] {
        let mut wire = format!("{prefix}x-endless: ").into_bytes();
        wire.resize(HEAD * 8, b'a');
        let (first, second) = upgrade_error(wire).await;
        assert!(!format!("{first:?}").contains("synthetic-secret"));
        let Error::Transport {
            outcome: Outcome::ReadFailed,
            failure: Some(failure),
            meta: Some(meta),
            ..
        } = first
        else {
            panic!("upgrade evidence was lost: {first:?}");
        };
        if prefix == evidence {
            assert_eq!(failure, TransportFailure::WebSocketHandshakeTooLarge);
        } else {
            // The codec refuses the reply at its own header limit first.
            assert_eq!(failure, TransportFailure::WebSocketHandshakeRejected);
        }
        assert_eq!(meta.status, 429);
        assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 7);
        assert!(
            matches!(second, Error::Admission { retry_after } if retry_after == Duration::from_secs(2)),
            "{second:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_upgrade_is_reported_without_reading_its_body() {
    let (first, _) = upgrade_error(reply(
        "418 fixture\r\nX-MBX-USED-WEIGHT-1M: 7",
        &vec![b'a'; BODY * 4],
    ))
    .await;
    assert!(
        matches!(
            first,
            Error::Transport {
                failure: Some(TransportFailure::WebSocketHandshakeRejected),
                ..
            }
        ),
        "{first:?}"
    );
}
