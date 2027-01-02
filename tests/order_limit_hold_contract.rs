// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Whom the retry timing of a refused request holds.
//!
//! Binance counts new orders for each account and requests for each address. Spot documents a
//! `Retry-After` for both limits. An order that is over the account's limit (`-1015`) therefore
//! holds the orders of that account alone. A request over the address' limit (`-1003`), a ban
//! (`418`) and a reply whose code cannot be read hold every client of the address, because the
//! next step there is a ban of the address. The other products' pages do not document the header
//! for the order limit, and a refusal without it holds nobody.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    AccountKey, Clock, Credentials, Decimal, Error, Outcome, RequestId, Symbol, TimeUnit,
    WeightPools, advanced_trading::portfolio_margin, coinm, margin, options, spot, usdm,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use support::deadline;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
    task::JoinHandle,
};
use tokio_websockets::{Message, ServerBuilder};

const NOW: u64 = 1_700_000_001_000;
const WAIT: Duration = Duration::from_secs(7);
const ORDER_LIMIT: &str = r#"{"code":-1015,"msg":"Too many new orders."}"#;
const ADDRESS_LIMIT: &str = r#"{"code":-1003,"msg":"Too many requests."}"#;

/// A clock the test moves, and that it can make unreadable.
struct TestClock {
    now: AtomicU64,
    broken: AtomicBool,
}

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: AtomicU64::new(NOW),
            broken: AtomicBool::new(false),
        })
    }
}

impl Clock for TestClock {
    fn now_millis(&self) -> Result<u64, Error> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(Error::Configuration("synthetic clock failure"));
        }
        Ok(self.now.load(Ordering::SeqCst))
    }
}

/// One scripted HTTP reply. The client's clock can fail as it is sent.
struct Reply {
    status: u16,
    headers: &'static str,
    body: String,
    /// Bytes that are announced and never sent.
    missing: usize,
    /// The body waits for this, and the headers are announced to the test.
    held: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
    breaks: Option<Arc<TestClock>>,
}

fn reply(status: u16, body: &str) -> Reply {
    Reply {
        status,
        headers: "Retry-After: 7\r\n",
        body: body.into(),
        missing: 0,
        held: None,
        breaks: None,
    }
}

/// A REST venue that sends its scripted replies in order, and then an order acknowledgment to
/// every further request.
struct Venue {
    url: String,
    script: Arc<Mutex<VecDeque<Reply>>>,
    received: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl Venue {
    async fn new(script: impl IntoIterator<Item = Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let script = Arc::new(Mutex::new(script.into_iter().collect::<VecDeque<_>>()));
        let received = Arc::new(AtomicU64::new(0));
        let (next, count) = (Arc::clone(&script), Arc::clone(&received));
        let task = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let next = Arc::clone(&next);
                let count = Arc::clone(&count);
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    while !complete(&request) {
                        assert!(stream.read_buf(&mut request).await.unwrap() > 0);
                    }
                    count.fetch_add(1, Ordering::SeqCst);
                    let scripted = next.lock().unwrap().pop_front();
                    let reply = scripted.unwrap_or(Reply {
                        headers: "",
                        ..reply(200, r#"{"symbol":"BTCUSDT","orderId":7,"clientOrderId":"caller-order","serverTime":1}"#)
                    });
                    if let Some(clock) = &reply.breaks {
                        clock.broken.store(true, Ordering::SeqCst);
                    }
                    let head = format!(
                        "HTTP/1.1 {} fixture\r\nConnection: close\r\nContent-Length: {}\r\n{}\r\n",
                        reply.status,
                        reply.body.len() + reply.missing,
                        reply.headers
                    );
                    stream.write_all(head.as_bytes()).await.unwrap();
                    if let Some((announced, release)) = reply.held {
                        stream.flush().await.unwrap();
                        announced.send(()).unwrap();
                        let _ = release.await;
                    }
                    // The caller may have given up.
                    let _ = stream.write_all(reply.body.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            url,
            script,
            received,
            task,
        }
    }

    fn then(&self, reply: Reply) {
        self.script.lock().unwrap().push_back(reply);
    }

    fn received(&self) -> u64 {
        self.received.load(Ordering::SeqCst)
    }
}

impl Drop for Venue {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn complete(request: &[u8]) -> bool {
    let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
        return false;
    };
    let head = std::str::from_utf8(&request[..end]).unwrap().to_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |length| length.parse::<usize>().unwrap());
    request.len() >= end + 4 + length
}

fn credentials() -> Credentials {
    Credentials::hmac("synthetic-key", "synthetic-secret").unwrap()
}

/// Two accounts behind one address.
struct Spot {
    clock: Arc<TestClock>,
    venue: Venue,
    own: spot::Config,
    other: spot::Config,
}

impl Spot {
    async fn new(script: impl IntoIterator<Item = Reply>) -> Self {
        let clock = TestClock::new();
        let venue = Venue::new(script).await;
        let pools = WeightPools::new();
        let config = |account: &str| {
            spot::Config::with_pools_for_account(
                spot::Environment::Demo,
                &pools,
                &AccountKey::new(account),
            )
            .unwrap()
            .rest_url(&venue.url)
            .unwrap()
            .clock(clock.clone())
            .credentials(credentials())
        };
        let (own, other) = (config("one"), config("two"));
        Self {
            clock,
            venue,
            own,
            other,
        }
    }

