// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed Spot Demo probes of what Binance's pages leave open or
//! state in two ways. They never run in normal CI (`--ignored` only), need the operator's
//! authorization and refuse to start unless `TEST_PLACES_DEMO_ORDERS` is `1`. Each refuses to
//! start beside an open BTCUSDT order.
//!
//! Each one prints what the venue answered, without account data, for the page under `docs`
//! that rests on it. It writes no recording.
//!
//! Every probe cancels its orders and sells what it bought, whatever the outcome, and fails
//! unless the venue then shows no open order and the BTC that the account held before. Less
//! than one lot step cannot be sold and stays. A balance that the venue does not state is not
//! that proof. The rule is in `tests/support/close_out.rs`.
//!
//! Normal CI runs every probe here from its first request to its cleanup, without credentials,
//! against the loopback venue of `tests/support/spot_venue.rs`.

#![cfg(test)]

#[path = "support/close_out.rs"]
mod close_out;
#[path = "support/ed25519.rs"]
mod ed25519;
#[path = "support/loopback.rs"]
mod loopback;
#[path = "support/order_probe.rs"]
mod order_probe;
#[path = "support/spot_venue.rs"]
mod spot_venue;

use binance_client::{
    AccountKey, Credentials, Decimal, Error, Outcome, RequestId, Symbol, WeightPools,
    spot::{
        self, ClientOrderId,
        fix::{
            AccountBudgets, ClientId, CompId, Event, Events, Fields, Header, Message, Request,
            RequestKind, Role, Session, Timestamp, Value,
        },
        rest_models::{
            DeleteOrderResponse, GetAccountResponseBalancesItem, TickerBookTickerResponse,
        },
        rest_requests::{
            DeleteOpenOrders, DeleteOrder, GetAccount, GetOpenOrders, NewOrder, TickerBookTicker,
        },
        ws_models::OrderCancelResponse,
        ws_requests::{OrderCancel, OrderPlace},
    },
};
use close_out::{Holdings, PAUSE, close_out, holding};
use spot_venue::{Conduct, SpotVenue};
use std::time::Duration;
use tokio::time::Instant;

/// The digits of BTCUSDT's `LOT_SIZE` step, 0.00001 BTC.
const LOT_DIGITS: u32 = 5;

/// How long a working order priced above the market may take to fill.
const FILL: Duration = Duration::from_secs(20);

/// The identity and price of an order, as sent and as a reply states them.
type OrderEcho = (ClientOrderId, Option<Decimal>);

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").expect("a symbol")
}

fn decimal(text: &str) -> Decimal {
    text.parse().expect("a decimal")
}

/// A client order ID that no earlier run has used.
fn order_id(name: &str) -> ClientOrderId {
    let now = jiff::Timestamp::now().as_millisecond();
    ClientOrderId::new(format!("{name}-{now}")).expect("a client order ID")
}

/// Where a probe runs: on Demo, or offline on the loopback venue.
struct Site {
    /// For REST and the WebSocket API.
    spot: spot::Config,
    credentials: Credentials,
    fix: AccountBudgets,
    fix_endpoint: String,
    /// How long a cleanup waits between two reads.
    pause: Duration,
    /// How long a FIX session waits for its working order to fill.
    fill: Duration,
    /// How long it still listens after that.
    settled: Duration,
}

impl Site {
    /// The REST, WebSocket API and FIX orders of one probe count against one account.
    fn demo(credentials: Credentials) -> Self {
        let account = AccountKey::new("probe");
        let spot = spot::Config::new_for_account(spot::Environment::Demo, &account);
        let fix = AccountBudgets::new_for_account(spot::Environment::Demo, &account);
        Self {
            spot: spot
                .expect("a configuration")
                .credentials(credentials.clone()),
            credentials,
            fix: fix.expect("the budgets of the account"),
            fix_endpoint: "tls://demo-fix-oe.binance.com:9000".to_owned(),
            pause: PAUSE,
            fill: FILL,
            settled: Duration::from_secs(5),
        }
    }

    fn rest(&self) -> spot::RestClient {
        spot::RestClient::new(self.spot.clone()).expect("a client")
    }
}

