// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed Spot Demo probe for the recording
//! `demo-spot-execution-reports` in `tests/fixtures`. It never runs in normal CI (`--ignored`
//! only), needs the operator's authorization and refuses to start unless
//! `TEST_PLACES_DEMO_ORDERS` is `1`, or beside an open BTCUSDT order.
//!
//! The recording is about the stop of a pair: a report that states no size, because the entry
//! that pays for the pair had yet to fill, and a report that names no client order ID, because
//! the venue ended the stop when the target filled. So the probe buys the smallest amount with a
//! pair that sells it again, and waits until the target has filled.
//!
//! It keeps every reply and user event of its connection, cancels and sells what is left on
//! every path, and then writes a scrubbed recording dated by the run. Only after that does it
//! check the two reports. It fails unless the venue has shown no open order and the BTC that the
//! account held before; that rule is in `tests/support/close_out.rs`.
//!
//! One thing it cannot clean up. When the target has filled only in part, the rest can be worth
//! less than the `NOTIONAL` filter lets a market order sell:
//! <https://developers.binance.com/en/docs/products/spot/filters#notional>. It then fails with the
//! amount that is left.
//!
//! Normal CI runs it here from its first request to its verdict, without credentials, against a
//! loopback venue that also reports otherwise than recorded.

#![cfg(test)]

#[path = "support/close_out.rs"]
mod close_out;
#[path = "support/loopback.rs"]
mod loopback;
#[path = "support/order_probe.rs"]
mod order_probe;
#[allow(
    dead_code,
    reason = "shared recorder; this probe uses the WebSocket API only"
)]
#[path = "support/recording.rs"]
mod recording;
#[path = "support/recording_folder.rs"]
mod recording_folder;
#[path = "support/spot_holdings.rs"]
mod spot_holdings;

use binance_client::spot::{
    self, ApiEvent, ApiEvents, ClientOrderId,
    enums::OrderStatus,
    event_payloads::UserPayload,
    rest_models::ExchangeInfoResponseSymbolsItemFiltersItem as Filter,
    rest_requests::ExchangeInfo,
    stream_models::ExecutionReportEvent,
    ws_requests::{OrderListPlaceOpoco, UserDataStreamSubscribeSignature},
};
use binance_client::{Credentials, Decimal, Error, RequestId, StatedIdentity, WeightPools};
use close_out::PAUSE;
use futures_util::{SinkExt, StreamExt};
use loopback::{Loopback, Reply, Request, json};
use recording::{INCOMPLETE_NOTE, QUIET, Recorder, Target, told};
use recording_folder::Folder;
use serde_json::{Value, json};
use spot_holdings::{begin, deadline, decimal, market, order_id, owned_cleanup, symbol};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_websockets::{Message, ServerBuilder};

const ENDPOINT: &str = "wss://demo-ws-api.binance.com/ws-api/v3";
const RUN: &str = "demo-spot-execution-reports";

/// How long the target may take to fill. The pair of the committed recording took 196 seconds.
const PATIENCE: Duration = Duration::from_mins(15);

/// Where the probe runs: on Demo, or offline on the loopback venue.
struct Site {
    /// With the endpoint for REST. The checks and the cleanup use it directly: what they do to
    /// an order is reported on the recorded connection.
    config: spot::Config,
    socket: String,
    patience: Duration,
    /// How long a cleanup waits between two reads.
    pause: Duration,
    /// How long the connection must bring nothing at the end.
    quiet: Duration,
}

impl Site {
    fn demo(credentials: Credentials) -> Self {
        let config = spot::Config::new(spot::Environment::Demo).expect("a configuration");
        Self {
            config: config.credentials(credentials),
            socket: ENDPOINT.to_owned(),
            patience: PATIENCE,
            pause: PAUSE,
            quiet: QUIET,
        }
    }
}

/// What the filters of BTCUSDT demand of an order.
struct Rules {
    step: Decimal,
    min_quantity: Decimal,
    min_notional: Decimal,
}

async fn rules(client: &spot::RestClient) -> Result<Rules, Error> {
    let request = ExchangeInfo::new().symbol(symbol());
    let listing = client.exchange_info(&request, deadline()).await?.data;
    let mut symbols = listing.symbols.unwrap_or_default().into_iter();
    let filters = symbols
        .find(|row| row.symbol.as_ref() == Some(&symbol()))
        .and_then(|row| row.filters)
        .ok_or(Error::Validation("the venue states no filters"))?;
    let lot = filters.iter().find_map(|filter| match filter {
        Filter::LotSize(lot) => Some((lot.step_size, lot.min_qty)),
        _ => None,
    });
    let notional = filters.iter().filter_map(|filter| match filter {
        Filter::Notional(rule) => Some(rule.min_notional),
        Filter::MinNotional(rule) => Some(rule.min_notional),
        _ => None,
    });
    let (step, min_quantity) = lot.ok_or(Error::Validation("the venue states no lot size"))?;
    Ok(Rules {
        step,
        min_quantity,
        min_notional: notional
            .max()
            .ok_or(Error::Validation("the venue states no least value"))?,
    })
}

/// The smallest amount to buy so that the filters still let the stop sell it. A commission can
/// come off the amount bought, and the venue then rounds the rest down to whole steps:
/// <https://developers.binance.com/en/docs/products/spot/faqs/opo>. One hundredth leaves room for
/// it. `None` if a filter is zero where it may not be.
fn smallest_entry(rules: &Rules, stop: Decimal) -> Option<Decimal> {
    let whole_steps = |amount: Decimal| Some(amount.checked_div(rules.step)?.ceil() * rules.step);
    let worth = rules.min_notional.checked_div(stop)?;
    let exit = whole_steps(worth.max(rules.min_quantity))?;
    whole_steps(exit.checked_div(decimal("0.99"))?)
}

/// What the order list is placed with.
struct Terms {
    quantity: Decimal,
    entry: Decimal,
    stop: Decimal,
    target: Decimal,
}

/// The entry is a hundredth above the market, so it fills at once. The target is two hundredths
/// of a percent above and the stop two percent below, so the target all but always fills first,
/// and soon. Prices are whole USDT, which fits any tick size.
fn terms(rules: &Rules, (bid, ask): (Decimal, Decimal)) -> Option<Terms> {
    let stop = (bid * decimal("0.98")).floor();
    Some(Terms {
        quantity: smallest_entry(rules, stop)?,
        entry: (ask * decimal("1.01")).ceil(),
        stop,
        target: (ask * decimal("1.0002")).floor() + Decimal::ONE,
    })
}

async fn plan(client: &spot::RestClient) -> Result<Terms, Error> {
    let rules = rules(client).await?;
    terms(&rules, market(client).await?).ok_or(Error::Validation("the filters allow no order"))
}

/// What a report states in `c`.
#[derive(Debug, PartialEq)]
enum Stated {
    /// Nothing, or null.
    Absent,
    /// A value that is no client order ID, such as an empty text.
    Invalid,
    Present,
}

/// How a report on the end of the stop states it.
#[derive(Debug, PartialEq)]
struct End {
    status: String,
    client_order_id: Stated,
    reason: Option<String>,
}