    async fn place(config: &spot::Config) -> Result<(), Error> {
        let order = spot::rest_requests::NewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(spot::ClientOrderId::new("caller-order").unwrap());
        let client = spot::RestClient::new(config.clone()).unwrap();
        client.new_order(&order, deadline()).await.map(drop)
    }

    async fn cancel(config: &spot::Config) -> Result<(), Error> {
        let cancel = spot::rest_requests::DeleteOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .order_id(7)
            .new_client_order_id(spot::ClientOrderId::new("caller-cancel").unwrap());
        let client = spot::RestClient::new(config.clone()).unwrap();
        client.delete_order(&cancel, deadline()).await.map(drop)
    }

    async fn read(config: &spot::Config) -> Result<(), Error> {
        let client = spot::RestClient::new(config.clone()).unwrap();
        let time = spot::rest_requests::Time::new();
        client.time(&time, deadline()).await.map(drop)
    }

    async fn replace(config: &spot::Config, mode: &str, exceeded: &str) -> Result<(), Error> {
        let replace = spot::rest_requests::OrderCancelReplace::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .cancel_replace_mode(mode)
            .order_rate_limit_exceeded_mode(exceeded)
            .cancel_orig_client_order_id(spot::ClientOrderId::new("old").unwrap())
            .cancel_new_client_order_id(spot::ClientOrderId::new("cancel").unwrap())
            .new_client_order_id(spot::ClientOrderId::new("new").unwrap());
        let client = spot::RestClient::new(config.clone()).unwrap();
        client
            .order_cancel_replace(&replace, deadline())
            .await
            .map(drop)
    }

    /// Only the orders of the first account wait, for as long as the venue said.
    async fn only_own_orders_wait(&self, case: &str) {
        waits(Self::place(&self.own).await, case);
        let sent = self.venue.received();
        Self::cancel(&self.own).await.unwrap_or_else(sends(case));
        Self::read(&self.own).await.unwrap_or_else(sends(case));
        Self::place(&self.other).await.unwrap_or_else(sends(case));
        Self::cancel(&self.other).await.unwrap_or_else(sends(case));
        assert_eq!(self.venue.received(), sent + 4, "{case}");
        self.clock.now.fetch_add(6999, Ordering::SeqCst);
        let last = Self::place(&self.own).await;
        assert!(
            matches!(last, Err(Error::Admission { retry_after }) if retry_after == Duration::from_millis(1)),
            "{case}: {last:?}"
        );
        self.clock.now.fetch_add(1, Ordering::SeqCst);
        Self::place(&self.own).await.unwrap_or_else(sends(case));
    }

    /// Every request of both accounts waits, and none reaches the venue.
    async fn everyone_waits(&self, case: &str) {
        let sent = self.venue.received();
        for config in [&self.own, &self.other] {
            waits(Self::place(config).await, case);
            waits(Self::cancel(config).await, case);
            waits(Self::read(config).await, case);
        }
        assert_eq!(self.venue.received(), sent, "{case}");
    }
}

fn sends(case: &str) -> impl Fn(Error) + '_ {
    move |error| panic!("{case}: this request does not wait: {error:?}")
}

fn waits(result: Result<(), Error>, case: &str) {
    let Err(error) = result else {
        panic!("{case}: this request has to wait")
    };
    assert!(
        matches!(error, Error::Admission { retry_after } if retry_after == WAIT),
        "{case}: {error:?}"
    );
    assert_eq!(error.outcome(), Some(Outcome::NotSent), "{case}");
}

fn refused(result: Result<(), Error>, status: u16, code: i64, case: &str) {
    let Err(Error::Venue(refusal)) = result else {
        panic!("{case}: {result:?}")
    };
    assert_eq!(refusal.status, status, "{case}");
    assert_eq!(refusal.code, Some(code), "{case}");
    assert_eq!(refusal.rates.retry_after, Some(WAIT), "{case}");
}

// --- REST ---

#[tokio::test]
async fn an_order_over_the_account_limit_holds_only_the_orders_of_that_account() {
    let spot = Spot::new([reply(429, ORDER_LIMIT)]).await;
    refused(Spot::place(&spot.own).await, 429, -1015, "place");
    spot.only_own_orders_wait("-1015").await;
}

#[tokio::test]
async fn a_request_over_the_address_limit_and_a_ban_hold_every_client() {
    for (status, body, code) in [
        (429, ADDRESS_LIMIT, -1003),
        (418, ADDRESS_LIMIT, -1003),
        (418, ORDER_LIMIT, -1015),
    ] {
        let case = format!("{status} {code}");
        let spot = Spot::new([reply(status, body)]).await;
        refused(Spot::place(&spot.own).await, status, code, &case);
        spot.everyone_waits(&case).await;
    }
}