/// The BTC of the account, free or locked; `None` where the venue stated none. This read lists
/// every asset, those with a zero balance too.
fn bitcoin(balances: &[GetAccountResponseBalancesItem]) -> Option<Decimal> {
    let row = balances
        .iter()
        .find(|row| row.asset.as_str() == Some("BTC"))?;
    Some(row.free + row.locked)
}

/// What is held beyond `start`, in whole lot steps.
fn beyond(start: Decimal, held: Option<Decimal>) -> Option<Decimal> {
    held.map(|held| (held - start).trunc_with_scale(LOT_DIGITS))
}

async fn held(client: &spot::RestClient) -> Result<Option<Decimal>, Error> {
    let account = client.get_account(&GetAccount::new(), deadline()).await?;
    Ok(bitcoin(&account.data.balances))
}

/// Orders are read before the balance, so a fill between the reads is still seen.
async fn holdings(client: &spot::RestClient, start: Decimal) -> Result<Holdings, Error> {
    let orders = client
        .get_open_orders(&GetOpenOrders::new().symbol(symbol()), deadline())
        .await?;
    let extra = beyond(start, held(client).await?);
    Ok(holding(orders.data.len(), 0, &[extra]))
}

/// The BTC that the account holds before a probe, which refuses to start beside an order.
async fn begin(client: &spot::RestClient) -> Result<Decimal, String> {
    let start = held(client).await.map_err(|error| format!("{error:?}"))?;
    let start = start.ok_or("the venue states no BTC balance")?;
    match holdings(client, start).await {
        Ok(before) if before.nothing() => Ok(start),
        before => Err(format!("not ours to close: {before:?}")),
    }
}

/// Cancels what rests, sells what was bought, and says what is left unless that is nothing.
async fn owned_cleanup(
    client: &spot::RestClient,
    start: Decimal,
    pause: Duration,
) -> Result<(), String> {
    // The venue refuses this when no order is open, so only the reads of `close_out` decide.
    let cancelled = client
        .delete_open_orders(&DeleteOpenOrders::new().symbol(symbol()), deadline())
        .await;
    let sell = async |amount| {
        let order = NewOrder::new()
            .symbol(symbol())
            .side("SELL")
            .type_value("MARKET")
            .quantity(amount)
            .new_client_order_id(order_id("close"));
        client.new_order(&order, deadline()).await.map(drop)
    };
    close_out(pause, async || holdings(client, start).await, sell)
        .await
        .map_err(|left| format!("{left}, cancel {:?}", cancelled.err()))
}

/// The best prices now, bid first.
async fn market(client: &spot::RestClient) -> Result<(Decimal, Decimal), Error> {
    let request = TickerBookTicker::new().symbol(symbol());
    let reply = client.ticker_book_ticker(&request, deadline()).await?;
    let TickerBookTickerResponse::Variant1(book) = reply.data else {
        return Err(Error::Validation("one symbol was asked for"));
    };
    let prices = book.bid_price.zip(book.ask_price);
    prices.ok_or(Error::Validation("the venue states no price"))
}

/// A whole number of USDT, which fits any tick size, a tenth below the market. The order rests.
fn resting_price(bid: Decimal) -> Decimal {
    (bid * decimal("0.9")).floor()
}

/// A post-only iceberg that names no time in force. It asks for `FULL`, because the venue
/// answers a `LIMIT_MAKER` with an `ACK` otherwise, which states neither a status nor a time in
/// force: <https://developers.binance.com/en/docs/products/spot/rest-api#new-order-trade>
fn iceberg(price: Decimal) -> NewOrder {
    NewOrder::new()
        .symbol(symbol())
        .side("BUY")
        .type_value("LIMIT_MAKER")
        .quantity(decimal("0.002"))
        .iceberg_qty(decimal("0.001"))
        .price(price)
        .new_client_order_id(order_id("iceberg"))
        .response_type("FULL")
}