/// One entry with its pair, and what the venue has reported of it so far.
struct Pair {
    entry: ClientOrderId,
    stop: ClientOrderId,
    target: ClientOrderId,
    /// The size in each report on the stop while that was pending.
    pending: Vec<Option<Decimal>>,
    /// When the target had filled, by the clock of the venue, in milliseconds.
    sold: Option<i64>,
    /// Each report that the stop ended without a fill, and when it did, by the same clock.
    ends: Vec<(i64, End)>,
    /// The events that the client could not read.
    unread: Vec<Error>,
}

/// The client order ID that an order was placed under. When something else ends an order, this
/// is in `C`, and `c` is null or the ID of the cancel. `C` is empty otherwise.
fn placed_as(report: &ExecutionReportEvent) -> Option<&ClientOrderId> {
    let original = report.upper_c.as_ref().and_then(StatedIdentity::named);
    original.or_else(|| report.c.as_ref().and_then(StatedIdentity::named))
}

/// The status that a report states, with the reason if the order expired. The reason tells a
/// target that ended because the stop started to work from one that could not be placed:
/// <https://developers.binance.com/en/docs/products/spot/enums#expiry-reasons>
fn status_of(report: &ExecutionReportEvent) -> String {
    let status = report.upper_x.as_str();
    match &report.e_r {
        Some(reason) => format!("{status} ({reason})"),
        None => status.to_owned(),
    }
}

impl Pair {
    fn new() -> Self {
        Self {
            entry: order_id("entry"),
            stop: order_id("stop"),
            target: order_id("target"),
            pending: Vec::new(),
            sold: None,
            ends: Vec::new(),
            unread: Vec::new(),
        }
    }

    /// The venue sizes the pair itself, from what the entry bought. An entry that cannot fill
    /// whole is not to fill at all, because the filters may not let a part be sold again. The
    /// reply is to leave out the fills, whose prices a recording could not keep.
    fn order(&self, terms: &Terms) -> OrderListPlaceOpoco {
        OrderListPlaceOpoco::new()
            .symbol(symbol())
            .list_client_order_id(order_id("list"))
            .response_type("RESULT")
            .working_type("LIMIT")
            .working_side("BUY")
            .working_client_order_id(self.entry.clone())
            .working_price(terms.entry)
            .working_quantity(terms.quantity)
            .working_time_in_force("FOK")
            .pending_side("SELL")
            .pending_above_type("LIMIT_MAKER")
            .pending_above_client_order_id(self.target.clone())
            .pending_above_price(terms.target)
            .pending_below_type("STOP_LOSS")
            .pending_below_client_order_id(self.stop.clone())
            .pending_below_stop_price(terms.stop)
    }

    /// Takes one report in. An error once the target can no longer fill, or the stop fills. How
    /// else the stop ends is for [`Self::as_recorded`] to judge.
    fn hear(&mut self, report: &ExecutionReportEvent) -> Result<(), String> {
        let status = &report.upper_x;
        let over = matches!(
            status,
            OrderStatus::Canceled
                | OrderStatus::Rejected
                | OrderStatus::Expired
                | OrderStatus::ExpiredInMatch
        );
        let order = placed_as(report);
        if order == Some(&self.stop) {
            match status {
                OrderStatus::PendingNew => self.pending.push(report.q),
                OrderStatus::New => {}
                _ if over => {
                    let end = End {
                        status: status.as_str().to_owned(),
                        client_order_id: match &report.c {
                            None => Stated::Absent,
                            Some(id) if id.named().is_some() => Stated::Present,
                            Some(_) => Stated::Invalid,
                        },
                        reason: report.e_r.clone(),
                    };
                    self.ends.push((report.upper_t, end));
                }
                _ => return Err(format!("the stop is {}", status_of(report))),
            }
        } else if order == Some(&self.target) {
            if *status == OrderStatus::Filled {
                self.sold = Some(report.upper_t);
            }
            if over {
                return Err(format!("the target is {}", status_of(report)));
            }
        } else if order == Some(&self.entry) && over {
            return Err(format!("the entry is {}", status_of(report)));
        }
        Ok(())
    }

    /// Takes one event in, as [`Self::hear`] does a report. An event that the client cannot read
    /// is recorded, so the run goes on, and [`Self::all_read`] fails it at its end.
    fn take(&mut self, event: Option<ApiEvent>) -> Result<(), String> {
        match event {
            Some(ApiEvent::UserData {
                payload: UserPayload::ExecutionReport(report),
                ..
            }) => self.hear(&report),
            Some(ApiEvent::RecordLoss { error, .. }) => {
                self.unread.push(error);
                Ok(())
            }
            Some(ApiEvent::Established(_) | ApiEvent::Unknown { .. }) => Ok(()),
            Some(ApiEvent::UserData { payload, .. })
                if !matches!(payload, UserPayload::EventStreamTerminated(_)) =>
            {
                Ok(())
            }
            other => Err(format!("the connection is no use any more: {other:?}")),
        }
    }

    /// Places the list and listens until the target has filled and the stop has ended. It must
    /// not panic: the caller cleans up.
    ///
    /// The venue ends the stop because the target fills, so after that fill this waits for `quiet`
    /// only. A cleanup that came sooner could cancel the stop first. If no report names the end of
    /// the stop by then, the run is over all the same, and [`Self::as_recorded`] fails it.
    async fn run(
        &mut self,
        client: &spot::WsClient,
        events: &mut ApiEvents,
        terms: &Terms,
        site: &Site,
    ) -> Result<(), String> {
        // A request ID is scrubbed, so it may not be a part of any other text in the recording.
        let subscribe = UserDataStreamSubscribeSignature::new();
        let id = told(RequestId::new("capture-1"))?;
        told(
            client
                .user_data_stream_subscribe_signature(&subscribe, id, deadline())
                .await,
        )?;
        let id = told(RequestId::new("capture-2"))?;
        told(
            client
                .order_list_place_opoco(&self.order(terms), id, deadline())
                .await,
        )?;
        let end = Instant::now() + site.patience;
        while self.sold.is_none() {
            let Ok(event) = tokio::time::timeout_at(end, events.recv()).await else {
                return Err(format!(
                    "no report said in time that the target had filled; on the stop: {}; \
                     unread: {:?}",
                    self.ended(),
                    self.unread
                ));
            };
            self.take(event)?;
        }
        let end = Instant::now() + site.quiet;
        while self.ends.is_empty() {
            let Ok(event) = tokio::time::timeout_at(end, events.recv()).await else {
                break;
            };
            self.take(event)?;
        }
        Ok(())
    }

    /// Takes in what is still on its way, such as the reports on the orders of the cleanup, until
    /// nothing has come for this long. Fails if the connection ends before that, because the
    /// recording may then lack something.
    async fn settle(&mut self, events: &mut ApiEvents, quiet: Duration) -> Result<(), String> {
        let mut heard = Ok(());
        while let Ok(event) = tokio::time::timeout(quiet, events.recv()).await {
            let over = event.is_none();
            heard = heard.and(self.take(event));
            if over {
                break;
            }
        }
        heard
    }

    fn all_read(&self) -> Result<(), String> {
        if self.unread.is_empty() {
            Ok(())
        } else {
            Err(format!("unread: {:?}", self.unread))
        }
    }

