// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed COIN-M Demo probes, one for each of the recordings
//! `demo-coinm-post-only-refusal` and `demo-coinm-algo-lifecycle` in `tests/fixtures`. They never
//! run in normal CI (`--ignored` only), need the operator's authorization and refuse to start
//! unless `TEST_PLACES_DEMO_ORDERS` is `1`, or beside an open order or a position.
//!
//! Each one keeps the order replies of its run and every user event, cancels and closes what it
//! opened on every path, and then writes a scrubbed recording dated by the run. Only after that
//! does it check what the venue answered. It fails unless the venue has shown that no order and
//! no position is left; that rule is in `tests/support/close_out.rs`.
//!
//! Normal CI runs both here from their first request to their verdict, without credentials,
//! against a loopback venue that also answers otherwise than recorded.

#![cfg(test)]

#[path = "support/close_out.rs"]
mod close_out;
#[allow(
    dead_code,
    reason = "shared with the USD-M probes; only COIN-M is probed here"
)]
#[path = "support/demo_holdings.rs"]
mod demo_holdings;
#[path = "support/loopback.rs"]
mod loopback;
#[path = "support/order_probe.rs"]
mod order_probe;
#[allow(
    dead_code,
    reason = "shared recorder; these probes use no WebSocket API"
)]
#[path = "support/recording.rs"]
mod recording;
#[path = "support/recording_folder.rs"]
mod recording_folder;

use binance_client::coinm::rest_requests::{
    CancelAlgoOrder, CancelOrder, CloseUserDataStream, IndexPriceAndMarkPrice, NewAlgoOrder,
    NewOrder, OpenAlgoOrders, StartUserDataStream, SymbolOrderBookTicker,
};
use binance_client::{
    ClientOrderId, Credentials, Decimal, Error, Outcome, Symbol, WeightPools, coinm,
};
use close_out::{PAUSE, close_out};
use demo_holdings::coinm_holdings;
use futures_util::{SinkExt, StreamExt};
use loopback::{Loopback, Reply, Request, json};
use recording::{INCOMPLETE_NOTE, Listener, QUIET, Recorder, Relay, Target, told};
use recording_folder::Folder;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_websockets::{Message, ServerBuilder};

const ENDPOINT: &str = "https://demo-dapi.binance.com";
const POST_ONLY_REFUSAL: &str = "demo-coinm-post-only-refusal";
const ALGO_LIFECYCLE: &str = "demo-coinm-algo-lifecycle";

/// The client ID of the order that each probe places.
const ORDER: &str = "capture/order";

/// Both probes use one operator account, so only one may run at a time.
static VENUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(20)
}

fn symbol() -> Symbol {
    Symbol::new("BTCUSD_PERP").expect("a symbol")
}

fn client_id(value: &str) -> ClientOrderId {
    ClientOrderId::new(value).expect("a client order ID")
}

/// Where a probe runs: on Demo, or offline on the loopback venue.
struct Site {
    config: coinm::Config,
    rest: String,
    /// The user stream, without the listen key that ends its path.
    stream: String,
    /// How long a cleanup waits between two reads.
    pause: Duration,
    /// How long the user stream must stay silent at the end.
    quiet: Duration,
}

impl Site {
    fn demo(credentials: Credentials) -> Self {
        let config = coinm::Config::new(coinm::Environment::Demo).expect("a configuration");
        Self {
            config: config.credentials(credentials),
            rest: ENDPOINT.to_owned(),
            stream: "wss://demo-dstream.binance.com/ws".to_owned(),
            pause: PAUSE,
            quiet: QUIET,
        }
    }

    fn client(&self, relay: &Relay) -> coinm::RestClient {
        let config = self.config.clone().rest_url(&relay.url);
        coinm::RestClient::new(config.expect("a loopback URL")).expect("a client")
    }
}

/// A run that has started on an account without an order or a position.
struct Run {
    recorder: Recorder,
    listener: Listener,
    relays: [Relay; 2],
    /// For the requests that the recording is about. Its open algo orders are recorded.
    client: coinm::RestClient,
    /// For the checks and the cleanup. Their reads are not recorded, because their number
    /// differs from run to run; an order that they send is.
    checks: coinm::RestClient,
}