/// Places the iceberg and prints what the venue made of it. A refusal is an answer too.
async fn place_iceberg(client: &spot::RestClient) -> Result<(), Error> {
    let order = iceberg(resting_price(market(client).await?.0));
    match client.new_order(&order, deadline()).await {
        Ok(placed) => println!(
            "accepted: {:?}, {:?}",
            placed.data.status, placed.data.time_in_force
        ),
        Err(Error::Venue(refusal)) if refusal.outcome == Outcome::Rejected => {
            println!("refused with {:?}", refusal.code);
            return Ok(());
        }
        Err(unknown) => return Err(unknown),
    }
    let open = GetOpenOrders::new().symbol(symbol());
    for order in client.get_open_orders(&open, deadline()).await?.data {
        println!(
            "open: {:?}, {:?}, {:?}, icebergQty {:?}",
            order.type_value, order.status, order.time_in_force, order.iceberg_qty
        );
    }
    Ok(())
}

/// Says whether a `LIMIT_MAKER` iceberg may leave its time in force out, and which one it then has.
#[tokio::test]
#[ignore = "places a Demo order; explicitly invoked only"]
async fn limit_maker_iceberg_without_a_time_in_force() -> Result<(), String> {
    run_iceberg(&Site::demo(order_probe::credentials())).await
}

async fn run_iceberg(site: &Site) -> Result<(), String> {
    let client = site.rest();
    let start = begin(&client).await?;
    let answer = place_iceberg(&client).await;
    owned_cleanup(&client, start, site.pause).await?;
    answer.map_err(|error| format!("{error:?}"))
}

/// That a reply names the order that was asked for. It must not panic before the cleanup.
fn same(asked: &OrderEcho, read: &OrderEcho) -> Result<(), Error> {
    if read == asked {
        Ok(())
    } else {
        Err(Error::Validation("the SBE reply states another order"))
    }
}

/// Places and cancels one post-only order on each SBE transport, and reads the replies. Both
/// orders ask for `FULL`, as [`iceberg`] does: an `ACK` states no price.
async fn order_in_sbe(
    rest: &spot::RestClient,
    socket: &spot::WsClient,
    price: Decimal,
) -> Result<(), Error> {
    let (quantity, id) = (decimal("0.001"), order_id("sbe-rest"));
    let order = NewOrder::new()
        .symbol(symbol())
        .side("BUY")
        .type_value("LIMIT_MAKER")
        .quantity(quantity)
        .price(price)
        .new_client_order_id(id.clone())
        .response_type("FULL");
    let placed = rest.new_order(&order, deadline()).await?.data;
    println!("REST place: {:?}, {:?}", placed.status, placed.type_value);
    let cancel = DeleteOrder::new()
        .symbol(symbol())
        .orig_client_order_id(id.clone());
    let cancelled = rest.delete_order(&cancel, deadline()).await?.data;
    let DeleteOrderResponse::Order(cancelled) = cancelled else {
        return Err(Error::Validation("the SBE reply states an order list"));
    };
    println!("REST cancel: {:?}", cancelled.status);
    same(&(id, Some(price)), &(placed.client_order_id, placed.price))?;

    let id = order_id("sbe-socket");
    let order = OrderPlace::new()
        .symbol(symbol())
        .side("BUY")
        .type_value("LIMIT_MAKER")
        .quantity(quantity)
        .price(price)
        .new_client_order_id(id.clone())
        .response_type("FULL");
    let placed = socket
        .order_place(&order, RequestId::new("place")?, deadline())
        .await?
        .data;
    println!("socket place: {:?}, {:?}", placed.status, placed.type_value);
    let cancel = OrderCancel::new()
        .symbol(symbol())
        .orig_client_order_id(id.clone());
    let cancelled = socket
        .order_cancel(&cancel, RequestId::new("cancel")?, deadline())
        .await?
        .data;
    let OrderCancelResponse::Order(cancelled) = cancelled else {
        return Err(Error::Validation("the SBE reply states an order list"));
    };
    println!("socket cancel: {:?}", cancelled.status);
    same(&(id, Some(price)), &(placed.client_order_id, placed.price))
}

/// Decodes an order reply of the REST and of the WebSocket API from SBE.
#[tokio::test]
#[ignore = "places Demo orders; explicitly invoked only"]
async fn order_replies_in_sbe() -> Result<(), String> {
    run_sbe(&Site::demo(order_probe::credentials())).await
}