/// Neither an unknown code nor a body that cannot be read proves that the address is fine.
#[tokio::test]
async fn a_refusal_whose_code_cannot_be_read_holds_every_client() {
    for (case, body, missing) in [
        ("no JSON", "<html></html>", 0),
        ("no code", "{}", 0),
        ("another code", r#"{"code":-1034,"msg":"synthetic"}"#, 0),
        ("code as text", r#"{"code":"-1015","msg":"synthetic"}"#, 0),
        ("truncated", ORDER_LIMIT, 1),
        ("empty", "", 0),
    ] {
        let refusal = Reply {
            missing,
            ..reply(429, body)
        };
        let spot = Spot::new([refusal]).await;
        Spot::place(&spot.own).await.unwrap_err();
        spot.everyone_waits(case).await;
    }
}

/// A read or a cancel places no order, so the limit of the orders cannot be its reason.
#[tokio::test]
async fn an_order_limit_stated_to_a_request_without_an_order_holds_every_client() {
    let spot = Spot::new([reply(429, ORDER_LIMIT)]).await;
    refused(Spot::cancel(&spot.own).await, 429, -1015, "cancel");
    spot.everyone_waits("cancel").await;
}

/// The code comes after the headers, and may never come.
#[tokio::test]
async fn every_client_waits_until_the_code_is_read() {
    for abandoned in [false, true] {
        let case = format!("abandoned {abandoned}");
        let (announce, announced) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let held = Reply {
            held: Some((announce, released)),
            ..reply(429, ORDER_LIMIT)
        };
        let spot = Spot::new([held]).await;
        let own = spot.own.clone();
        let order = tokio::spawn(async move { Spot::place(&own).await });
        announced.await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while Spot::read(&spot.other).await.is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        spot.everyone_waits(&case).await;
        if abandoned {
            order.abort();
            assert!(order.await.unwrap_err().is_cancelled());
            spot.everyone_waits(&case).await;
        } else {
            release.send(()).unwrap();
            refused(order.await.unwrap(), 429, -1015, &case);
            spot.only_own_orders_wait(&case).await;
        }
    }
}

/// Two accounts send at once. The address is refused to one of them, and the order limit of the
/// other does not lift that.
#[tokio::test]
async fn an_address_limit_stands_beside_an_order_limit_whichever_is_read_last() {
    for (first, last) in [(ORDER_LIMIT, ADDRESS_LIMIT), (ADDRESS_LIMIT, ORDER_LIMIT)] {
        let spot = Spot::new([]).await;
        let second_venue = Venue::new([]).await;
        let mut answers = Vec::new();
        for (venue, body, config) in [
            (&spot.venue, first, spot.own.clone()),
            (
                &second_venue,
                last,
                spot.other.clone().rest_url(&second_venue.url).unwrap(),
            ),
        ] {
            let (announce, announced) = oneshot::channel();
            let (release, released) = oneshot::channel();
            venue.then(Reply {
                held: Some((announce, released)),
                ..reply(429, body)
            });
            let order = tokio::spawn(async move { Spot::place(&config).await });
            answers.push((announced, release, order));
        }
        // Both requests were admitted, so both have their headers before a body is released.
        for (announced, _, _) in &mut answers {
            announced.await.unwrap();
        }
        for (_, release, order) in answers {
            release.send(()).unwrap();
            let answer = order.await.unwrap();
            assert!(matches!(answer, Err(Error::Venue(_))), "{answer:?}");
        }
        spot.everyone_waits(last).await;
    }
}

/// `CANCEL_ONLY` states the limit in the leg of the new order if the cancel succeeded. The
/// status is `429` for `STOP_ON_FAILURE` and `409` for `ALLOW_FAILURE`:
/// <https://developers.binance.com/en/docs/products/spot/rest-api#cancel-an-existing-order-and-send-a-new-order-trade>
#[tokio::test]
async fn a_cancel_replace_states_the_order_limit_in_its_leg() {
    let legs = |cancel: Value| {
        json!({"code": -2021, "msg": "Order cancel-replace partially failed.", "data": {
            "cancelResult": "SUCCESS", "newOrderResult": "FAILURE", "cancelResponse": cancel,
            "newOrderResponse": {"code": -1015, "msg": "Too many new orders."}}})
        .to_string()
    };
    let cancelled = legs(json!({"symbol": "BTCUSDT", "orderId": 9, "clientOrderId": "cancel"}));
    let limited = legs(json!({"code": -1003, "msg": "Too many requests."}));
    for (mode, status) in [("STOP_ON_FAILURE", 429), ("ALLOW_FAILURE", 409)] {
        let spot = Spot::new([reply(status, &cancelled)]).await;
        let answer = Spot::replace(&spot.own, mode, "CANCEL_ONLY").await;
        let Err(Error::Venue(partial)) = answer else {
            panic!("{mode}: the legs were lost")
        };
        assert_eq!(partial.outcome, Outcome::Partial, "{mode}");
        spot.only_own_orders_wait(mode).await;

        let spot = Spot::new([reply(status, &limited)]).await;
        let answer = Spot::replace(&spot.own, mode, "CANCEL_ONLY").await;
        assert!(matches!(answer, Err(Error::Venue(_))), "{answer:?}");
        spot.everyone_waits(mode).await;
    }
}

/// The reply to a cancel-replace whose cancel failed and whose new order was not attempted.
fn not_attempted(cancel_code: i64) -> Value {
    json!({"code": -2022, "msg": "Order cancel-replace failed.", "data": {
        "cancelResult": "FAILURE", "newOrderResult": "NOT_ATTEMPTED",
        "cancelResponse": {"code": cancel_code, "msg": "denied"}, "newOrderResponse": null}})
}

/// With `STOP_ON_FAILURE` and `CANCEL_ONLY`, an order that is already filled fails the cancel, and
/// the new order is not attempted. The
/// [table of results](https://developers.binance.com/en/docs/products/spot/rest-api#cancel-an-existing-order-and-send-a-new-order-trade)
/// has that pair with `429` over the order limit and with `400` within it. The page shows a body
/// only for the `400`. This test uses the same body for the `429`, where no code states a limit.
/// Without the pair or its `429`, the reply does not show which limit it is for.
#[tokio::test]
async fn a_cancel_replace_whose_cancel_failed_over_the_order_limit_holds_only_the_orders() {
    let replaced = async |status: u16, body: &Value| {
        let spot = Spot::new([reply(status, &body.to_string())]).await;
        let answer = Spot::replace(&spot.own, "STOP_ON_FAILURE", "CANCEL_ONLY").await;
        refused(answer, status, -2022, "not attempted");
        spot
    };
    let documented = replaced(429, &not_attempted(-2011)).await;
    documented.only_own_orders_wait("not attempted").await;

    let mut attempted = not_attempted(-2011);
    attempted["data"]["newOrderResult"] = json!("FAILURE");
    let mut cancelled = not_attempted(-2011);
    cancelled["data"]["cancelResult"] = json!("SUCCESS");
    let mut answered = not_attempted(-2011);
    answered["data"]["newOrderResponse"] = json!({"code": -2010, "msg": "denied"});
    let mut without_legs = not_attempted(-2011);
    without_legs["data"] = Value::Null;
    for (status, body) in [
        (400, not_attempted(-2011)),
        (429, not_attempted(-1003)),
        (429, attempted),
        (429, cancelled),
        (429, answered),
        (429, without_legs),
    ] {
        let spot = replaced(status, &body).await;
        spot.everyone_waits(&format!("{status} {body}")).await;
    }
}

/// The Margin page says that this refusal comes without `Retry-After`, and the Futures, Options
/// and Portfolio Margin pages do not mention the header.
#[tokio::test]
async fn an_order_limit_without_retry_timing_holds_nobody() {
    let spot = Spot::new([Reply {
        headers: "",
        ..reply(429, ORDER_LIMIT)
    }])
    .await;
    let refusal = Spot::place(&spot.own).await;
    assert!(matches!(refusal, Err(Error::Venue(_))), "{refusal:?}");
    for config in [&spot.own, &spot.other] {
        Spot::place(config).await.unwrap();
        Spot::cancel(config).await.unwrap();
    }
}

/// The venue still cancels for `CANCEL_ONLY`, and a client that is over its order limit may need
/// that cancel most.
#[tokio::test]
async fn a_cancel_replace_that_always_cancels_does_not_wait_for_the_order_limit() {
    let spot = Spot::new([reply(429, ORDER_LIMIT)]).await;
    Spot::place(&spot.own).await.unwrap_err();
    let waiting = Spot::replace(&spot.own, "ALLOW_FAILURE", "DO_NOTHING").await;
    waits(waiting, "DO_NOTHING");
    let sent = spot.venue.received();
    let replaced = Spot::replace(&spot.own, "ALLOW_FAILURE", "CANCEL_ONLY").await;
    assert!(
        !matches!(replaced, Err(Error::Admission { .. })),
        "{replaced:?}"
    );
    assert_eq!(spot.venue.received(), sent + 1);

    spot.venue.then(reply(429, ADDRESS_LIMIT));
    Spot::read(&spot.other).await.unwrap_err();
    let waiting = Spot::replace(&spot.own, "ALLOW_FAILURE", "CANCEL_ONLY").await;
    waits(waiting, "address");
}

/// Without a receipt time the delay starts once the clock can be read again, and the pool is
/// held for the clock until its caller releases it.
#[tokio::test]
async fn a_refusal_without_a_readable_clock_holds_the_same_requests_once_it_is_released() {
    for (body, code) in [(ORDER_LIMIT, -1015), (ADDRESS_LIMIT, -1003)] {
        let case = format!("{code}");
        let spot = Spot::new([]).await;
        spot.venue.then(Reply {
            breaks: Some(spot.clock.clone()),
            ..reply(429, body)
        });
        refused(Spot::place(&spot.own).await, 429, code, &case);
        spot.clock.now.fetch_add(60_000, Ordering::SeqCst);
        spot.clock.broken.store(false, Ordering::SeqCst);
        let held = Spot::read(&spot.other).await;
        assert!(matches!(held, Err(Error::ReceiptClockHold)), "{held:?}");
        spot.own.hold_control().release_all().unwrap();
        if code == -1015 {
            spot.only_own_orders_wait(&case).await;
        } else {
            spot.everyone_waits(&case).await;
        }
    }
}

/// The wait of an order limit starts with the next request of the account, also when that request
/// is one that does not wait for it. A request of another account does not start it.
#[tokio::test]
async fn an_order_limit_without_a_receipt_time_starts_with_the_next_request_of_its_account() {
    for first in ["cancel", "read", "CANCEL_ONLY"] {
        let spot = Spot::new([]).await;
        spot.venue.then(Reply {
            breaks: Some(spot.clock.clone()),
            ..reply(429, ORDER_LIMIT)
        });
        refused(Spot::place(&spot.own).await, 429, -1015, first);
        spot.clock.broken.store(false, Ordering::SeqCst);
        spot.own.hold_control().release_all().unwrap();
        Spot::cancel(&spot.other).await.unwrap();
        spot.clock.now.fetch_add(60_000, Ordering::SeqCst);
        let sent = spot.venue.received();
        let passed = match first {
            "cancel" => Spot::cancel(&spot.own).await,
            "read" => Spot::read(&spot.own).await,
            mode => Spot::replace(&spot.own, "ALLOW_FAILURE", mode).await,
        };
        assert!(
            !matches!(passed, Err(Error::Admission { .. })),
            "{passed:?}"
        );
        assert_eq!(spot.venue.received(), sent + 1, "{first}");
        spot.clock.now.fetch_add(6999, Ordering::SeqCst);
        let last = Spot::place(&spot.own).await;
        assert!(
            matches!(last, Err(Error::Admission { retry_after }) if retry_after == Duration::from_millis(1)),
            "{first}: {last:?}"
        );
        spot.clock.now.fetch_add(1, Ordering::SeqCst);
        Spot::place(&spot.own).await.unwrap_or_else(sends(first));
    }
}

/// An order the venue accepted, refused or half carried out is reported so, whatever this
/// client's clock does.
#[tokio::test]
async fn a_rest_answer_is_reported_without_a_readable_clock() {
    let partial = json!({"code": -2021, "msg": "partial", "data": {
        "cancelResult": "SUCCESS", "newOrderResult": "FAILURE",
        "cancelResponse": {"symbol": "BTCUSDT", "orderId": 9, "clientOrderId": "cancel"},
        "newOrderResponse": {"code": -2010, "msg": "denied"}}})
    .to_string();
    for (status, body, outcome) in [
        (400, r#"{"code":-2010,"msg":"denied"}"#, Outcome::Rejected),
        (409, partial.as_str(), Outcome::Partial),
        (500, r#"{"code":-1000,"msg":"unknown"}"#, Outcome::Unknown),
    ] {
        let spot = Spot::new([]).await;
        spot.venue.then(Reply {
            breaks: Some(spot.clock.clone()),
            headers: "X-MBX-USED-WEIGHT-1M: 17\r\n",
            ..reply(status, body)
        });
        let answer = if status == 409 {
            Spot::replace(&spot.own, "ALLOW_FAILURE", "CANCEL_ONLY").await
        } else {
            Spot::place(&spot.own).await
        };
        let Err(Error::Venue(refusal)) = answer else {
            panic!("{status}: {answer:?}")
        };
        assert_eq!(refusal.outcome, outcome, "{status}");
        assert_eq!(refusal.status, status);
        assert_eq!(refusal.rates.counters["x-mbx-used-weight-1m"], 17);
        assert_eq!(refusal.partial.is_some(), status == 409);
        spot.clock.broken.store(false, Ordering::SeqCst);
        let held = Spot::read(&spot.other).await;
        assert!(matches!(held, Err(Error::ReceiptClockHold)), "{held:?}");
    }
}

/// An accepted order weighs nothing, and its charge is given back. Without a receipt time the
/// client cannot tell whether that minute still runs, so the charge stays.
#[tokio::test]
async fn an_accepted_order_keeps_its_whole_weight_without_a_readable_clock() {
    for (broken, used) in [(false, 0), (true, 1)] {
        let spot = Spot::new([]).await;
        spot.venue.then(Reply {
            breaks: broken.then(|| spot.clock.clone()),
            headers: "",
            ..reply(
                200,
                r#"{"symbol":"BTCUSDT","orderId":7,"clientOrderId":"caller-order"}"#,
            )
        });
        Spot::place(&spot.own).await.unwrap();
        spot.clock.broken.store(false, Ordering::SeqCst);
        let usage = spot.own.pool_usage().unwrap();
        assert_eq!(usage.request_weight.used, used, "broken {broken}");
    }
}

/// A body that is lost after the clock failed reports its own loss, and the pool stays held.
#[tokio::test]
async fn a_lost_body_without_a_readable_clock_reports_the_body() {
    let spot = Spot::new([]).await;
    spot.venue.then(Reply {
        breaks: Some(spot.clock.clone()),
        missing: 1,
        ..reply(200, "{")
    });
    let lost = Spot::place(&spot.own).await;
    let Err(Error::Transport {
        outcome,
        failure,
        meta: Some(meta),
        ..
    }) = lost
    else {
        panic!("{lost:?}")
    };
    assert_eq!(outcome, Outcome::Unknown);
    assert_eq!(
        failure,
        Some(binance_client::TransportFailure::ResponseBodyFailed)
    );
    assert_eq!(meta.status, 200);
    spot.clock.broken.store(false, Ordering::SeqCst);
    let held = Spot::read(&spot.other).await;
    assert!(matches!(held, Err(Error::ReceiptClockHold)), "{held:?}");
}

/// The counts of this read belong to no known window, so they are reported and not recorded.
#[tokio::test]
async fn an_order_count_read_without_a_readable_clock_is_answered_and_not_recorded() {
    let spot = Spot::new([]).await;
    let counts = json!([{"rateLimitType": "ORDERS", "interval": "SECOND", "intervalNum": 10,
        "limit": 50, "count": 49}]);
    spot.venue.then(Reply {
        breaks: Some(spot.clock.clone()),
        headers: "",
        ..reply(200, &counts.to_string())
    });
    let client = spot::RestClient::new(spot.own.clone()).unwrap();
    let answer = client
        .rate_limit_order(&spot::rest_requests::RateLimitOrder::new(), deadline())
        .await
        .unwrap();
    assert_eq!(answer.data[0].count, Some(49));
    assert_eq!(answer.meta.rates.counters["x-mbx-order-count-10s"], 49);
    spot.clock.broken.store(false, Ordering::SeqCst);
    spot.own.hold_control().release_all().unwrap();
    for _ in 0..2 {
        Spot::place(&spot.own).await.unwrap();
    }
}

// --- the other products ---

/// Each page says that the order limit is counted for each account.
macro_rules! product {
    ($name:ident, $config:expr, $client:ty, $place:ident($order:expr), $cancel:ident($undo:expr)) => {
        #[tokio::test]
        async fn $name() {
            for (body, scoped) in [(ORDER_LIMIT, true), (ADDRESS_LIMIT, false)] {
                let venue = Venue::new([reply(429, body)]).await;
                let pools = WeightPools::new();
                let client = |account: &str| {
                    let config = $config(&pools, &AccountKey::new(account))
                        .unwrap()
                        .rest_url(&venue.url)
                        .unwrap()
                        .clock(TestClock::new())
                        .credentials(credentials());
                    <$client>::new(config).unwrap()
                };
                let (own, other) = (client("one"), client("two"));
                let first = own.$place(&$order, deadline()).await;
                assert!(matches!(first, Err(Error::Venue(_))), "{first:?}");
                waits(own.$place(&$order, deadline()).await.map(drop), body);
                let cancelled = own.$cancel(&$undo, deadline()).await.map(drop);
                let others = other.$place(&$order, deadline()).await.map(drop);
                if scoped {
                    for sent in [cancelled, others] {
                        assert!(!matches!(sent, Err(Error::Admission { .. })), "{sent:?}");
                    }
                    assert_eq!(venue.received(), 3);
                } else {
                    waits(cancelled, body);
                    waits(others, body);
                    assert_eq!(venue.received(), 1);
                }
            }
        }
    };
}

fn id() -> binance_client::ClientOrderId {
    binance_client::ClientOrderId::new("caller-order").unwrap()
}

product!(
    usdm_orders_wait_for_their_own_account,
    |pools, key| usdm::Config::with_pools_for_account(usdm::Environment::Demo, pools, key),
    usdm::RestClient,
    new_order(
        usdm::rest_requests::NewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(id())
    ),
    cancel_order(
        usdm::rest_requests::CancelOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .order_id(7)
    )
);

product!(
    coinm_orders_wait_for_their_own_account,
    |pools, key| coinm::Config::with_pools_for_account(coinm::Environment::Demo, pools, key),
    coinm::RestClient,
    new_order(
        coinm::rest_requests::NewOrder::new()
            .symbol(Symbol::new("BTCUSD_PERP").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(id())
    ),
    cancel_order(
        coinm::rest_requests::CancelOrder::new()
            .symbol(Symbol::new("BTCUSD_PERP").unwrap())
            .order_id(7)
    )
);

product!(
    options_orders_wait_for_their_own_account,
    |pools, key| options::Config::with_pools_for_account(options::Environment::Demo, pools, key),
    options::RestClient,
    new_order(
        options::rest_requests::NewOrder::new()
            .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
            .side("BUY")
            .type_value("LIMIT")
            .quantity(Decimal::ONE)
            .price(Decimal::ONE)
            .client_order_id(options::ClientOrderId::new("caller-order").unwrap())
    ),
    cancel_option_order(
        options::rest_requests::CancelOptionOrder::new()
            .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
            .order_id(options::OrderId::new(7))
    )
);

product!(
    portfolio_margin_orders_wait_for_their_own_account,
    portfolio_margin::Config::with_pools_for_account,
    portfolio_margin::RestClient,
    new_um_order(
        portfolio_margin::rest_requests::NewUmOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(id())
    ),
    cancel_um_order(
        portfolio_margin::rest_requests::CancelUmOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .order_id(7)
    )
);

/// A SAPI reply with its receipt time holds the endpoint for the account that the weight of a
/// Margin order counts for. Without one the delay is held like that of any other product.
#[tokio::test]
async fn margin_orders_wait_for_their_own_account_with_and_without_a_readable_clock() {
    for broken in [false, true] {
        let clock = TestClock::new();
        let venue = Venue::new([Reply {
            breaks: broken.then(|| clock.clone()),
            ..reply(429, ORDER_LIMIT)
        }])
        .await;
        let pools = WeightPools::new();
        let client = |account: &str| {
            let config = margin::Config::with_pools_for_account(&pools, &AccountKey::new(account))
                .unwrap()
                .rest_url(&venue.url)
                .unwrap()
                .clock(clock.clone())
                .credentials(credentials());
            let control = config.hold_control();
            let client = margin::RestClient::new(config).unwrap();
            let limits = json!([{"rateLimitType": "ORDERS", "interval": "SECOND",
                "intervalNum": 10, "limit": 100, "count": 0}]);
            client
                .observe_order_limits(&serde_json::from_value(limits).unwrap())
                .unwrap();
            (client, control)
        };
        let ((own, control), (other, _)) = (client("one"), client("two"));
        let order = margin::rest_requests::MarginAccountNewOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(margin::ClientOrderId::new("caller-order").unwrap());
        let cancel = margin::rest_requests::MarginAccountCancelOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .order_id(margin::OrderId::new(7));
        let first = own.margin_account_new_order(&order, deadline()).await;
        assert!(matches!(first, Err(Error::Venue(_))), "{first:?}");
        clock.broken.store(false, Ordering::SeqCst);
        assert_eq!(
            control.release_all().unwrap().receipt_clock().is_some(),
            broken
        );
        let again = own.margin_account_new_order(&order, deadline()).await;
        waits(again.map(drop), "own order");
        let cancelled = own.margin_account_cancel_order(&cancel, deadline()).await;
        let others = other.margin_account_new_order(&order, deadline()).await;
        assert!(!matches!(cancelled, Err(Error::Admission { .. })));
        assert!(!matches!(others, Err(Error::Admission { .. })));
        assert_eq!(venue.received(), 3);
    }
}

// --- the WebSocket API ---

/// `ErrorResponse` 100 inside `WebSocketResponse` 50, by the pinned SBE schema 3:6.
/// The text of a damaged one is longer than the reply. The one to a cancel-replace has a
/// `CancelReplaceOrderResponse` 307 as its data: the cancel failed with `-2011`, and the new
/// order was not attempted and has no response.
fn sbe_refusal(id: &str, refusal: Refusal, retry_after: u64) -> Message {
    let Refusal { status, code, .. } = refusal;
    let header = |block: u16, template: u16| [block, template, 3, 6].map(u16::to_le_bytes).concat();
    let mut legs = Vec::new();
    if refusal.replace() {
        let mut cancel = header(18, 100);
        cancel.extend((-2011_i16).to_le_bytes());
        cancel.extend([i64::MIN.to_le_bytes(); 2].concat());
        cancel.extend(0_u16.to_le_bytes());
        cancel.extend(0_u32.to_le_bytes());
        legs = header(2, 307);
        legs.extend([1, 2]);
        legs.extend(u16::try_from(cancel.len()).unwrap().to_le_bytes());
        legs.extend(cancel);
        legs.extend(0_u32.to_le_bytes());
    }
    let mut error = header(18, 100);
    error.extend(code.to_le_bytes());
    error.extend(i64::MIN.to_le_bytes());
    error.extend((retry_after * 1000).to_le_bytes());
    let length = if refusal.damaged { u16::MAX } else { 6 };
    error.extend(length.to_le_bytes());
    error.extend(b"denied");
    error.extend(u32::try_from(legs.len()).unwrap().to_le_bytes());
    error.extend(legs);
    let mut reply = header(3, 50);
    reply.push(0);
    reply.extend(status.to_le_bytes());
    reply.extend(19_u16.to_le_bytes());
    reply.extend(0_u16.to_le_bytes());
    reply.push(u8::try_from(id.len()).unwrap());
    reply.extend(id.as_bytes());
    reply.extend(u32::try_from(error.len()).unwrap().to_le_bytes());
    reply.extend(error);
    Message::binary(reply)
}

/// How a socket negotiated its replies, and what the venue sends.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wire {
    Json,
    /// JSON on a connection that asked for microseconds.
    JsonMicros,
    Sbe,
    /// JSON on a connection that negotiated SBE, which also asks for microseconds.
    JsonOnSbe,
}

#[derive(Clone, Copy, Debug)]
struct Refusal {
    status: u16,
    code: i16,
    wire: Wire,
    damaged: bool,
    /// Whether the clock fails as the reply is sent.
    broken: bool,
}

impl Refusal {
    /// Whether the order is a cancel-replace, whose cancel failed.
    fn replace(self) -> bool {
        self.code == -2022
    }
}

/// Refuse one order of the first account on one socket.
async fn refuse_on_socket(spot: &Spot, refusal: Refusal) {
    let Refusal {
        status,
        code,
        wire,
        damaged,
        broken,
    } = refusal;
    let replace = refusal.replace();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let clock = spot.clock.clone();
    let venue = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut peer) = ServerBuilder::new().accept(stream).await.unwrap();
        let frame = peer.next().await.unwrap().unwrap();
        let request: Value = serde_json::from_slice(frame.as_payload()).unwrap();
        let id = request["id"].as_str().unwrap();
        let until = NOW + 7000;
        let reply = if wire == Wire::Sbe {
            sbe_refusal(id, refusal, until)
        } else {
            let unit = if wire == Wire::Json { 1 } else { 1000 };
            let mut error = json!({"code": code, "msg": "denied", "data": {}});
            if replace {
                error = not_attempted(-2011);
            }
            error["data"]["retryAfter"] = json!(until * unit);
            Message::text(json!({"id": id, "status": status, "error": error}).to_string())
        };
        clock.broken.store(broken, Ordering::SeqCst);
        peer.send(reply).await.unwrap();
        while let Some(Ok(_)) = peer.next().await {}
    });
    let config = spot.own.clone().websocket_url(&url).unwrap();
    let connected = match wire {
        Wire::Json => spot::WsClient::connect(config).await,
        Wire::JsonMicros => spot::WsClient::connect(config.time_unit(TimeUnit::Microseconds)).await,
        Wire::Sbe | Wire::JsonOnSbe => spot::WsClient::connect_sbe(config).await,
    };
    let (client, mut events, driver) = connected.unwrap();
    let driver = tokio::spawn(driver.run());
    let id = RequestId::new("order").unwrap();
    let answer = if replace {
        let order = spot::ws_requests::OrderCancelReplace::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .cancel_replace_mode("STOP_ON_FAILURE")
            .order_rate_limit_exceeded_mode("CANCEL_ONLY")
            .cancel_orig_client_order_id(spot::ClientOrderId::new("old").unwrap())
            .cancel_new_client_order_id(spot::ClientOrderId::new("cancel").unwrap())
            .new_client_order_id(spot::ClientOrderId::new("new").unwrap());
        let answer = client.order_cancel_replace(&order, id, deadline()).await;
        answer.map(drop)
    } else {
        let order = spot::ws_requests::OrderPlace::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .new_client_order_id(spot::ClientOrderId::new("caller-order").unwrap());
        client.order_place(&order, id, deadline()).await.map(drop)
    };
    match answer {
        Err(Error::Venue(refusal)) if !damaged => {
            assert_eq!(refusal.code, Some(i64::from(code)));
        }
        Err(Error::Transport { .. }) if damaged => (),
        other => panic!("{other:?}"),
    }
    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    venue.await.unwrap();
    spot.clock.broken.store(false, Ordering::SeqCst);
    if broken {
        spot.own.hold_control().release_all().unwrap();
    }
}

#[tokio::test]
async fn a_websocket_order_over_the_account_limit_holds_only_the_orders_of_that_account() {
    for wire in [Wire::Json, Wire::JsonMicros, Wire::Sbe, Wire::JsonOnSbe] {
        for broken in [false, true] {
            for code in [-1015, -2022] {
                let refusal = Refusal {
                    status: 429,
                    code,
                    wire,
                    damaged: false,
                    broken,
                };
                let spot = Spot::new([]).await;
                refuse_on_socket(&spot, refusal).await;
                spot.only_own_orders_wait(&format!("{refusal:?}")).await;
            }
        }
    }
}

#[tokio::test]
async fn a_websocket_refusal_for_the_address_or_that_cannot_be_read_holds_every_client() {
    for broken in [false, true] {
        for (wire, status, code, damaged) in [
            (Wire::Json, 429, -1003, false),
            (Wire::Json, 418, -1015, false),
            (Wire::JsonMicros, 429, -1003, false),
            (Wire::JsonMicros, 418, -1015, false),
            (Wire::Sbe, 429, -1003, false),
            (Wire::Sbe, 418, -1015, false),
            (Wire::Sbe, 429, -1015, true),
            (Wire::JsonOnSbe, 429, -1003, false),
        ] {
            let refusal = Refusal {
                status,
                code,
                wire,
                damaged,
                broken,
            };
            let spot = Spot::new([]).await;
            refuse_on_socket(&spot, refusal).await;
            spot.everyone_waits(&format!("{refusal:?}")).await;
        }
    }
}