impl Run {
    async fn begin(site: &Site) -> Result<Self, String> {
        let recorder = Recorder::default();
        let relay = recorder.rest_with(&site.rest, &["openAlgoOrders"]).await;
        let others = recorder.rest(&site.rest).await;
        let (client, checks) = (site.client(&relay), site.client(&others));
        let before = told(coinm_holdings(&checks, &symbol()).await)?;
        if !before.nothing() {
            return Err(format!("not ours to close: {before:?}"));
        }
        let started = checks
            .start_user_data_stream(&StartUserDataStream::new(), deadline())
            .await;
        let key = told(started)?.data.listen_key;
        let key = key.ok_or("the venue states no listen key")?;
        let url = format!("{}/{}", site.stream, key.as_str());
        Ok(Self {
            listener: recorder.listen(&url, site.quiet).await,
            recorder,
            relays: [relay, others],
            client,
            checks,
        })
    }

    /// Closes a position that the order opened: `side` is the one that closes it. Call this once
    /// the order is cancelled or refused.
    async fn close(&self, side: &str, pause: Duration) -> Result<(), String> {
        // `close_out` closes amounts above zero, and a short is stated below it.
        let sign = if side == "BUY" {
            Decimal::NEGATIVE_ONE
        } else {
            Decimal::ONE
        };
        let read = async || {
            let mut held = coinm_holdings(&self.checks, &symbol()).await?;
            for amount in held.positions.iter_mut().flatten() {
                *amount *= sign;
            }
            Ok(held)
        };
        let close = async |amount| {
            let order = NewOrder::new()
                .symbol(symbol())
                .side(side)
                .type_value("MARKET")
                .quantity(amount)
                .reduce_only("true")
                .new_client_order_id(client_id("capture/close"));
            self.checks.new_order(&order, deadline()).await.map(drop)
        };
        close_out(pause, read, close)
            .await
            .map_err(|left| format!("{left}, where a {side} closes an amount above zero"))
    }

    /// Takes the events still on their way and writes the recording, whatever the outcome.
    async fn end<T>(self, target: Target, outcome: Result<T, String>) -> Result<T, String> {
        let heard = self.listener.finish().await;
        let _ = self
            .checks
            .close_user_data_stream(&CloseUserDataStream::new(), deadline())
            .await;
        let outcome = outcome.and_then(|answer| heard.map(|()| answer));
        target
            .end_run(&self.recorder, self.relays, "coinm", ENDPOINT, outcome)
            .await
    }
}

/// A tick-sized price a thousandth above the best ask, so the order still crosses a book that
/// moved meanwhile. `PERCENT_PRICE` bounds a `BUY` from above, a few hundredths over the mark:
/// <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/common-definition>
fn taking_price(ask: Decimal) -> Decimal {
    (ask * Decimal::new(1_001, 3)).round_dp(1)
}

/// Half the mark price, which a stop that sells does not reach while the probe runs.
fn resting_trigger(mark: Decimal) -> Decimal {
    (mark / Decimal::TWO).round_dp(1)
}

/// A post-only order that would take. One contract is the smallest size.
fn taking_post_only(ask: Decimal) -> NewOrder {
    NewOrder::new()
        .symbol(symbol())
        .side("BUY")
        .type_value("LIMIT")
        .time_in_force("GTX")
        .quantity(Decimal::ONE)
        .price(taking_price(ask))
        .new_client_order_id(client_id(ORDER))
}

/// A stop that opens a short of one contract if it ever triggers.
fn resting_stop(mark: Decimal) -> NewAlgoOrder {
    NewAlgoOrder::new()
        .algo_type("CONDITIONAL")
        .symbol(symbol())
        .side("SELL")
        .type_value("STOP_MARKET")
        .quantity(Decimal::ONE)
        .trigger_price(resting_trigger(mark))
        .client_algo_id(client_id(ORDER))
}