async fn run_sbe(site: &Site) -> Result<(), String> {
    let client = site.rest();
    let rest = spot::RestClient::new_sbe(site.spot.clone()).expect("an SBE client");
    let start = begin(&client).await?;
    let (socket, mut events, driver) = spot::WsClient::connect_sbe(site.spot.clone())
        .await
        .map_err(|error| format!("{error:?}"))?;
    let driver = tokio::spawn(driver.run());
    let answer = match market(&client).await {
        Ok((bid, _)) => order_in_sbe(&rest, &socket, resting_price(bid)).await,
        Err(error) => Err(error),
    };
    let cleaned = owned_cleanup(&client, start, site.pause).await;
    let closed = socket.close().await;
    while events.recv().await.is_some() {}
    let ended = driver.await.expect("the driver");
    cleaned?;
    answer
        .and(closed)
        .and(ended)
        .map_err(|error| format!("{error:?}"))
}

fn code(value: &str) -> Value {
    Value::Code(value.to_owned())
}

/// A FIX order or group entry with these fields, in this order.
fn fields<const N: usize>(named: [(&str, Value); N]) -> Result<Fields, Error> {
    named
        .into_iter()
        .try_fold(Fields::new(Role::OrderEntry), |fields, (name, value)| {
            fields.with(name, value)
        })
}

/// The client ID of the list itself, or of one of its orders.
fn leg(name: &str, leg: &str) -> Result<Value, Error> {
    ClientId::new(format!("{name}-{leg}")).map(Value::ClientId)
}

/// A buy that fills at once, and behind it a pair that sells: a stop-loss a fifth below the
/// market and a post-only order a fifth above it. Each waits for the working order to fill and
/// then does `action`, and is cancelled by the other as the table "Supported Order List Types"
/// says: <https://developers.binance.com/en/docs/products/spot/fix-api>
///
/// With `opo`, the pair states no quantity and takes it from the fill.
fn list(opo: bool, action: &str, ask: Decimal, name: &str) -> Result<Request, Error> {
    let price = |part: &str| (ask * decimal(part)).floor();
    let instruction = |kind: &str, index: i64, action: &str| {
        fields([
            ("ListTriggerType", code(kind)),
            ("ListTriggerTriggerIndex", Value::Integer(index)),
            ("ListTriggerAction", code(action)),
        ])
    };
    // 3 is filled, 2 partially filled, 1 activated.
    let pending = |order: Fields, other: [&str; 2]| {
        let index = if other[0] == "below" { 1 } else { 2 };
        let order = if opo {
            order
        } else {
            order.with("OrderQty", Value::Quantity(decimal("0.001")))?
        };
        order.with(
            "NoListTriggeringInstructions",
            Value::Group(vec![
                instruction("3", 0, action)?,
                instruction(other[1], index, "2")?,
            ]),
        )
    };
    let working = fields([
        ("ClOrdID", leg(name, "working")?),
        ("Symbol", Value::Symbol(symbol())),
        ("Side", code("1")),
        ("OrdType", code("2")),
        ("TimeInForce", code("1")),
        ("Price", Value::Price(price("1.01"))),
        ("OrderQty", Value::Quantity(decimal("0.002"))),
    ])?;
    let below = fields([
        ("ClOrdID", leg(name, "below")?),
        ("Symbol", Value::Symbol(symbol())),
        ("Side", code("2")),
        ("OrdType", code("3")),
        ("TriggerType", code("4")),
        ("TriggerAction", code("1")),
        ("TriggerPrice", Value::Price(price("0.8"))),
        ("TriggerPriceType", code("2")),
        ("TriggerPriceDirection", code("D")),
    ])?;
    let above = fields([
        ("ClOrdID", leg(name, "above")?),
        ("Symbol", Value::Symbol(symbol())),
        ("Side", code("2")),
        ("OrdType", code("2")),
        ("ExecInst", code("6")),
        ("Price", Value::Price(price("1.2"))),
    ])?;
    let orders = vec![
        working,
        pending(below, ["above", "2"])?,
        pending(above, ["below", "1"])?,
    ];
    Request::builder(Role::OrderEntry, RequestKind::NewOrderList)
        .field("ClListID", leg(name, "list")?)?
        .field("ContingencyType", code("2"))?
        .field("OPO", Value::Boolean(opo))?
        .field("NoOrders", Value::Group(orders))?
        .build()
}