    /// What the venue has reported of the end of the stop.
    fn ended(&self) -> String {
        if self.ends.is_empty() {
            return "no report that names its end".to_owned();
        }
        let ends: Vec<_> = self.ends.iter().map(|(_, end)| end).collect();
        format!("{ends:?}")
    }

    /// Whether the two reports are still what the committed recording shows.
    ///
    /// The cleanup cancels a stop that is still open, and the report on that looks like one on a
    /// stop that the venue has cancelled itself. But the cleanup starts only after `quiet`, so the
    /// times of the venue tell the two apart, also if a report comes late.
    fn as_recorded(&self, quiet: Duration) -> Result<(), String> {
        let recorded = End {
            status: "EXPIRED".to_owned(),
            client_order_id: Stated::Absent,
            reason: Some("OCO_TRIGGER".to_owned()),
        };
        let unsized_while_pending =
            !self.pending.is_empty() && self.pending.iter().all(Option::is_none);
        let expired = !self.ends.is_empty() && self.ends.iter().all(|(_, end)| *end == recorded);
        if unsized_while_pending && expired {
            return Ok(());
        }
        let first_end = self.ends.first().map(|(at, _)| *at);
        let lasted = self.sold.zip(first_end);
        let lasted = lasted.map(|(sold, ended)| i128::from(ended) - i128::from(sold));
        let late = if lasted >= Some(quiet.as_millis().cast_signed()) {
            format!(", still open {quiet:?} after the target had filled")
        } else {
            String::new()
        };
        Err(format!(
            "the reports on the stop changed: pending with sizes {:?}, then {}{late}",
            self.pending,
            self.ended()
        ))
    }
}

async fn record_pair(site: &Site, target: Target) -> Result<(), String> {
    let rest = told(spot::RestClient::new(site.config.clone()))?;
    let start = begin(&rest).await?;
    let terms = told(plan(&rest).await)?;
    let recorder = Recorder::default();
    let relay = recorder.websocket_api(&site.socket).await;
    let config = told(site.config.clone().websocket_url(&relay.url))?;
    let (client, mut events, driver) = told(spot::WsClient::connect(config).await)?;
    let driver = tokio::spawn(driver.run());
    let mut pair = Pair::new();
    let ran = pair.run(&client, &mut events, &terms, site).await;
    let closed = owned_cleanup(&rest, start, site.pause).await;
    let settled = pair.settle(&mut events, site.quiet).await;
    // This fails only if the connection has ended. `settled` says so if that was too soon.
    let _ = client.close().await;
    while events.recv().await.is_some() {}
    // The events already show that a driver ended too soon. Only its own error says why.
    let stopped = told(driver.await).and_then(told);
    // The first failure counts, and what is still held comes before all else.
    let outcome = [closed, stopped, ran, settled, pair.all_read()];
    let outcome = outcome.into_iter().collect::<Result<(), _>>();
    target
        .end_run(&recorder, [relay], "spot", ENDPOINT, outcome)
        .await?;
    pair.as_recorded(site.quiet)
}

/// Repeats `demo-spot-execution-reports`. It can take a quarter of an hour.
#[tokio::test]
#[ignore = "buys and sells on Demo; explicitly invoked only"]
async fn demo_spot_execution_reports() -> Result<(), String> {
    let site = Site::demo(order_probe::credentials());
    record_pair(&site, Target::today(RUN)?).await
}

/// What the loopback venue makes of the order list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Conduct {
    /// The entry fills, then the target, and the venue ends the stop.
    AsRecorded,
    /// As `AsRecorded`, but the pending stop has a size.
    SizesThePendingStop,
    /// As `AsRecorded`, without a report on the pending stop.
    SkipsThePendingStop,
    /// As `AsRecorded`, but the end of the stop has a client order ID of its own.
    NamesTheExpiry,
    /// As `AsRecorded`, but the end of the stop has an empty client order ID of its own.
    EmptiesTheExpiry,
    /// As `AsRecorded`, but the end of the stop has no client order ID at all.
    LeavesTheExpiryUnnamed,
    /// As `AsRecorded`, but the venue reports that it cancelled the stop.
    CancelsTheStop,
    /// As `CancelsTheStop`, but before the target fills, and with a client order ID.
    CancelsTheStopFirst,
    /// The entry fills. The venue cancels the stop, and the target rests.
    CancelsTheStopAlone,
    /// As `AsRecorded`, without a report on the end of the stop.
    SkipsTheExpiry,
    /// As `AsRecorded`, with an order ID of the wrong type in the end of the stop.
    GarblesTheExpiry,
    /// As `AsRecorded`, with an order ID of the wrong type in one report.
    GarblesAReport,
    /// As `AsRecorded`, with a list ID of the wrong type in the last event.
    GarblesTheLastEvent,
    /// As `AsRecorded`, but the connection ends before the last event.
    HangsUpBeforeTheLastEvent,
    /// The entry fills, then a part of the target, and the venue ends the stop.
    FillsTheTargetInPart,
    RefusesTheList,
    /// The entry cannot fill whole, which ends the list.
    LeavesTheEntry,
    /// The entry fills. The venue cannot place the target, which ends the stop.
    RefusesTheTarget,
    /// The entry fills, then the target, and the stop stays open.
    KeepsTheStop,
    /// The entry fills. The stop starts to work, which ends the target, and then fills.
    StopsOut,
    /// As `StopsOut`, but the report on the end of the target comes last.
    StopsOutFirst,
    /// As `StopsOutFirst`, and the stop fills in two parts.
    StopsOutInParts,
    /// The entry fills and the pair rests.
    Waits,
    /// As `Waits`, with a list ID of the wrong type in the reply.
    Garbles,
    /// As `Waits`, and the venue then ends the subscription.
    EndsTheEvents,
    /// As `Waits`, but the connection ends without a reply.
    HangsUp,
    /// As `Waits`, and every cancel is refused.
    Keeps,
}

/// An account on a loopback venue.
struct Account {
    conduct: Conduct,
    bitcoin: Decimal,
    /// The client order ID of each open order. A stop that the venue ends stays here until that
    /// report is sent, so that a cleanup which comes sooner cancels it.
    open: Vec<String>,
    /// The parameters of the list, once it came.
    list: Option<Value>,
    /// What the connection sends; `None` ends it.
    frames: mpsc::UnboundedSender<Option<String>>,
}

/// A report of the committed recording, as if sent now about this order.
fn report(recorded: usize, id: &str, kind: &str) -> Value {
    let text = include_str!("fixtures/demo-spot-execution-reports-2026-12-26.json");
    let recording: Value = serde_json::from_str(text).unwrap();
    let raw = recording["events"][recorded]["raw"].as_str().unwrap();
    let mut report: Value = serde_json::from_str(raw).unwrap();
    let now = jiff::Timestamp::now().as_millisecond();
    for time in ["E", "T", "O"] {
        report[time] = json!(now);
    }
    let name = if report["c"].is_null() { "C" } else { "c" };
    report[name] = json!(id);
    report["o"] = json!(kind);
    report
}

fn refused(code: i64, message: &str) -> Reply {
    let body = json!({"code": code, "msg": message});
    (400, "application/json", body.to_string().into())
}