/// Sends the post-only order. `Some` code means that the venue definitely refused it, `None`
/// that it took it. Any other answer is an error, and the order may then exist.
async fn send_post_only(client: &coinm::RestClient) -> Result<Option<i64>, Error> {
    let request = SymbolOrderBookTicker::new().symbol(symbol());
    let book = client
        .symbol_order_book_ticker(&request, deadline())
        .await?;
    let ask = book
        .data
        .iter()
        .find(|row| row.symbol.as_ref() == Some(&symbol()))
        .and_then(|row| row.ask_price)
        .filter(|ask| *ask > Decimal::ZERO)
        .ok_or(Error::Validation("the venue states no ask price"))?;
    match client.new_order(&taking_post_only(ask), deadline()).await {
        Ok(_) => Ok(None),
        Err(Error::Venue(refusal))
            if refusal.outcome == Outcome::Rejected && refusal.code.is_some() =>
        {
            Ok(refusal.code)
        }
        Err(unknown) => Err(unknown),
    }
}

async fn post_only_refusal(site: &Site, target: Target) -> Result<(), String> {
    let run = Run::begin(site).await?;
    let answer = send_post_only(&run.client).await;
    // A refused order does not exist. After any other answer it may rest, or have filled.
    if !matches!(answer, Ok(Some(_))) {
        let cancel = CancelOrder::new()
            .symbol(symbol())
            .orig_client_order_id(client_id(ORDER));
        let _ = run.checks.cancel_order(&cancel, deadline()).await;
    }
    let closed = run.close("SELL", site.pause).await;
    match run.end(target, closed.and(told(answer))).await? {
        Some(-5022) => Ok(()),
        Some(code) => Err(format!("-5022 was expected, and the venue said {code}")),
        None => Err("-5022 was expected, and the venue took the order".to_owned()),
    }
}

/// Places, lists and cancels the stop. Says whether the venue listed exactly the order that it
/// had taken, and cancelled that one.
async fn place_list_cancel(client: &coinm::RestClient) -> Result<bool, Error> {
    let request = IndexPriceAndMarkPrice::new().symbol(symbol());
    let prices = client
        .index_price_and_mark_price(&request, deadline())
        .await?;
    let mark = prices
        .data
        .iter()
        .find(|row| row.symbol.as_ref() == Some(&symbol()))
        .and_then(|row| row.mark_price)
        .filter(|mark| *mark > Decimal::ZERO)
        .ok_or(Error::Validation("the venue states no mark price"))?;
    let placed = client
        .new_algo_order(&resting_stop(mark), deadline())
        .await?
        .data
        .algo_id;
    let open = OpenAlgoOrders::new().symbol(symbol());
    let listed = client.open_algo_orders(&open, deadline()).await?.data;
    let cancel = CancelAlgoOrder::new().client_algo_id(client_id(ORDER));
    let cancelled = client.cancel_algo_order(&cancel, deadline()).await?.data;
    let listed: Vec<_> = listed.iter().map(|order| order.algo_id).collect();
    Ok(listed == [placed] && cancelled.algo_id == placed)
}

async fn algo_lifecycle(site: &Site, target: Target) -> Result<(), String> {
    let run = Run::begin(site).await?;
    let answer = place_list_cancel(&run.client).await;
    if answer.is_err() {
        let cancel = CancelAlgoOrder::new().client_algo_id(client_id(ORDER));
        let _ = run.checks.cancel_algo_order(&cancel, deadline()).await;
    }
    let closed = run.close("BUY", site.pause).await;
    if run.end(target, closed.and(told(answer))).await? {
        Ok(())
    } else {
        Err("the venue did not list and cancel the one order that it had taken".to_owned())
    }
}

/// Repeats `demo-coinm-post-only-refusal`: one `GTX` order that would take.
#[tokio::test]
#[ignore = "sends a Demo order; explicitly invoked only"]
async fn demo_coinm_post_only_refusal() -> Result<(), String> {
    let _venue = VENUE.lock().await;
    let site = Site::demo(order_probe::credentials());
    post_only_refusal(&site, Target::today(POST_ONLY_REFUSAL)?).await
}

/// Repeats `demo-coinm-algo-lifecycle`: a stop far below the market, listed and cancelled.
#[tokio::test]
#[ignore = "places a Demo algo order; explicitly invoked only"]
async fn demo_coinm_algo_lifecycle() -> Result<(), String> {
    let _venue = VENUE.lock().await;
    let site = Site::demo(order_probe::credentials());
    algo_lifecycle(&site, Target::today(ALGO_LIFECYCLE)?).await
}