/// The type and states of a FIX message, without identifiers or amounts.
fn states(message: &Message) -> String {
    let shown = [
        "OrdType",
        "Side",
        "ExecType",
        "OrdStatus",
        "ErrorCode",
        "ListStatusType",
        "ListOrderStatus",
    ];
    let stated = shown.iter().filter_map(|name| match message.field(name)? {
        Value::Code(value) => Some(format!("{name}={value}")),
        Value::Integer(value) => Some(format!("{name}={value}")),
        _ => None,
    });
    let kind = message.kind.as_str().to_owned();
    std::iter::once(kind)
        .chain(stated)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Waits for the venue to acknowledge the Logon. The driver refuses every request before that,
/// and a refusal of the Logon ends the session.
async fn logged_on(events: &mut Events) -> Result<(), Error> {
    let end = deadline();
    while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
        match event {
            Some(Event::Established { .. }) => return Ok(()),
            Some(Event::Message { message, .. }) => println!("  {}", states(&message)),
            Some(Event::Gap { error, .. }) => return Err(error),
            _ => return Err(Error::Closed),
        }
    }
    Err(Error::Gap("no answer to the FIX Logon"))
}

/// Prints what the session sends until the site's `settled` after the whole working order has
/// filled, and says whether it did. A refused list ends this at once.
async fn watch(events: &mut Events, name: &str, site: &Site) -> Result<bool, Error> {
    let (list, working) = (leg(name, "list")?, leg(name, "working")?);
    let (mut end, mut filled) = (Instant::now() + site.fill, false);
    while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
        let message = match event {
            Some(Event::Message { message, .. }) => message,
            Some(Event::Gap { error, .. }) => return Err(error),
            _ => return Err(Error::Closed),
        };
        println!("  {}", states(&message));
        let refused = message.field("ListOrderStatus") == Some(&code("7"));
        if refused && message.field("ClListID") == Some(&list) {
            return Ok(false);
        }
        let complete = message.field("OrdStatus") == Some(&code("2"));
        if complete && !filled && message.field("ClOrdID") == Some(&working) {
            filled = true;
            end = Instant::now() + site.settled;
        }
    }
    Ok(filled)
}

/// Sends one list on a session of its own. Returns how many of its pair are open after the
/// working order has filled, and `None` if it was not seen to fill: then the open orders say
/// nothing about the action.
async fn run_list(
    site: &Site,
    client: &spot::RestClient,
    opo: bool,
    action: &str,
) -> Result<Option<usize>, Error> {
    let name = format!("{}{action}", if opo { "OPOCO" } else { "OTOCO" });
    let id = order_id(&name);
    let request = list(opo, action, market(client).await?.1, id.as_str())?;
    let config = spot::fix::Config::new(
        Role::OrderEntry,
        CompId::new(&name)?,
        site.credentials.clone(),
        site.fix.clone(),
    )?
    .endpoint(&site.fix_endpoint)?;
    let (session, mut events, driver) = Session::connect(config).await?;
    let driver = tokio::spawn(driver.run());
    println!("{name}:");
    let watched = async {
        logged_on(&mut events).await?;
        let sent = session.send(RequestId::new("list")?, request).await;
        sent.map_err(|failure| failure.error)?;
        watch(&mut events, id.as_str(), site).await
    }
    .await;
    session.shutdown();
    while events.recv().await.is_some() {}
    // The cleanup is still to come, so a driver that panicked must not end the probe here.
    let ended = driver.await.unwrap_or(Err(Error::Closed));
    if !watched? {
        println!("{name}: no fill of the working order, so no answer about the pair");
        return ended.map(|()| None);
    }
    let open = GetOpenOrders::new().symbol(symbol());
    let open = client.get_open_orders(&open, deadline()).await?.data;
    println!("{name}: {} orders open after the fill", open.len());
    for order in &open {
        println!("  {:?}, {:?}", order.type_value, order.status);
    }
    ended.map(|()| Some(open.len()))
}