/// The reply to a market order that sold this much, with the fields that the page gives a
/// `RESULT`: <https://developers.binance.com/en/docs/products/spot/rest-api#new-order-trade>
fn sale(id: &str, size: Decimal) -> Value {
    let now = jiff::Timestamp::now().as_millisecond();
    json!({"symbol": "BTCUSDT", "orderId": 9, "orderListId": -1, "clientOrderId": id,
        "transactTime": now, "price": "0.00000000", "origQty": size, "executedQty": size,
        "origQuoteOrderQty": "0.00000000", "cummulativeQuoteQty": size * Decimal::from(MARKET),
        "status": "FILLED", "timeInForce": "GTC", "type": "MARKET", "side": "SELL",
        "workingTime": now, "selfTradePreventionMode": "EXPIRE_MAKER"})
}

/// The price of BTC in USDT, and the least value of an order.
const MARKET: u32 = 50_000;
const LEAST: u32 = 5;

impl Account {
    /// Sends this frame, unless the connection has ended.
    fn send(&self, frame: &Value) {
        let _ = self.frames.send(Some(frame.to_string()));
    }

    fn push(&self, event: &Value) {
        self.send(&json!({"subscriptionId": 0, "event": event}));
    }

    /// Reports that the venue took an order of this size.
    fn accept(&self, id: &str, kind: &str, size: Decimal) {
        let mut event = report(0, id, kind);
        (event["q"], event["X"]) = (json!(size), json!("NEW"));
        self.push(&event);
    }

    /// Reports that an order expired for one of these reasons:
    /// <https://developers.binance.com/en/docs/products/spot/enums#expiry-reasons>
    fn expire(&self, id: &str, kind: &str, size: Decimal, reason: &str) {
        let mut event = report(1, id, kind);
        (event["q"], event["eR"]) = (json!(size), json!(reason));
        self.push(&event);
    }

    /// Reports the one fill of an order, and the balance after this change of it.
    fn fill(&mut self, id: &str, kind: &str, size: Decimal, price: &str, change: Decimal) {
        self.fill_part(id, kind, (size, size, size), price, change);
    }

    /// As [`Self::fill`] for one of several fills: the size of the order, of this fill, and of all
    /// fills so far.
    fn fill_part(
        &mut self,
        id: &str,
        kind: &str,
        (size, last, filled): (Decimal, Decimal, Decimal),
        price: &str,
        change: Decimal,
    ) {
        let mut event = report(0, id, kind);
        event["q"] = json!(size);
        (event["l"], event["z"]) = (json!(last), json!(filled));
        // A maker fills at its own price, so an amount here equals a price that was asked for.
        (event["p"], event["L"]) = (json!(price), json!(price));
        (event["n"], event["N"]) = (json!("0.00000012"), json!("BTC"));
        let status = if filled == size {
            "FILLED"
        } else {
            "PARTIALLY_FILLED"
        };
        (event["t"], event["x"], event["X"]) = (json!(70_001), json!("TRADE"), json!(status));
        self.push(&event);
        self.bitcoin += change;
        let balance = json!({"a": "BTC", "f": self.bitcoin, "l": "0.00000000"});
        self.push(
            &json!({"e": "outboundAccountPosition", "E": event["E"], "u": event["E"],
            "B": [balance]}),
        );
    }

    /// Reports the order list as a whole.
    fn list_is(&self, asked: &Value, status: &str) {
        let now = jiff::Timestamp::now().as_millisecond();
        let order = json!({"s": "BTCUSDT", "i": 1002, "c": asked["workingClientOrderId"]});
        let garbled = self.conduct == Conduct::GarblesTheLastEvent && status == "ALL_DONE";
        let list = if garbled { json!("1001") } else { json!(1001) };
        self.push(
            &json!({"e": "listStatus", "E": now, "s": "BTCUSDT", "g": list, "c": "OTO",
            "l": status, "L": status, "r": "NONE", "C": asked["listClientOrderId"], "T": now,
            "O": [order]}),
        );
    }

    fn rest(&mut self, request: &Request) -> Reply {
        let body = match request.route.as_str() {
            "GET /api/v3/account" => {
                json!({"balances": [{"asset": "BTC", "free": self.bitcoin, "locked": "0"}]})
            }
            "GET /api/v3/exchangeInfo" => json!({"symbols": [{"symbol": "BTCUSDT", "filters": [
                {"filterType": "LOT_SIZE", "minQty": "0.00001000", "maxQty": "9000.00000000",
                    "stepSize": "0.00001000"},
                {"filterType": "NOTIONAL", "minNotional": Decimal::from(LEAST),
                    "applyMinToMarket": true, "maxNotional": "9000000.00000000",
                    "applyMaxToMarket": false, "avgPriceMins": 5}
            ]}]}),
            "GET /api/v3/ticker/bookTicker" => {
                json!({"symbol": "BTCUSDT", "bidPrice": "50000.00", "bidQty": "1",
                    "askPrice": "50000.01", "askQty": "1"})
            }
            "GET /api/v3/openOrders" => {
                let rows = self.open.iter().enumerate();
                json!(
                    rows.map(|(number, _)| json!({"symbol": "BTCUSDT", "orderId": number}))
                        .collect::<Vec<_>>()
                )
            }
            "DELETE /api/v3/openOrders"
                if self.open.is_empty() || self.conduct == Conduct::Keeps =>
            {
                return refused(-2011, "Unknown order sent.");
            }
            "DELETE /api/v3/openOrders" => {
                for id in std::mem::take(&mut self.open) {
                    let mut event = report(1, &id, "STOP_LOSS");
                    (event["c"], event["x"]) = (json!("cancel"), json!("CANCELED"));
                    event["X"] = json!("CANCELED");
                    // Only an expired order states a reason.
                    event.as_object_mut().unwrap().remove("eR");
                    self.push(&event);
                }
                json!([])
            }
            "POST /api/v3/order" => {
                let order = &request.parameters;
                assert_eq!((&*order["side"], &*order["type"]), ("SELL", "MARKET"));
                let size = decimal(&order["quantity"]);
                if size * Decimal::from(MARKET) < Decimal::from(LEAST) {
                    return refused(-1013, "Filter failure: NOTIONAL");
                }
                let id = &order["newClientOrderId"];
                self.fill(id, "MARKET", size, "50000.00000000", -size);
                sale(id, size)
            }
            other => panic!("not a request of this probe: {other}"),
        };
        json(&body.to_string())
    }

    /// Answers a request on the connection, and reports what follows from it.
    fn socket(&mut self, request: &Value) {
        let id = &request["id"];
        if request["method"] == "userDataStream.subscribe.signature" {
            return self.send(&json!({"id": id, "status": 200, "result": {"subscriptionId": 0}}));
        }
        assert_eq!(request["method"], "orderList.place.opoco");
        let asked = request["params"].clone();
        self.list = Some(asked.clone());
        match self.conduct {
            Conduct::RefusesTheList => {
                return self.send(&json!({"id": id, "status": 400,
                    "error": {"code": -1013, "msg": "Filter failure: NOTIONAL"}}));
            }
            Conduct::HangsUp => self.frames.send(None).unwrap(),
            conduct => {
                let unreadable = conduct == Conduct::Garbles;
                let list = if unreadable {
                    json!("1001")
                } else {
                    json!(1001)
                };
                self.send(&placed(id, &list, &asked));
            }
        }
        self.trade(&asked);
    }