/// What the loopback venue makes of the order of a probe.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Conduct {
    /// What the committed recording shows.
    AsRecorded,
    /// Takes the order, and answers with an order ID of the wrong type.
    Unreadable,
    /// Takes the order, and answers that what became of it is unknown.
    TimesOut,
    /// Takes the order and fills it at once.
    Fills,
    /// Takes the post-only order, which then rests.
    Rests,
    /// Takes the order and refuses every cancel.
    Keeps,
    /// Refuses the order for another reason than the recorded one.
    RefusesOtherwise,
    /// Takes the algo order and does not list it.
    ListsNothing,
    /// Takes the algo order and lists another one beside it.
    ListsAnother,
    /// Takes the algo order, and its answer to the cancel names another one.
    CancelsAnother,
    /// As `AsRecorded`, and the user stream ends once the order came.
    EndsTheStream,
}

/// An account on a loopback venue.
struct Account {
    conduct: Conduct,
    orders: usize,
    algo_orders: usize,
    position: i64,
    /// What the user stream sends; `None` ends it.
    events: mpsc::UnboundedSender<Option<String>>,
}

/// The algo order of the committed recording, and one that the probe did not place.
const ALGO_IDS: [&str; 2] = ["1000000000000001", "1000000000000002"];

/// The reply with this name in a committed recording, as if sent now: a recording may only hold
/// times near the day in its name.
fn recorded(run: &str, name: &str) -> String {
    let text = match run {
        POST_ONLY_REFUSAL => {
            include_str!("fixtures/demo-coinm-post-only-refusal-2026-12-24.json")
        }
        _ => include_str!("fixtures/demo-coinm-algo-lifecycle-2026-10-03.json"),
    };
    let recording: Value = serde_json::from_str(text).unwrap();
    let mut events = recording["events"].as_array().unwrap().iter();
    let event = events.find(|event| event["reply"] == name).unwrap();
    let now = jiff::Timestamp::now().as_millisecond().to_string();
    event["raw"]
        .as_str()
        .unwrap()
        .replace("1790996069407", &now)
}

/// The reply to an order of one contract, with the fields that the page gives it:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-order>
fn order(id: &Value, request: &Request, status: &str) -> Reply {
    let asked = |name: &str| request.parameters.get(name);
    let id_sent = asked("newClientOrderId").or(asked("origClientOrderId"));
    let kind = asked("type").map_or("LIMIT", String::as_str);
    let filled = if status == "FILLED" { "1" } else { "0" };
    let reply = json!({"clientOrderId": id_sent, "cumQty": filled, "executedQty": filled,
        "orderId": id, "origQty": "1", "price": asked("price").map_or("0", String::as_str),
        "reduceOnly": asked("reduceOnly").is_some(), "closePosition": false,
        "side": asked("side").map_or("BUY", String::as_str), "positionSide": "BOTH",
        "status": status, "stopPrice": "0", "symbol": "BTCUSD_PERP", "pair": "BTCUSD",
        "timeInForce": "GTX", "type": kind, "origType": kind,
        "updateTime": jiff::Timestamp::now().as_millisecond(), "workingType": "CONTRACT_PRICE",
        "priceProtect": false, "priceMatch": "NONE", "selfTradePreventionMode": "EXPIRE_MAKER"});
    json(&reply.to_string())
}

fn refused(status: u16, code: i64, message: &str) -> Reply {
    let body = json!({"code": code, "msg": message});
    (status, "application/json", body.to_string().into())
}

/// A definitive refusal that says nothing about a post-only order.
fn out_of_margin() -> Reply {
    refused(400, -2019, "Margin is insufficient.")
}

/// Binance documents status 408 for a backend that did not answer in time, and that this code
/// leaves the order's fate unknown:
/// <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/general-info>
/// and <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/error-code>.
fn timed_out() -> Reply {
    refused(
        408,
        -1007,
        "Timeout waiting for response from backend server.",
    )
}

impl Account {
    /// The change of an algo order, with the fields that tell one event from another. Nobody
    /// hears of it once the stream has ended.
    fn event(&self, status: &str) {
        let now = jiff::Timestamp::now().as_millisecond();
        let event = json!({"e": "ALGO_UPDATE", "T": now, "E": now,
            "o": {"caid": ORDER, "aid": 1_000_000_000_000_001_i64, "X": status}});
        let _ = self.events.send(Some(event.to_string()));
    }