/// Says what `ListTriggerAction (25013)` `1` and `2` do to the pair of an OTOCO and of an OPOCO
/// when the working order fills: a released pair rests, and a cancelled one does not.
#[tokio::test]
#[ignore = "places Demo orders; explicitly invoked only"]
async fn list_trigger_actions_on_a_pending_pair() -> Result<(), String> {
    let variable = |name: &str| std::env::var(name).ok();
    order_probe::opted_in(variable)?;
    let site = Site::demo(ed25519::credentials_from(variable)?);
    run_lists(&site).await.map(drop)
}

/// The answer of [`run_list`] for an OTOCO and then an OPOCO, each with action `1` and then `2`.
async fn run_lists(site: &Site) -> Result<Vec<Option<usize>>, String> {
    let client = site.rest();
    let mut answers = Vec::new();
    for (opo, action) in [(false, "1"), (false, "2"), (true, "1"), (true, "2")] {
        // What one list leaves below a lot step must not add up over four.
        let start = begin(&client).await?;
        let ran = run_list(site, &client, opo, action).await;
        owned_cleanup(&client, start, site.pause).await?;
        answers.push(ran.map_err(|error| format!("{error:?}"))?);
    }
    Ok(answers)
}

/// The loopback venue with this much BTC, and how a probe reaches it.
async fn offline(bitcoin: Option<Decimal>, conduct: Conduct) -> (SpotVenue, Site) {
    let venue = SpotVenue::new(bitcoin, conduct).await;
    let (pools, key) = (WeightPools::new(), AccountKey::new("offline"));
    let credentials = ed25519::synthetic();
    let spot = spot::Config::with_pools_for_account(spot::Environment::Demo, &pools, &key)
        .and_then(|config| config.rest_url(&venue.rest.url))
        .and_then(|config| config.websocket_url(&venue.socket))
        .expect("a configuration");
    let fix = AccountBudgets::with_pools_for_account(spot::Environment::Demo, &pools, &key);
    let site = Site {
        spot: spot.credentials(credentials.clone()),
        credentials,
        fix: fix.expect("the budgets of the account"),
        fix_endpoint: venue.fix.clone(),
        pause: Duration::ZERO,
        fill: FILL,
        settled: Duration::from_millis(50),
    };
    (venue, site)
}

/// An `ACK` has neither of the two things that this probe asks about.
#[tokio::test]
async fn the_iceberg_probe_asks_for_a_reply_that_states_the_time_in_force() {
    let (venue, site) = offline(Some(Decimal::ONE), Conduct::Normal).await;
    assert_eq!(run_iceberg(&site).await, Ok(()));
    let placed = venue.rest.asked("POST /api/v3/order");
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0]["newOrderRespType"], "FULL");
    assert_eq!(venue.rest.asked("DELETE /api/v3/openOrders").len(), 1);
}

/// The venue answers with an `ACK` unless the request asks for more, as the page says, so this
/// fails where a request does not.
#[tokio::test]
async fn the_sbe_probe_reads_the_order_it_placed_on_both_transports() {
    let (venue, site) = offline(Some(Decimal::ONE), Conduct::Normal).await;
    assert_eq!(run_sbe(&site).await, Ok(()));
    assert_eq!(venue.rest.asked("DELETE /api/v3/order").len(), 1);
    assert_eq!(venue.socket_methods(), ["order.place", "order.cancel"]);
    assert_eq!(venue.rest.asked("DELETE /api/v3/openOrders").len(), 1);
}

#[tokio::test]
async fn the_list_probe_sends_each_list_and_tells_a_released_pair_from_a_cancelled_one() {
    let (venue, site) = offline(Some(Decimal::ONE), Conduct::Normal).await;
    let answers = run_lists(&site).await;
    assert_eq!(answers, Ok(vec![Some(2), Some(0), Some(2), Some(0)]));
    // A Logon, the list and a Logout on each session.
    assert_eq!(venue.fix_messages(), ["A", "E", "5"].repeat(4));
    // Each cleanup sold what its working order had bought, less the commission.
    for sold in venue.rest.asked("POST /api/v3/order") {
        assert_eq!((&*sold["side"], &*sold["quantity"]), ("SELL", "0.00199"));
    }
    assert_eq!(venue.rest.asked("POST /api/v3/order").len(), 4);
}

