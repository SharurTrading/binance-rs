// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What a Spot probe still holds on Demo, and its cleanup by the rule in `close_out.rs`.
//!
//! Every probe trades BTCUSDT. It may leave behind less than one lot step, which cannot be sold.

use super::close_out::{Holdings, close_out, holding};
use binance_client::spot::{
    self, ClientOrderId,
    rest_models::{GetAccountResponseBalancesItem, TickerBookTickerResponse},
    rest_requests::{DeleteOpenOrders, GetAccount, GetOpenOrders, NewOrder, TickerBookTicker},
};
use binance_client::{Decimal, Error, Symbol};
use std::time::Duration;
use tokio::time::Instant;

/// The digits of BTCUSDT's `LOT_SIZE` step, 0.00001 BTC.
const LOT_DIGITS: u32 = 5;

pub fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

pub fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").expect("a symbol")
}

pub fn decimal(text: &str) -> Decimal {
    text.parse().expect("a decimal")
}

/// A client order ID that no earlier run has used.
pub fn order_id(name: &str) -> ClientOrderId {
    let now = jiff::Timestamp::now().as_millisecond();
    ClientOrderId::new(format!("{name}-{now}")).expect("a client order ID")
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
pub async fn begin(client: &spot::RestClient) -> Result<Decimal, String> {
    let start = held(client).await.map_err(|error| format!("{error:?}"))?;
    let start = start.ok_or("the venue states no BTC balance")?;
    match holdings(client, start).await {
        Ok(before) if before.nothing() => Ok(start),
        before => Err(format!("not ours to close: {before:?}")),
    }
}

/// Cancels what rests, sells what was bought, and says what is left unless that is nothing.
pub async fn owned_cleanup(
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
pub async fn market(client: &spot::RestClient) -> Result<(Decimal, Decimal), Error> {
    let request = TickerBookTicker::new().symbol(symbol());
    let reply = client.ticker_book_ticker(&request, deadline()).await?;
    let TickerBookTickerResponse::Variant1(book) = reply.data else {
        return Err(Error::Validation("one symbol was asked for"));
    };
    let prices = book.bid_price.zip(book.ask_price);
    prices.ok_or(Error::Validation("the venue states no price"))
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