    /// What follows from the order, once its own events are out.
    fn order_came(&self) {
        if self.conduct == Conduct::EndsTheStream {
            let _ = self.events.send(None);
        }
    }

    fn post_only(&mut self, request: &Request) -> Reply {
        match self.conduct {
            Conduct::Unreadable | Conduct::TimesOut | Conduct::Rests | Conduct::Keeps => {
                self.orders = 1;
            }
            Conduct::Fills => self.position = 1,
            Conduct::RefusesOtherwise => return out_of_margin(),
            _ => {
                self.order_came();
                let body = recorded(POST_ONLY_REFUSAL, "POST order");
                return (400, "application/json", body.into());
            }
        }
        match self.conduct {
            Conduct::Unreadable => order(&json!("1"), request, "NEW"),
            Conduct::TimesOut => timed_out(),
            Conduct::Fills => order(&json!(1), request, "FILLED"),
            _ => order(&json!(1), request, "NEW"),
        }
    }

    fn algo(&mut self) -> Reply {
        match self.conduct {
            Conduct::Fills => self.position = -1,
            Conduct::RefusesOtherwise => return out_of_margin(),
            _ => self.algo_orders = 1,
        }
        self.event("NEW");
        self.order_came();
        let body = recorded(ALGO_LIFECYCLE, "POST algoOrder");
        let [id, _] = ALGO_IDS;
        match self.conduct {
            Conduct::Unreadable => json(&body.replace(id, &format!("\"{id}\""))),
            Conduct::TimesOut => timed_out(),
            _ => json(&body),
        }
    }

    /// The open algo orders, once the probe has placed its own.
    fn listing(&self) -> String {
        let listing = recorded(ALGO_LIFECYCLE, "GET openAlgoOrders");
        match self.conduct {
            Conduct::ListsNothing => "[]".to_owned(),
            Conduct::ListsAnother => {
                let row = listing.trim_matches(['[', ']']);
                let [placed, other] = ALGO_IDS;
                format!("[{row},{}]", row.replace(placed, other))
            }
            _ => listing,
        }
    }

    fn answer(&mut self, request: &Request) -> Reply {
        let rows = |count: usize| vec![json!({"orderId": 1, "algoId": 1}); count];
        let row = match request.route.as_str() {
            "GET /dapi/v1/openOrders" => json!(rows(self.orders)),
            "GET /dapi/v1/openAlgoOrders" if self.algo_orders == 1 => {
                return json(&self.listing());
            }
            "GET /dapi/v1/openAlgoOrders" => json!([]),
            "GET /dapi/v1/positionRisk" => {
                json!([{"symbol": "BTCUSD_PERP", "positionSide": "BOTH",
                    "positionAmt": self.position.to_string()}])
            }
            "GET /dapi/v1/premiumIndex" => {
                json!([{"symbol": "BTCUSD_PERP", "markPrice": "50000.1"}])
            }
            "GET /dapi/v1/ticker/bookTicker" => {
                json!([{"symbol": "BTCUSD_PERP", "askPrice": "50000.1"}])
            }
            "POST /dapi/v1/listenKey" => json!({"listenKey": "synthetic-listen-key"}),
            "DELETE /dapi/v1/listenKey" => json!({}),
            "POST /dapi/v1/order" if request.parameters["type"] == "MARKET" => {
                assert_eq!(request.parameters["reduceOnly"], "true");
                self.position = 0;
                return order(&json!(2), request, "FILLED");
            }
            "POST /dapi/v1/order" => return self.post_only(request),
            "POST /dapi/v1/algoOrder" => return self.algo(),
            "DELETE /dapi/v1/order" | "DELETE /dapi/v1/algoOrder"
                if self.conduct == Conduct::Keeps || self.orders + self.algo_orders == 0 =>
            {
                return refused(400, -2011, "Unknown order sent.");
            }
            "DELETE /dapi/v1/order" => {
                self.orders = 0;
                return order(&json!(1), request, "CANCELED");
            }
            "DELETE /dapi/v1/algoOrder" => {
                self.algo_orders = 0;
                self.event("CANCELED");
                let body = recorded(ALGO_LIFECYCLE, "DELETE algoOrder");
                let [placed, other] = ALGO_IDS;
                return json(&match self.conduct {
                    Conduct::CancelsAnother => body.replace(placed, other),
                    _ => body,
                });
            }
            other => panic!("not a request of these probes: {other}"),
        };
        json(&row.to_string())
    }
}