/// No open order after a list that never ran is not the answer "cancelled".
#[tokio::test]
async fn the_list_probe_takes_no_answer_from_a_list_or_a_logon_that_was_refused() {
    let (_venue, site) = offline(Some(Decimal::ONE), Conduct::RefusesLists).await;
    let answers = tokio::time::timeout_at(deadline(), run_lists(&site)).await;
    let answers = answers.expect("no wait for a fill that cannot come");
    assert_eq!(answers, Ok(vec![None; 4]));
    let (venue, site) = offline(Some(Decimal::ONE), Conduct::RefusesLogons).await;
    let refusal = run_lists(&site).await.unwrap_err();
    assert!(refusal.contains("FIX Logon not acknowledged"), "{refusal}");
    assert_eq!(venue.fix_messages(), ["A"]);
}

/// The pair stays pending until the whole working order has filled, whatever its action is, so
/// what is open before that says nothing about the action.
#[tokio::test]
async fn the_list_probe_takes_no_answer_from_a_working_order_that_filled_in_part() {
    let (venue, mut site) = offline(Some(Decimal::ONE), Conduct::FillsHalf).await;
    site.fill = Duration::from_millis(250);
    assert_eq!(run_lists(&site).await, Ok(vec![None; 4]));
    // Each cleanup took the rest of the working order off and sold the half that had filled.
    assert_eq!(venue.holds(), (0, Some(decimal("1.000036"))));
    for sold in venue.rest.asked("POST /api/v3/order") {
        assert_eq!((&*sold["side"], &*sold["quantity"]), ("SELL", "0.00099"));
    }
}

#[derive(Clone, Copy, Debug)]
enum Probe {
    Iceberg,
    Sbe,
    Lists,
}

impl Probe {
    const ALL: [Self; 3] = [Self::Iceberg, Self::Sbe, Self::Lists];

    async fn run(self, site: &Site) -> Result<(), String> {
        match self {
            Self::Iceberg => run_iceberg(site).await,
            Self::Sbe => run_sbe(site).await,
            Self::Lists => run_lists(site).await.map(drop),
        }
    }
}

/// The cleanup cancels every open order of the symbol, so none of them may be the operator's.
#[tokio::test]
async fn no_probe_starts_beside_an_open_order() {
    for probe in Probe::ALL {
        let (venue, site) = offline(Some(Decimal::ONE), Conduct::Normal).await;
        let order = iceberg(decimal("45000"));
        let placed = site.rest().new_order(&order, deadline()).await;
        placed.expect("the order of the operator");
        let refusal = probe.run(&site).await.unwrap_err();
        assert!(refusal.starts_with("not ours"), "{probe:?}: {refusal}");
        assert_eq!(venue.holds(), (1, Some(Decimal::ONE)), "{probe:?}");
    }
}

/// An order whose answer was lost can be open, or can have filled.
#[tokio::test]
async fn every_probe_cleans_up_after_an_order_whose_answer_was_lost() {
    let timeout = "code: Some(-1007)";
    for (probe, failure, held) in [
        (Probe::Iceberg, timeout, "1"),
        (Probe::Sbe, timeout, "1"),
        (Probe::Lists, "FIX transport closed", "1.000008"),
    ] {
        let (venue, site) = offline(Some(Decimal::ONE), Conduct::LosesReplies).await;
        let lost = probe.run(&site).await.unwrap_err();
        assert!(lost.contains(failure), "{probe:?}: {lost}");
        let cancels = venue.rest.asked("DELETE /api/v3/openOrders");
        assert_eq!(cancels.len(), 1, "{probe:?}");
        assert_eq!(venue.holds(), (0, Some(decimal(held))), "{probe:?}");
    }
}