    /// The market falls. The stop starts to work and fills, which ends the target. The pages do not
    /// say which report comes first:
    /// <https://developers.binance.com/en/docs/products/spot/rest-api#new-order-list---oco-trade>
    fn stop_out(&mut self, stop: &str, target: &str, size: Decimal) {
        let part = decimal("0.00004");
        let fills = if self.conduct == Conduct::StopsOutInParts {
            vec![(size, part, part), (size, size - part, size)]
        } else {
            vec![(size, size, size)]
        };
        let target_first = self.conduct == Conduct::StopsOut;
        if target_first {
            self.expire(target, "LIMIT_MAKER", size, "OCO_TRIGGER");
        }
        for fill in fills {
            self.fill_part(stop, "STOP_LOSS", fill, "48999.00000000", -fill.1);
        }
        if !target_first {
            self.expire(target, "LIMIT_MAKER", size, "OCO_TRIGGER");
        }
    }

    /// What the venue does once the list is there.
    fn trade(&mut self, asked: &Value) {
        let text = |name: &str| asked[name].as_str().unwrap();
        let entry = text("workingClientOrderId");
        let stop = text("pendingBelowClientOrderId");
        let target = text("pendingAboveClientOrderId");
        let size = decimal(text("workingQuantity"));
        self.list_is(asked, "EXECUTING");
        let mut pending = report(0, stop, "STOP_LOSS");
        if self.conduct == Conduct::SizesThePendingStop {
            pending["q"] = json!("0.00011000");
        }
        if self.conduct != Conduct::SkipsThePendingStop {
            self.push(&pending);
        }
        let mut pending = report(0, target, "LIMIT_MAKER");
        if self.conduct == Conduct::GarblesAReport {
            pending["i"] = json!("1002");
        }
        self.push(&pending);
        let mut expired = report(1, stop, "STOP_LOSS");
        match self.conduct {
            Conduct::NamesTheExpiry => expired["c"] = json!("venue-1"),
            Conduct::EmptiesTheExpiry => expired["c"] = json!(""),
            Conduct::LeavesTheExpiryUnnamed => expired["C"] = json!(""),
            Conduct::GarblesTheExpiry => expired["i"] = json!("1005"),
            Conduct::CancelsTheStop
            | Conduct::CancelsTheStopFirst
            | Conduct::CancelsTheStopAlone => {
                (expired["x"], expired["X"]) = (json!("CANCELED"), json!("CANCELED"));
            }
            _ => {}
        }
        if self.conduct == Conduct::LeavesTheEntry {
            return self.expire(entry, "LIMIT", size, "UNFILLED_FOK_ORDER_EXPIRED");
        }
        // Less a commission of a tenth of a percent, and then in whole lots.
        let bought = size * decimal("0.999");
        let exit = bought.trunc_with_scale(5);
        self.fill(entry, "LIMIT", size, "50000.01000000", bought);
        self.accept(stop, "STOP_LOSS", exit);
        let price = text("pendingAbovePrice");
        match self.conduct {
            Conduct::FillsTheTargetInPart => {
                let part = decimal("0.00004");
                self.fill_part(target, "LIMIT_MAKER", (exit, part, part), price, -part);
                self.push(&expired);
                self.open = vec![target.to_owned()];
            }
            Conduct::RefusesTheTarget => {
                self.expire(target, "LIMIT_MAKER", exit, "REJECTED");
                self.push(&expired);
            }
            Conduct::CancelsTheStopAlone => {
                self.push(&expired);
                self.open = vec![target.to_owned()];
            }
            Conduct::CancelsTheStopFirst => {
                expired["c"] = json!("venue-1");
                self.push(&expired);
                self.fill(target, "LIMIT_MAKER", exit, price, -exit);
                self.open = vec![stop.to_owned()];
                self.list_is(asked, "ALL_DONE");
            }
            Conduct::StopsOut | Conduct::StopsOutFirst | Conduct::StopsOutInParts => {
                self.stop_out(stop, target, exit);
            }
            Conduct::Waits
            | Conduct::Garbles
            | Conduct::EndsTheEvents
            | Conduct::HangsUp
            | Conduct::Keeps => self.open = vec![stop.to_owned(), target.to_owned()],
            _ => {
                self.fill(target, "LIMIT_MAKER", exit, price, -exit);
                if self.conduct != Conduct::SkipsTheExpiry {
                    self.open = vec![stop.to_owned()];
                }
                if !matches!(
                    self.conduct,
                    Conduct::SkipsTheExpiry | Conduct::KeepsTheStop
                ) {
                    self.push(&expired);
                }
                if self.conduct == Conduct::HangsUpBeforeTheLastEvent {
                    let _ = self.frames.send(None);
                }
                self.list_is(asked, "ALL_DONE");
            }
        }
        if self.conduct == Conduct::EndsTheEvents {
            self.push(&json!({"e": "eventStreamTerminated", "E": expired["E"]}));
        }
    }
}

/// The reply to the order list, with the fields that the page gives a `RESULT`:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place-opoco>
fn placed(id: &Value, list: &Value, asked: &Value) -> Value {
    let now = jiff::Timestamp::now().as_millisecond();
    let names = ["working", "pendingBelow", "pendingAbove"];
    let ids = names.map(|name| &asked[format!("{name}ClientOrderId")]);
    let orders = ids.map(|id| json!({"symbol": "BTCUSDT", "orderId": 1002, "clientOrderId": id}));
    let reports = ids.map(|id| {
        json!({"symbol": "BTCUSDT", "orderId": 1002, "orderListId": list, "clientOrderId": id,
            "transactTime": now, "price": "50501.00000000", "executedQty": "0.00012000",
            "origQuoteOrderQty": "0.00000000", "cummulativeQuoteQty": "6.00000120",
            "status": "FILLED", "timeInForce": "FOK", "type": "LIMIT", "side": "BUY",
            "workingTime": -1, "selfTradePreventionMode": "EXPIRE_MAKER"})
    });
    json!({"id": id, "status": 200, "result": {"orderListId": list, "contingencyType": "OTO",
        "listStatusType": "EXEC_STARTED", "listOrderStatus": "EXECUTING",
        "listClientOrderId": asked["listClientOrderId"], "transactionTime": now,
        "symbol": "BTCUSDT", "orders": orders, "orderReports": reports},
        "rateLimits": [{"rateLimitType": "ORDERS", "interval": "SECOND", "intervalNum": 10,
            "limit": 50, "count": 3}]})
}

/// A loopback venue that conducts itself like this, and how the probe reaches it.
struct Offline {
    site: Site,
    venue: Loopback,
    account: Arc<Mutex<Account>>,
}

