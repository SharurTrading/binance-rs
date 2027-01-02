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
//! that proof. The rule is in `tests/support/close_out.rs`, which tests it without
//! credentials, in normal CI.

#![cfg(test)]

#[path = "support/close_out.rs"]
mod close_out;
#[path = "support/ed25519.rs"]
mod ed25519;
#[path = "support/order_probe.rs"]
mod order_probe;

use binance_client::{
    AccountKey, Credentials, Decimal, Error, Outcome, RequestId, Symbol,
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
use close_out::{Holdings, close_out, holding};
use std::time::Duration;
use tokio::time::Instant;

/// The digits of BTCUSDT's `LOT_SIZE` step, 0.00001 BTC.
const LOT_DIGITS: u32 = 5;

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

/// The REST, WebSocket API and FIX orders of one probe count against one account.
fn account() -> AccountKey {
    AccountKey::new("probe")
}

fn config(credentials: Credentials) -> spot::Config {
    spot::Config::new_for_account(spot::Environment::Demo, &account())
        .expect("a configuration")
        .credentials(credentials)
}

/// The BTC of the account, free or locked; `None` where the venue stated none. This read lists
/// every asset, those with a zero balance too.
fn bitcoin(balances: &[GetAccountResponseBalancesItem]) -> Option<Decimal> {
    let row = balances.iter().find(|row| row.asset.as_str() == "BTC")?;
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
async fn owned_cleanup(client: &spot::RestClient, start: Decimal) -> Result<(), String> {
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
    close_out(async || holdings(client, start).await, sell)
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

/// A post-only iceberg that names no time in force.
fn iceberg(price: Decimal) -> NewOrder {
    NewOrder::new()
        .symbol(symbol())
        .side("BUY")
        .type_value("LIMIT_MAKER")
        .quantity(decimal("0.002"))
        .iceberg_qty(decimal("0.001"))
        .price(price)
        .new_client_order_id(order_id("iceberg"))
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
    let client = spot::RestClient::new(config(order_probe::credentials())).expect("a client");
    let start = begin(&client).await?;
    let answer = place_iceberg(&client).await;
    owned_cleanup(&client, start).await?;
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

/// Places and cancels one post-only order on each SBE transport, and reads the replies.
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
        .new_client_order_id(id.clone());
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
        .new_client_order_id(id.clone());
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
    let config = config(order_probe::credentials());
    let client = spot::RestClient::new(config.clone()).expect("a client");
    let rest = spot::RestClient::new_sbe(config.clone()).expect("an SBE client");
    let (socket, mut events, driver) = spot::WsClient::connect_sbe(config)
        .await
        .map_err(|error| format!("{error:?}"))?;
    let driver = tokio::spawn(driver.run());
    let start = begin(&client).await?;
    let answer = match market(&client).await {
        Ok((bid, _)) => order_in_sbe(&rest, &socket, resting_price(bid)).await,
        Err(error) => Err(error),
    };
    let cleaned = owned_cleanup(&client, start).await;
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

/// A buy that fills at once, and behind it a pair that sells: a stop-loss a fifth below the
/// market and a post-only order a fifth above it. Each waits for the working order to fill and
/// then does `action`, and is cancelled by the other as the table "Supported Order List Types"
/// says: <https://developers.binance.com/en/docs/products/spot/fix-api>
///
/// With `opo`, the pair states no quantity and takes it from the fill.
fn list(opo: bool, action: &str, ask: Decimal, name: &str) -> Result<Request, Error> {
    let id = |leg: &str| ClientId::new(format!("{name}-{leg}")).map(Value::ClientId);
    let price = |part: &str| (ask * decimal(part)).floor();
    let instruction = |kind: &str, index: i64, action: &str| {
        fields([
            ("ListTriggerType", code(kind)),
            ("ListTriggerTriggerIndex", Value::Integer(index)),
            ("ListTriggerAction", code(action)),
        ])
    };
    // 3 is filled, 2 partially filled, 1 activated.
    let pending = |leg: Fields, other: [&str; 2]| {
        let index = if other[0] == "below" { 1 } else { 2 };
        let leg = if opo {
            leg
        } else {
            leg.with("OrderQty", Value::Quantity(decimal("0.001")))?
        };
        leg.with(
            "NoListTriggeringInstructions",
            Value::Group(vec![
                instruction("3", 0, action)?,
                instruction(other[1], index, "2")?,
            ]),
        )
    };
    let working = fields([
        ("ClOrdID", id("working")?),
        ("Symbol", Value::Symbol(symbol())),
        ("Side", code("1")),
        ("OrdType", code("2")),
        ("TimeInForce", code("1")),
        ("Price", Value::Price(price("1.01"))),
        ("OrderQty", Value::Quantity(decimal("0.002"))),
    ])?;
    let below = fields([
        ("ClOrdID", id("below")?),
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
        ("ClOrdID", id("above")?),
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
        .field("ClListID", id("list")?)?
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

/// Prints what the session sends for ten seconds.
async fn watch(events: &mut Events) -> Result<(), Error> {
    let end = Instant::now() + Duration::from_secs(10);
    while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
        match event {
            Some(Event::Message { message, .. }) => println!("  {}", states(&message)),
            Some(Event::Established { .. }) => {}
            Some(Event::Gap { error, .. }) => return Err(error),
            _ => return Err(Error::Closed),
        }
    }
    Ok(())
}

/// Sends one list on a session of its own, and prints what became of its pair.
async fn run_list(
    client: &spot::RestClient,
    credentials: &Credentials,
    opo: bool,
    action: &str,
) -> Result<(), Error> {
    let name = format!("{}{action}", if opo { "OPOCO" } else { "OTOCO" });
    let request = list(
        opo,
        action,
        market(client).await?.1,
        order_id(&name).as_str(),
    )?;
    let budgets = AccountBudgets::new_for_account(spot::Environment::Demo, &account())?;
    let config = spot::fix::Config::new(
        Role::OrderEntry,
        CompId::new(&name)?,
        credentials.clone(),
        budgets,
    )?
    .endpoint("tls://demo-fix-oe.binance.com:9000")?;
    let (session, mut events, driver) = Session::connect(config).await?;
    let driver = tokio::spawn(driver.run());
    println!("{name}:");
    let watched = match session.send(RequestId::new("list")?, request).await {
        Ok(_) => watch(&mut events).await,
        Err(failure) => Err(failure.error),
    };
    session.shutdown();
    while events.recv().await.is_some() {}
    let ended = driver.await.expect("the driver");
    let open = GetOpenOrders::new().symbol(symbol());
    let open = client.get_open_orders(&open, deadline()).await?.data;
    println!("{name}: {} orders open after the fill", open.len());
    for order in open {
        println!("  {:?}, {:?}", order.type_value, order.status);
    }
    watched.and(ended)
}

/// Says what `ListTriggerAction (25013)` `1` and `2` do to the pair of an OTOCO and of an OPOCO
/// when the working order fills: a released pair rests, and a cancelled one does not.
#[tokio::test]
#[ignore = "places Demo orders; explicitly invoked only"]
async fn list_trigger_actions_on_a_pending_pair() -> Result<(), String> {
    let variable = |name: &str| std::env::var(name).ok();
    order_probe::opted_in(variable)?;
    let credentials = ed25519::credentials_from(variable)?;
    let client = spot::RestClient::new(config(credentials.clone())).expect("a client");
    for (opo, action) in [(false, "1"), (false, "2"), (true, "1"), (true, "2")] {
        // What one list leaves below a lot step must not add up over four.
        let start = begin(&client).await?;
        let ran = run_list(&client, &credentials, opo, action).await;
        owned_cleanup(&client, start).await?;
        ran.map_err(|error| format!("{error:?}"))?;
    }
    Ok(())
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