#[tokio::test]
async fn every_probe_fails_while_an_order_of_it_stays_open() {
    for (probe, open) in Probe::ALL.into_iter().zip([1, 1, 2]) {
        let (venue, site) = offline(Some(Decimal::ONE), Conduct::KeepsOrders).await;
        let left = probe.run(&site).await.unwrap_err();
        assert!(left.starts_with("not proven empty"), "{probe:?}: {left}");
        assert!(left.contains(&format!("orders: {open},")), "{left}");
        assert_eq!(venue.holds().0, open, "{probe:?}");
    }
}

/// The Spot counterpart of the mistake of issue #263.
#[tokio::test]
async fn the_cleanup_fails_and_sells_nothing_while_the_balance_is_not_stated() {
    let (venue, site) = offline(None, Conduct::Normal).await;
    let client = site.rest();
    let refusal = begin(&client).await.unwrap_err();
    assert_eq!(refusal, "the venue states no BTC balance");
    let left = owned_cleanup(&client, Decimal::ONE, site.pause).await;
    let left = left.unwrap_err();
    assert!(left.contains("positions: [None]"), "{left}");
    let sold = venue.rest.asked("POST /api/v3/order");
    assert!(sold.is_empty(), "{sold:?}");
}

#[test]
fn an_unstated_balance_is_not_the_balance_held_before() {
    let balances = |rows: serde_json::Value| -> Vec<GetAccountResponseBalancesItem> {
        serde_json::from_value(rows).expect("balances")
    };
    let usdt = serde_json::json!({"asset": "USDT", "free": "1", "locked": "0"});
    let btc = serde_json::json!({"asset": "BTC", "free": "0.5", "locked": "0.25"});
    let held = bitcoin(&balances(serde_json::json!([usdt, btc])));
    assert_eq!(held, Some(decimal("0.75")));
    let missing = bitcoin(&balances(serde_json::json!([usdt])));
    assert_eq!(missing, None);
    let start = decimal("0.5");
    assert_eq!(beyond(start, held), Some(decimal("0.25")));
    assert!(!holding(0, 0, &[beyond(start, missing)]).nothing());
}

#[test]
fn only_less_than_a_lot_step_may_stay_behind() {
    let left = |held: &str| holding(0, 0, &[beyond(Decimal::ONE, Some(decimal(held)))]);
    // A commission of 0.1% on 0.002 BTC leaves 0.001998, of which 0.00199 can be sold.
    assert_eq!(left("1.001998").positions, [Some(decimal("0.00199"))]);
    assert!(left("1.000008").nothing());
    assert!(!left("1.00001").nothing());
    // BTC that left the account is not something the cleanup explains.
    assert!(!left("0.999").nothing());
}

#[test]
fn the_iceberg_is_sent_without_a_time_in_force() {
    let order = iceberg(resting_price(decimal("50000.01")));
    let order = order.build().expect("an order that the client sends");
    let sent = serde_json::to_value(order).expect("parameters");
    assert_eq!(sent["type"], "LIMIT_MAKER");
    assert_eq!(sent["icebergQty"], "0.001");
    assert_eq!(sent["price"], "45000");
    assert_eq!(sent.get("timeInForce"), None);
}

/// The rows of the table that sell a `STOP_LOSS` below and a `LIMIT_MAKER` above, but for the
/// action that each run asks about.
#[test]
fn each_list_instructs_its_pair_as_the_table_does() {
    for (opo, action) in [(false, "1"), (false, "2"), (true, "1"), (true, "2")] {
        let request = list(opo, action, decimal("50000"), "list").expect("a list");
        let now = jiff::Timestamp::now().as_microsecond();
        let header = Header::request(
            CompId::new("PROBE").expect("a component"),
            1,
            Timestamp::from_micros(now).expect("a time"),
        );
        let frame = request.encode(&header.expect("a header")).expect("a frame");
        let text = String::from_utf8_lossy(&frame).replace('\u{1}', "|");
        for instructions in [
            format!("25010=2|25011=3|25012=0|25013={action}|25011=2|25012=2|25013=2|"),
            format!("25010=2|25011=3|25012=0|25013={action}|25011=1|25012=1|25013=2|"),
        ] {
            assert_eq!(text.matches(&instructions).count(), 1, "{text}");
        }
        assert_eq!(text.matches("|38=").count(), if opo { 1 } else { 3 });
    }
}