impl Offline {
    async fn new(conduct: Conduct) -> Self {
        let (frames, mut sent) = mpsc::unbounded_channel();
        let account = Arc::new(Mutex::new(Account {
            conduct,
            bitcoin: Decimal::ONE,
            open: Vec::new(),
            list: None,
            frames,
        }));
        let shared = account.clone();
        let venue = Loopback::new(move |request| shared.lock().unwrap().rest(request)).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket = format!("ws://{}", listener.local_addr().unwrap());
        let shared = account.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (_, mut peer) = ServerBuilder::new().accept(stream).await.unwrap();
            loop {
                tokio::select! {
                    Some(frame) = sent.recv() => {
                        let Some(frame) = frame else { return sent.close() };
                        // REST answers sooner than the connection reports.
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        if frame.contains("OCO_TRIGGER") {
                            let open = &mut shared.lock().unwrap().open;
                            open.retain(|id| !id.starts_with("stop"));
                        }
                        peer.send(Message::text(frame)).await.unwrap();
                    }
                    request = peer.next() => {
                        let Some(Ok(request)) = request else { return };
                        if let Some(text) = request.as_text() {
                            let request = serde_json::from_str(text).unwrap();
                            shared.lock().unwrap().socket(&request);
                        }
                    }
                }
            }
        });
        let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new());
        let config = config.unwrap().rest_url(&venue.url).unwrap();
        let credentials = Credentials::hmac("synthetic-key", "synthetic-secret").unwrap();
        let site = Site {
            config: config.credentials(credentials),
            socket,
            // Only these have to run out of it.
            patience: match conduct {
                Conduct::Waits
                | Conduct::Keeps
                | Conduct::FillsTheTargetInPart
                | Conduct::CancelsTheStopAlone => Duration::from_millis(300),
                _ => Duration::from_mins(1),
            },
            pause: Duration::ZERO,
            quiet: Duration::from_millis(500),
        };
        Self {
            site,
            venue,
            account,
        }
    }

    /// Runs the probe and returns how it ended, with its recording if it wrote one.
    async fn run(&self, test: &str) -> (Result<(), String>, Option<Value>) {
        let folder = Folder::new(test, RUN);
        let ended = record_pair(&self.site, folder.target()).await;
        let written = folder.file().exists().then(|| folder.written());
        (ended, written)
    }

    /// How many orders are open, and the BTC of the account.
    fn holds(&self) -> (usize, Decimal) {
        let account = self.account.lock().unwrap();
        (account.open.len(), account.bitcoin)
    }

    /// The size of each order of the cleanup.
    fn sold(&self) -> Vec<String> {
        let orders = self.venue.asked("POST /api/v3/order").into_iter();
        orders.map(|order| order["quantity"].clone()).collect()
    }
}

/// The name of each recorded reply, and for an event its kind, or the order and its status.
fn heard(recording: &Value) -> Vec<String> {
    let events = recording["events"].as_array().unwrap().iter();
    let name = |event: &Value| {
        if let Some(method) = event["reply"].as_str() {
            return method.to_owned();
        }
        let raw: Value = serde_json::from_str(event["raw"].as_str().unwrap()).unwrap();
        let text = |name: &str| raw["event"][name].as_str();
        match text("o").zip(text("X")) {
            Some((order, status)) => format!("{order} {status}"),
            None => text("e").unwrap().to_owned(),
        }
    };
    events.map(name).collect()
}

const REPLIES: [&str; 2] = [
    "userDataStream.subscribe.signature",
    "orderList.place.opoco",
];

#[tokio::test]
async fn the_probe_records_both_reports_on_the_stop_of_a_pair_that_sold() {
    let offline = Offline::new(Conduct::AsRecorded).await;
    let (ended, written) = offline.run("pair").await;
    assert_eq!(ended, Ok(()));
    let written = written.expect("a recording");
    assert_eq!(written.get("note"), None);
    let then = [
        "listStatus",
        "STOP_LOSS PENDING_NEW",
        "LIMIT_MAKER PENDING_NEW",
        "LIMIT FILLED",
        "outboundAccountPosition",
        "STOP_LOSS NEW",
        "LIMIT_MAKER FILLED",
        "outboundAccountPosition",
        "STOP_LOSS EXPIRED",
        "listStatus",
    ];
    assert_eq!(heard(&written), [&REPLIES[..], &then[..]].concat());
    let event = |at: usize| -> Value {
        let raw = written["events"][at]["raw"].as_str().unwrap();
        serde_json::from_str::<Value>(raw).unwrap()["event"].take()
    };
    let (pending, expired) = (event(3), event(10));
    assert_eq!(pending.get("q"), None);
    assert_eq!(expired["c"], Value::Null);
    assert_eq!(expired["eR"], "OCO_TRIGGER");
    // Both reports are about one order, under its stand-in.
    assert_eq!(pending["c"], expired["C"]);

    // 0.00011 BTC at the stop price is the least that is worth 5 USDT, and one more step pays
    // the commission.
    let asked = offline.account.lock().unwrap().list.take().unwrap();
    for (name, value) in [
        ("workingQuantity", "0.00012"),
        ("workingPrice", "50501"),
        ("workingTimeInForce", "FOK"),
        ("pendingAbovePrice", "50011"),
        ("pendingBelowStopPrice", "49000"),
        ("newOrderRespType", "RESULT"),
    ] {
        let sent = asked[name].as_str().unwrap();
        let same = match sent.parse::<Decimal>() {
            Ok(number) => number == decimal(value),
            Err(_) => sent == value,
        };
        assert!(same, "{name}: {sent}");
    }
    // The pair sold what was bought, so the cleanup had nothing to do.
    assert_eq!(offline.holds(), (0, decimal("1.00000988")));
    assert_eq!(offline.sold(), Vec::<String>::new());
}

/// The venue has changed what the committed recording shows. The new recording is complete, and
/// the probe says what changed. It tells a stop that the venue has cancelled from one that stayed
/// open until the cleanup.
#[tokio::test]
async fn the_probe_fails_once_the_venue_reports_the_stop_otherwise_than_recorded() {
    let recorded =
        r#"[End { status: "EXPIRED", client_order_id: Absent, reason: Some("OCO_TRIGGER") }]"#;
    let named = recorded.replace("Absent", "Present");
    let emptied = recorded.replace("Absent", "Invalid");
    let cancelled = recorded.replace("EXPIRED", "CANCELED");
    let cancelled_and_named = named.replace("EXPIRED", "CANCELED");
    let cleaned_up = r#"[End { status: "CANCELED", client_order_id: Present, reason: None }], still open 500ms after the target had filled"#;
    let unnamed = "no report that names its end";
    let over = ["LIMIT_MAKER FILLED", "STOP_LOSS EXPIRED"];
    let cancels = ["LIMIT_MAKER FILLED", "STOP_LOSS CANCELED"];
    let cancels_first = ["STOP_LOSS CANCELED", "LIMIT_MAKER FILLED"];
    let filled = ["LIMIT_MAKER FILLED"];
    for (conduct, sizes, end, order) in [
        (
            Conduct::SizesThePendingStop,
            "[Some(0.00011000)]",
            recorded,
            &over[..],
        ),
        (Conduct::SkipsThePendingStop, "[]", recorded, &over),
        (Conduct::NamesTheExpiry, "[None]", &named, &over),
        (Conduct::EmptiesTheExpiry, "[None]", &emptied, &over),
        (Conduct::LeavesTheExpiryUnnamed, "[None]", unnamed, &over),
        (Conduct::SkipsTheExpiry, "[None]", unnamed, &filled),
        (Conduct::CancelsTheStop, "[None]", &cancelled, &cancels),
        (
            Conduct::CancelsTheStopFirst,
            "[None]",
            &cancelled_and_named,
            &cancels_first,
        ),
        (Conduct::KeepsTheStop, "[None]", cleaned_up, &cancels),
    ] {
        let offline = Offline::new(conduct).await;
        let ended = tokio::time::timeout_at(deadline(), offline.run("changed")).await;
        let (ended, written) = ended.expect("no wait for a target that has filled");
        let change =
            format!("the reports on the stop changed: pending with sizes {sizes}, then {end}");
        assert_eq!(ended, Err(change), "{conduct:?}");
        let written = written.expect("a recording");
        assert_eq!(written.get("note"), None, "{conduct:?}");
        let heard = heard(&written);
        let ends = heard.iter().skip_while(|name| *name != "STOP_LOSS NEW");
        let ends = ends.skip(1).filter(|name| name.contains(' '));
        assert_eq!(ends.collect::<Vec<_>>(), order, "{conduct:?}");
        assert!(heard.contains(&"listStatus".to_owned()), "{conduct:?}");
        assert_eq!(offline.holds(), (0, decimal("1.00000988")), "{conduct:?}");
        assert_eq!(offline.sold(), Vec::<String>::new(), "{conduct:?}");
    }
}