/// A loopback venue that conducts itself like this, and how a probe reaches it.
struct Offline {
    site: Site,
    venue: Loopback,
    account: Arc<Mutex<Account>>,
}

impl Offline {
    async fn new(conduct: Conduct) -> Self {
        let (events, mut sent) = mpsc::unbounded_channel();
        let account = Arc::new(Mutex::new(Account {
            conduct,
            orders: 0,
            algo_orders: 0,
            position: 0,
            events,
        }));
        let shared = account.clone();
        let venue = Loopback::new(move |request| shared.lock().unwrap().answer(request)).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = format!("ws://{}/ws", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (_, mut peer) = ServerBuilder::new().accept(stream).await.unwrap();
            loop {
                tokio::select! {
                    Some(event) = sent.recv() => {
                        let Some(event): Option<String> = event else { return };
                        peer.send(Message::text(event)).await.unwrap();
                    }
                    message = peer.next() => if message.is_none() { return },
                }
            }
        });
        let config =
            coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new()).unwrap();
        let credentials = Credentials::hmac("synthetic-key", "synthetic-secret").unwrap();
        let site = Site {
            config: config.credentials(credentials),
            rest: venue.url.clone(),
            stream,
            pause: Duration::ZERO,
            quiet: Duration::from_millis(200),
        };
        Self {
            site,
            venue,
            account,
        }
    }

    /// The open orders, the open algo orders and the position.
    fn holds(&self) -> (usize, usize, i64) {
        let account = self.account.lock().unwrap();
        (account.orders, account.algo_orders, account.position)
    }

    /// The side and the size of each order that closed a position.
    fn closes(&self) -> Vec<(String, String)> {
        let orders = self.venue.asked("POST /dapi/v1/order");
        let closes = orders.iter().filter(|order| order["type"] == "MARKET");
        closes
            .map(|order| (order["side"].clone(), order["quantity"].clone()))
            .collect()
    }
}

/// The names of the recorded replies, and the recorded user events, each in order.
fn heard(recording: &Value) -> (Vec<&str>, Vec<Value>) {
    let events = recording["events"].as_array().unwrap();
    let replies = events.iter().filter_map(|event| event["reply"].as_str());
    let pushed = events.iter().filter(|event| event.get("reply").is_none());
    let pushed = pushed.map(|event| serde_json::from_str(event["raw"].as_str().unwrap()).unwrap());
    (replies.collect(), pushed.collect())
}

#[tokio::test]
async fn the_post_only_probe_records_the_refusal_and_nothing_else() {
    let offline = Offline::new(Conduct::AsRecorded).await;
    let folder = Folder::new("post-only", POST_ONLY_REFUSAL);
    let ended = post_only_refusal(&offline.site, folder.target()).await;
    assert_eq!(ended, Ok(()));
    let written = folder.written();
    let refusal = recorded(POST_ONLY_REFUSAL, "POST order");
    assert_eq!(
        written["events"],
        json!([{"reply": "POST order", "httpStatus": 400, "raw": refusal}])
    );
    assert_eq!(written.get("note"), None);
    let sent = offline.venue.asked("POST /dapi/v1/order");
    assert_eq!(sent.len(), 1);
    for (name, value) in [
        ("side", "BUY"),
        ("timeInForce", "GTX"),
        ("quantity", "1"),
        ("price", "50050.1"),
    ] {
        assert_eq!(sent[0][name], value, "{name}");
    }
}

