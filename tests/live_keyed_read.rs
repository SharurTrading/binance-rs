// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked reads that need a key, of what Binance's pages leave open. They never run
//! in normal CI, need the operator's authorization, place no order and change nothing.
//!
//! The SAPI hosts have no Demo environment, so the two signed reads go to production. They take
//! `BINANCE_READ_ONLY_KEY` and `BINANCE_READ_ONLY_SECRET`: use a key that can only read, and
//! never a Demo key. The market streams take the Ed25519 Demo key and sign nothing.
//!
//! Each prints header names and counts, for the page under `docs` that rests on it, and no
//! account data.

#![cfg(test)]

#[path = "support/ed25519.rs"]
mod ed25519;

use binance_client::{
    Credentials, Error, Symbol,
    margin::{
        self, rest_models::QueryCrossIsolatedMarginCapitalFlowResponseItem,
        rest_requests::QueryCrossIsolatedMarginCapitalFlow,
    },
    spot::sbe::{MarketConfig, MarketEvent, MarketStream, MarketStreams, StreamEvent},
    wallet::{self, rest_requests::WithdrawHistoryV2},
};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn read_only_credentials() -> Result<Credentials, Error> {
    let read = |name| variable(name).ok_or(Error::CredentialsRequired);
    Credentials::hmac(
        read("BINANCE_READ_ONLY_KEY")?,
        read("BINANCE_READ_ONLY_SECRET")?,
    )
}

/// Binance answers an IP limit with `X-SAPI-USED-IP-WEIGHT-1M` and an account limit with
/// `X-SAPI-USED-UID-WEIGHT-1M`:
/// <https://developers.binance.com/en/docs/products/wallet/general-info>
#[tokio::test]
#[ignore = "signed production read; explicitly invoked only"]
async fn travel_rule_v2_withdrawal_history_names_its_limit() -> Result<(), Error> {
    let config = wallet::Config::new()?.credentials(read_only_credentials()?);
    let request = WithdrawHistoryV2::new().limit(1);
    let client = wallet::RestClient::new(config)?;
    let counters = match client.withdraw_history_v2(&request, deadline()).await {
        Ok(reply) => reply.meta.rates.counters,
        // A refusal is counted too, and names the same header.
        Err(Error::Venue(refusal)) => {
            println!("refused with {:?}", refusal.code);
            refusal.rates.counters
        }
        Err(error) => return Err(error),
    };
    println!("{counters:?}");
    assert!(!counters.is_empty(), "the reply names no limit");
    Ok(())
}

/// The number of rows with and without a symbol, for each type of record.
fn symbols_by_type(
    rows: &[QueryCrossIsolatedMarginCapitalFlowResponseItem],
) -> BTreeMap<&str, (usize, usize)> {
    let mut counts = BTreeMap::<_, (usize, usize)>::new();
    for row in rows {
        let (with, without) = counts.entry(row.type_value.as_str()).or_default();
        *(if row.symbol.is_some() { with } else { without }) += 1;
    }
    counts
}

/// Reads the capital flow of the last 84 days, seven at a time: the longest range that one
/// request may ask for. Isolated records need a symbol, which `BINANCE_ISOLATED_SYMBOL` names.
#[tokio::test]
#[ignore = "signed production read; explicitly invoked only"]
async fn margin_v1_capital_flow_states_its_symbols() -> Result<(), Error> {
    const WEEK: i64 = 7 * 24 * 60 * 60 * 1000;
    let config = margin::Config::new()?.credentials(read_only_credentials()?);
    let client = margin::RestClient::new(config)?;
    let isolated = variable("BINANCE_ISOLATED_SYMBOL");
    let isolated = isolated.map(Symbol::new).transpose()?;
    if isolated.is_none() {
        println!("isolated margin was not read: BINANCE_ISOLATED_SYMBOL is not set");
    }
    let accounts = [("cross", None), ("isolated", isolated)];
    for (account, symbol) in accounts {
        if account == "isolated" && symbol.is_none() {
            continue;
        }
        let mut rows = Vec::new();
        let now = jiff::Timestamp::now().as_millisecond();
        for week in 0..12 {
            let end = now - week * WEEK;
            let mut request = QueryCrossIsolatedMarginCapitalFlow::new()
                .start_time(end - WEEK + 1)
                .end_time(end)
                .limit(1000);
            if let Some(symbol) = &symbol {
                request = request.symbol(symbol.clone());
            }
            let reply = client
                .query_cross_isolated_margin_capital_flow(&request, deadline())
                .await?;
            rows.extend(reply.data);
        }
        println!("{account}, rows with and without a symbol by type:");
        println!("  {:?}", symbols_by_type(&rows));
    }
    Ok(())
}

#[test]
fn rows_without_a_symbol_are_counted_apart() {
    let row = |kind: &str, symbol: Option<&str>| {
        let mut row = serde_json::json!({"id": 1, "tranId": 1, "timestamp": 1, "asset": "USDT",
            "type": kind, "amount": "1"});
        if let Some(symbol) = symbol {
            row["symbol"] = symbol.into();
        }
        serde_json::from_value(row).expect("a row")
    };
    let rows = [
        row("TRANSFER", Some("BTCUSDT")),
        row("TRANSFER", None),
        row("BORROW", None),
        row("TRANSFER", None),
    ];
    assert_eq!(
        symbols_by_type(&rows),
        BTreeMap::from([("BORROW", (0, 1)), ("TRANSFER", (1, 2))])
    );
}

/// Listens to each kind of SBE market stream for a minute and decodes what comes, on the Demo
/// endpoint of <https://developers.binance.com/en/docs/products/spot/demo-mode/general-info>.
#[tokio::test]
#[ignore = "needs an Ed25519 Demo key; explicitly invoked only"]
async fn sbe_market_streams_send_frames() -> Result<(), Error> {
    let credentials = ed25519::credentials_from(variable).map_err(Error::Validation)?;
    let config =
        MarketConfig::production(credentials)?.endpoint("wss://demo-stream-sbe.binance.com")?;
    let symbol = Symbol::new("BTCUSDT")?;
    let streams = [
        MarketStream::trades(&symbol)?,
        MarketStream::best_bid_ask(&symbol)?,
        MarketStream::depth_diff(&symbol)?,
        MarketStream::depth_snapshot(&symbol)?,
    ];
    let (mut events, driver) = MarketStreams::connect(config, &streams).await?;
    let driver = tokio::spawn(driver.run());
    let end = Instant::now() + Duration::from_secs(60);
    let mut seen = BTreeMap::<_, usize>::new();
    while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
        let kind = match event {
            Some(StreamEvent::Established(_)) => continue,
            Some(StreamEvent::Data { payload, .. }) => match payload {
                MarketEvent::Trades(_) => "trade",
                MarketEvent::BestBidAsk(_) => "bestBidAsk",
                MarketEvent::DepthDiff(_) => "depth",
                MarketEvent::DepthSnapshot(_) => "depth20",
                other => panic!("an event of another stream: {other:?}"),
            },
            other => panic!("the stream lost a record or ended: {other:?}"),
        };
        *seen.entry(kind).or_default() += 1;
    }
    println!("frames decoded in a minute: {seen:?}");
    events.close().await?;
    while events.recv().await.is_some() {}
    driver.await.expect("the driver")
}