/// The pair sold, but without the last event the recording is not complete.
#[tokio::test]
async fn a_connection_that_ends_after_the_pair_sold_fails_the_probe() {
    let offline = Offline::new(Conduct::HangsUpBeforeTheLastEvent).await;
    let (ended, written) = offline.run("end").await;
    let failure = ended.unwrap_err();
    let ended = "the connection is no use any more: Some(Gap";
    assert!(failure.starts_with(ended), "{failure}");
    let written = written.expect("a recording");
    assert_eq!(written["note"], INCOMPLETE_NOTE);
    assert_eq!(heard(&written).last().unwrap(), "STOP_LOSS EXPIRED");
    assert_eq!(offline.holds(), (0, decimal("1.00000988")));
}

/// 0.00007 BTC is worth less than the 5 USDT of the filter.
#[tokio::test]
async fn the_probe_names_what_a_target_that_filled_in_part_left_unsellable() {
    let offline = Offline::new(Conduct::FillsTheTargetInPart).await;
    let (ended, written) = offline.run("part").await;
    let left = ended.unwrap_err();
    assert!(left.starts_with("not proven empty"), "{left}");
    for told in [
        "orders: 0,",
        "positions: [Some(0.00007)]",
        "code: Some(-1013)",
    ] {
        assert!(left.contains(told), "{told}: {left}");
    }
    assert_eq!(written.expect("a recording")["note"], INCOMPLETE_NOTE);
    assert_eq!(offline.sold(), ["0.00007"]);
    assert_eq!(offline.holds(), (0, decimal("1.00007988")));
}

/// Each of these ends the run early, and the cleanup cancels and sells what is then left.
#[tokio::test]
async fn a_pair_that_does_not_end_as_recorded_ends_the_run_and_leaves_nothing() {
    for (conduct, reason, sold) in [
        (Conduct::RefusesTheList, "code: Some(-1013)", 0),
        (
            Conduct::LeavesTheEntry,
            "the entry is EXPIRED (UNFILLED_FOK_ORDER_EXPIRED)",
            0,
        ),
        (
            Conduct::RefusesTheTarget,
            "the target is EXPIRED (REJECTED)",
            1,
        ),
        (Conduct::CancelsTheStopAlone, "status: \"CANCELED\"", 1),
        (Conduct::StopsOut, "the target is EXPIRED (OCO_TRIGGER)", 0),
        (Conduct::StopsOutFirst, "the stop is FILLED", 0),
        (Conduct::StopsOutInParts, "the stop is PARTIALLY_FILLED", 0),
        (Conduct::Waits, "no report said in time", 1),
        (Conduct::EndsTheEvents, "is no use any more", 1),
    ] {
        let offline = Offline::new(conduct).await;
        let ended = tokio::time::timeout_at(deadline(), offline.run("ends")).await;
        let (ended, written) = ended.expect("no wait for a pair that is over");
        let refusal = ended.unwrap_err();
        assert!(refusal.contains(reason), "{conduct:?}: {refusal}");
        let written = written.expect("a recording");
        assert_eq!(written["note"], INCOMPLETE_NOTE, "{conduct:?}");
        assert_eq!(offline.sold(), vec!["0.00011"; sold], "{conduct:?}");
        let (open, bitcoin) = offline.holds();
        assert_eq!(open, 0, "{conduct:?}");
        assert!(bitcoin - Decimal::ONE < decimal("0.00001"), "{conduct:?}");
    }
}

/// What came is written although the client could not read the reply, and the reports on the
/// cleanup follow on the same connection.
#[tokio::test]
async fn a_list_whose_reply_cannot_be_read_is_recorded_cancelled_and_sold() {
    let offline = Offline::new(Conduct::Garbles).await;
    let (ended, written) = offline.run("garbled").await;
    let unread = ended.unwrap_err();
    assert!(unread.contains("orderListId"), "{unread}");
    let heard = heard(&written.expect("a recording"));
    assert_eq!(heard[..2], REPLIES);
    let cleanup = [
        "STOP_LOSS CANCELED",
        "STOP_LOSS CANCELED",
        "MARKET FILLED",
        "outboundAccountPosition",
    ];
    assert_eq!(heard[heard.len() - cleanup.len()..], cleanup);
    assert_eq!(offline.holds(), (0, decimal("1.00000988")));
}

/// The run goes on after such an event, so that the recording also has what followed. One that
/// comes after the pair is over counts too.
#[tokio::test]
async fn an_event_that_cannot_be_read_fails_the_run_only_at_its_end() {
    for conduct in [
        Conduct::GarblesAReport,
        Conduct::GarblesTheExpiry,
        Conduct::GarblesTheLastEvent,
    ] {
        let offline = Offline::new(conduct).await;
        let (ended, written) = offline.run("event").await;
        let unread = ended.unwrap_err();
        assert!(
            unread.starts_with("unread: [MalformedEvent"),
            "{conduct:?}: {unread}"
        );
        let written = written.expect("a recording");
        assert_eq!(written["note"], INCOMPLETE_NOTE, "{conduct:?}");
        let heard = heard(&written);
        assert_eq!(heard[4], "LIMIT_MAKER PENDING_NEW");
        assert_eq!(
            heard[heard.len() - 2..],
            ["STOP_LOSS EXPIRED", "listStatus"],
            "{conduct:?}"
        );
    }
}

/// The venue may have carried the list out although the connection ended.
#[tokio::test]
async fn a_list_whose_reply_was_lost_is_cancelled_and_sold() {
    let offline = Offline::new(Conduct::HangsUp).await;
    let (ended, written) = offline.run("lost").await;
    assert!(ended.is_err());
    assert_eq!(heard(&written.expect("a recording")), REPLIES[..1]);
    assert_eq!(offline.holds(), (0, decimal("1.00000988")));
    assert_eq!(offline.sold(), ["0.00011"]);
}

#[tokio::test]
async fn the_probe_says_so_while_the_pair_stays_open_and_still_writes() {
    let offline = Offline::new(Conduct::Keeps).await;
    let (ended, written) = offline.run("keeps").await;
    let left = ended.unwrap_err();
    assert!(left.starts_with("not proven empty"), "{left}");
    assert!(left.contains("orders: 2,"), "{left}");
    assert_eq!(written.expect("a recording")["note"], INCOMPLETE_NOTE);
    assert_eq!(offline.sold(), Vec::<String>::new());
}