/// The order has the terms that the committed recording shows, apart from the trigger price.
#[tokio::test]
async fn the_algo_probe_records_the_replies_of_its_recording_and_every_event() {
    let offline = Offline::new(Conduct::AsRecorded).await;
    let folder = Folder::new("algo", ALGO_LIFECYCLE);
    let ended = algo_lifecycle(&offline.site, folder.target()).await;
    assert_eq!(ended, Ok(()));
    let written = folder.written();
    let (replies, events) = heard(&written);
    assert_eq!(
        replies,
        ["POST algoOrder", "GET openAlgoOrders", "DELETE algoOrder"]
    );
    let statuses: Vec<_> = events.iter().map(|event| &event["o"]["X"]).collect();
    assert_eq!(statuses, ["NEW", "CANCELED"]);
    assert!(!folder.text().contains(ORDER));
    assert_eq!(written.get("note"), None);

    let sent: BTreeMap<_, _> = offline.venue.asked("POST /dapi/v1/algoOrder").remove(0);
    let shown: Value = serde_json::from_str(&recorded(ALGO_LIFECYCLE, "POST algoOrder")).unwrap();
    for (name, field) in [
        ("algoType", "algoType"),
        ("type", "orderType"),
        ("symbol", "symbol"),
        ("side", "side"),
        ("quantity", "quantity"),
    ] {
        assert_eq!(shown[field], sent[name], "{name}");
    }
    assert_eq!(sent["triggerPrice"], "25000.0");
    for absent in ["closePosition", "reduceOnly"] {
        assert!(!sent.contains_key(absent), "{absent}");
    }
}

#[derive(Clone, Copy, Debug)]
enum Probe {
    PostOnly,
    Algo,
}

impl Probe {
    const ALL: [Self; 2] = [Self::PostOnly, Self::Algo];

    /// Runs this probe and returns how it ended, with its recording if it wrote one.
    async fn run(self, offline: &Offline, test: &str) -> (Result<(), String>, Option<Value>) {
        let run = match self {
            Self::PostOnly => POST_ONLY_REFUSAL,
            Self::Algo => ALGO_LIFECYCLE,
        };
        let folder = Folder::new(test, run);
        let ended = match self {
            Self::PostOnly => post_only_refusal(&offline.site, folder.target()).await,
            Self::Algo => algo_lifecycle(&offline.site, folder.target()).await,
        };
        let written = folder.file().exists().then(|| folder.written());
        (ended, written)
    }
}

/// Neither answer says that there is no order: one cannot be read, and the other states a code
/// but not what became of the order. The answer is recorded and the order is taken off.
#[tokio::test]
async fn an_order_is_cancelled_unless_the_venue_definitely_refused_it() {
    for (probe, replies) in [
        (Probe::PostOnly, ["POST order", "DELETE order"]),
        (Probe::Algo, ["POST algoOrder", "DELETE algoOrder"]),
    ] {
        for (conduct, reason) in [
            (Conduct::Unreadable, "ResponseDecodeFailed"),
            (Conduct::TimesOut, "code: Some(-1007)"),
        ] {
            let offline = Offline::new(conduct).await;
            let (ended, written) = probe.run(&offline, "unanswered").await;
            let failure = ended.unwrap_err();
            assert!(failure.contains(reason), "{probe:?}: {failure}");
            let written = written.expect("a recording");
            assert_eq!(heard(&written).0, replies);
            assert_eq!(written["note"], INCOMPLETE_NOTE);
            assert_eq!(offline.holds(), (0, 0, 0), "{probe:?}, {conduct:?}");
            assert_eq!(offline.closes(), []);
        }
    }
}

/// The venue has changed what the committed recording shows. The new recording is complete, and
/// the probe says what changed.
#[tokio::test]
async fn a_probe_fails_once_the_venue_answers_otherwise_than_recorded() {
    let lifecycle = "the venue did not list and cancel the one order that it had taken";
    for (probe, conduct, change) in [
        (
            Probe::PostOnly,
            Conduct::RefusesOtherwise,
            "-5022 was expected, and the venue said -2019",
        ),
        (
            Probe::PostOnly,
            Conduct::Fills,
            "-5022 was expected, and the venue took the order",
        ),
        (Probe::Algo, Conduct::ListsNothing, lifecycle),
        (Probe::Algo, Conduct::ListsAnother, lifecycle),
        (Probe::Algo, Conduct::CancelsAnother, lifecycle),
    ] {
        let offline = Offline::new(conduct).await;
        let (ended, written) = probe.run(&offline, "changed").await;
        assert_eq!(ended, Err(change.to_owned()), "{conduct:?}");
        let written = written.expect("a recording");
        assert_eq!(written.get("note"), None, "{conduct:?}");
        assert_eq!(offline.holds(), (0, 0, 0), "{conduct:?}");
    }
}