/// The cleanup cancels every open order of the symbol, so none of them may be the operator's.
#[tokio::test]
async fn the_probe_does_not_start_beside_an_open_order() {
    let offline = Offline::new(Conduct::AsRecorded).await;
    offline.account.lock().unwrap().open = vec!["operator".to_owned()];
    let (ended, written) = offline.run("beside").await;
    let refusal = ended.unwrap_err();
    assert!(refusal.starts_with("not ours to close"), "{refusal}");
    assert_eq!(written, None);
    assert_eq!(offline.holds(), (1, Decimal::ONE));
    assert!(offline.account.lock().unwrap().list.is_none());
}

fn about(recorded: usize, id: &ClientOrderId, status: &str) -> ExecutionReportEvent {
    let mut event = report(recorded, id.as_str(), "LIMIT_MAKER");
    event["X"] = json!(status);
    serde_json::from_value(event).unwrap()
}

/// The venue may report the end of the stop before or after the fill that caused it.
#[test]
fn the_pair_is_over_once_both_of_its_ends_are_reported() {
    for stop_first in [true, false] {
        let mut pair = Pair::new();
        let mut reports = [
            about(1, &pair.stop, "EXPIRED"),
            about(0, &pair.target, "FILLED"),
        ];
        if !stop_first {
            reports.reverse();
        }
        assert_eq!(pair.hear(&about(0, &pair.stop, "PENDING_NEW")), Ok(()));
        for report in reports {
            let over = pair.sold.is_some() && !pair.ends.is_empty();
            assert!(!over, "{stop_first}");
            assert_eq!(pair.hear(&report), Ok(()), "{stop_first}");
        }
        assert!(pair.sold.is_some(), "{stop_first}");
        assert_eq!(pair.as_recorded(QUIET), Ok(()), "{stop_first}");
    }
}

/// An order that ended under another client order ID is told by its own, and other orders of the
/// account say nothing about the pair.
#[test]
fn a_report_belongs_to_the_order_that_it_was_placed_as() {
    let mut pair = Pair::new();
    let other = order_id("other");
    for status in ["EXPIRED", "CANCELED", "FILLED"] {
        assert_eq!(pair.hear(&about(0, &other, status)), Ok(()), "{status}");
        assert_eq!(pair.hear(&about(1, &other, status)), Ok(()), "{status}");
    }
    assert!(pair.sold.is_none() && pair.ends.is_empty());
    let mut cancelled = about(1, &pair.target, "CANCELED");
    cancelled.c = Some(StatedIdentity::Named(other));
    // Only an expired order states a reason.
    cancelled.e_r = None;
    let refusal = pair.hear(&cancelled).unwrap_err();
    assert_eq!(refusal, "the target is CANCELED");
}

/// A venue that now sizes the pending stop, or names its end, has changed.
#[test]
fn a_changed_report_fails_the_probe_after_it_was_recorded() {
    let ended = |sized: bool, named: bool, reason: Option<&str>| {
        let mut pair = Pair::new();
        let mut pending = about(0, &pair.stop, "PENDING_NEW");
        pending.q = sized.then_some(Decimal::ONE);
        let mut expired = about(1, &pair.stop, "EXPIRED");
        expired.c = named.then(|| StatedIdentity::Named(order_id("venue")));
        expired.e_r = reason.map(str::to_owned);
        for report in [pending, expired] {
            assert_eq!(pair.hear(&report), Ok(()));
        }
        pair.as_recorded(QUIET)
    };
    assert_eq!(ended(false, false, Some("OCO_TRIGGER")), Ok(()));
    assert!(ended(true, false, Some("OCO_TRIGGER")).is_err());
    assert!(ended(false, true, Some("OCO_TRIGGER")).is_err());
    assert!(ended(false, false, None).is_err());
}

/// Without a report on the end of the stop, the cleanup starts this long after the fill. A stop
/// that was over sooner was ended by the venue, also if the report on that comes after the cleanup.
#[test]
fn the_times_of_the_venue_tell_who_cancelled_the_stop() {
    let quiet = i64::try_from(QUIET.as_millis()).unwrap();
    for (after, left_open) in [(-1, false), (0, false), (quiet - 1, false), (quiet, true)] {
        let mut pair = Pair::new();
        let filled = about(0, &pair.target, "FILLED");
        let mut cancelled = about(1, &pair.stop, "CANCELED");
        cancelled.upper_t = filled.upper_t + after;
        for report in [filled, cancelled] {
            assert_eq!(pair.hear(&report), Ok(()));
        }
        let change = pair.as_recorded(QUIET).unwrap_err();
        assert!(change.contains("status: \"CANCELED\""), "{after}: {change}");
        let says = change.ends_with("still open 5s after the target had filled");
        assert_eq!(says, left_open, "{after}: {change}");
    }
}

/// Whatever the commission takes up to a hundredth, what is left in whole lots may be sold at the
/// stop price, and one step less would not always be enough.
#[test]
fn the_entry_is_the_smallest_that_the_stop_can_sell() {
    for (step, min_quantity, min_notional) in [
        ("0.00001", "0.00001", "5"),
        ("0.00001", "0.00001", "10"),
        ("0.001", "0.001", "5"),
        ("0.00001", "0.5", "5"),
    ] {
        let rules = Rules {
            step: decimal(step),
            min_quantity: decimal(min_quantity),
            min_notional: decimal(min_notional),
        };
        for price in (1_000..200_000).step_by(997) {
            let stop = Decimal::from(price);
            let entry = smallest_entry(&rules, stop).unwrap();
            let allowed = |bought: Decimal, commission: &str| {
                let left = bought * (Decimal::ONE - decimal(commission));
                let exit = (left / rules.step).floor() * rules.step;
                exit >= rules.min_quantity && exit * stop >= rules.min_notional
            };
            for commission in ["0", "0.001", "0.01"] {
                assert!(allowed(entry, commission), "{entry} at {stop}");
            }
            assert!(!allowed(entry - rules.step, "0.01"), "{entry} at {stop}");
            assert!((entry % rules.step).is_zero(), "{entry} at {stop}");
        }
    }
    let rules = Rules {
        step: Decimal::ZERO,
        min_quantity: Decimal::ONE,
        min_notional: Decimal::ONE,
    };
    assert_eq!(smallest_entry(&rules, Decimal::ONE), None);
}

/// The stop has to be below the market and the target above it, or the venue refuses the pair.
#[test]
fn the_prices_of_a_pair_lie_around_the_market() {
    let rules = Rules {
        step: decimal("0.00001"),
        min_quantity: decimal("0.00001"),
        min_notional: decimal("5"),
    };
    for bid in ["3999.99", "50000.00", "123456.78"].map(decimal) {
        let ask = bid + decimal("0.01");
        let Terms {
            entry,
            stop,
            target,
            ..
        } = terms(&rules, (bid, ask)).unwrap();
        assert!(stop < bid && ask < target && target < entry, "{bid}");
        for price in [entry, stop, target] {
            assert_eq!(price, price.trunc(), "{bid}");
        }
    }
}