/// The ask can rise above the price of the order before that arrives. The venue then takes the
/// order, and its answer is as clear as a refusal, but the order is there.
#[tokio::test]
async fn a_post_only_order_that_the_venue_leaves_open_is_cancelled() {
    let offline = Offline::new(Conduct::Rests).await;
    let (ended, written) = Probe::PostOnly.run(&offline, "rests").await;
    let taken = "-5022 was expected, and the venue took the order";
    assert_eq!(ended, Err(taken.to_owned()));
    let written = written.expect("a recording");
    assert_eq!(written.get("note"), None);
    assert_eq!(heard(&written).0, ["POST order", "DELETE order"]);
    assert_eq!(offline.holds(), (0, 0, 0));
    assert_eq!(offline.closes(), []);
}

/// Without its events a recording is not the complete one that the operator may commit.
#[tokio::test]
async fn a_user_stream_that_ends_before_the_run_fails_the_probe() {
    for (probe, statuses) in [(Probe::PostOnly, vec![]), (Probe::Algo, vec!["NEW"])] {
        let offline = Offline::new(Conduct::EndsTheStream).await;
        let (ended, written) = probe.run(&offline, "stream").await;
        let lost = "the user stream ended before the run did";
        assert_eq!(ended, Err(lost.to_owned()), "{probe:?}");
        let written = written.expect("a recording");
        assert_eq!(written["note"], INCOMPLETE_NOTE, "{probe:?}");
        let events = heard(&written).1;
        let heard: Vec<_> = events.iter().map(|event| &event["o"]["X"]).collect();
        assert_eq!(heard, statuses, "{probe:?}");
        assert_eq!(offline.holds(), (0, 0, 0), "{probe:?}");
    }
}

/// The buy opens a long and the stop a short. Each is closed once, by the opposite side.
#[tokio::test]
async fn a_position_that_the_order_opened_is_closed_on_either_side() {
    for (probe, side) in [(Probe::PostOnly, "SELL"), (Probe::Algo, "BUY")] {
        let offline = Offline::new(Conduct::Fills).await;
        let (ended, written) = probe.run(&offline, "fills").await;
        assert!(ended.is_err(), "{probe:?}");
        assert!(written.is_some(), "{probe:?}");
        assert_eq!(offline.holds(), (0, 0, 0), "{probe:?}");
        assert_eq!(offline.closes(), [(side.to_owned(), "1".to_owned())]);
    }
}

#[tokio::test]
async fn a_probe_says_so_while_its_order_stays_open_and_still_writes() {
    for (probe, open) in [(Probe::PostOnly, (1, 0, 0)), (Probe::Algo, (0, 1, 0))] {
        let offline = Offline::new(Conduct::Keeps).await;
        let (ended, written) = probe.run(&offline, "keeps").await;
        let left = ended.unwrap_err();
        assert!(left.starts_with("not proven empty"), "{probe:?}: {left}");
        assert_eq!(written.expect("a recording")["note"], INCOMPLETE_NOTE);
        assert_eq!(offline.holds(), open, "{probe:?}");
    }
}

/// The cleanup closes what it finds, so nothing of it may be the operator's.
#[tokio::test]
async fn no_probe_starts_beside_an_order_or_a_position() {
    for probe in Probe::ALL {
        for held in [(1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, -1)] {
            let offline = Offline::new(Conduct::AsRecorded).await;
            {
                let mut account = offline.account.lock().unwrap();
                (account.orders, account.algo_orders, account.position) = held;
            }
            let (ended, written) = probe.run(&offline, "beside").await;
            let refusal = ended.unwrap_err();
            assert!(refusal.starts_with("not ours"), "{probe:?}: {refusal}");
            assert_eq!(written, None);
            assert_eq!(offline.holds(), held, "{probe:?}");
        }
    }
}

/// On a tick of 0.1, the buy crosses the ask and stays within a hundredth of it; the trigger
/// stays far below the mark.
#[test]
fn the_prices_follow_the_market_on_its_tick() {
    for tenths in [200_001_i64, 466_375, 500_001, 1_234_567, 9_999_999] {
        let market = Decimal::new(tenths, 1);
        let (buy, trigger) = (taking_price(market), resting_trigger(market));
        for price in [buy, trigger] {
            assert!(price.normalize().scale() <= 1, "{price}");
        }
        assert!(
            market < buy && buy < market * Decimal::new(101, 2),
            "{market}"
        );
        assert!(trigger < market * Decimal::new(51, 2), "{market}");
    }
}
