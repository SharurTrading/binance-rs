// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked public reads of what Binance's pages leave open or state differently.
//! They need no key, sign nothing, open one connection at a time and listen to each for at most
//! 60 seconds. Each prints what it saw, for the page under `docs` that rests on it.
//!
//! A record that the client cannot read fails the run. An event that did not come does not:
//! nothing makes the venue send one, so it is printed as absent and stays a gap.

use binance_client::{Asset, Error, RequestId, Symbol, coinm, options, spot, usdm};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use tokio::time::Instant;

/// The longest that one connection is listened to.
const LISTEN: Duration = Duration::from_secs(60);

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

fn btcusdt() -> Symbol {
    Symbol::new("BTCUSDT").expect("a symbol")
}

/// Listens to the streams on which one Futures market sends the rows of both, and prints how
/// many rows of each kind and market came, with the first of each.
macro_rules! merged_rows {
    ($market:ident $(, $route:expr)?) => {{
        use $market::event_payloads::MarketPayload::{
            AllMarketLiquidationOrderStreams, ContractInfoStream,
        };
        use $market::streams::StreamPayload::Market;
        use $market::{Config, Environment, Stream, StreamEvent, Streams};
        let names = [
            Stream::all_market_liquidation_order_streams().expect("a stream"),
            Stream::contract_info_stream().expect("a stream"),
        ];
        let config = Config::new(Environment::Production).expect("a configuration");
        let (mut events, driver) = Streams::connect(config, $($route,)? &names)
            .await
            .expect("a connection");
        let driver = tokio::spawn(driver.run());
        let end = Instant::now() + LISTEN;
        let mut seen = BTreeMap::<_, usize>::new();
        while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
            let row = match event {
                Some(StreamEvent::Established(_)) => continue,
                Some(StreamEvent::Data { payload, .. }) => match payload {
                    Market { payload, .. } => match payload {
                        AllMarketLiquidationOrderStreams(row) => serde_json::to_value(row),
                        ContractInfoStream(row) => serde_json::to_value(row),
                        other => panic!("an event of another stream: {other:?}"),
                    },
                    other => panic!("not a market event: {other:?}"),
                },
                other => panic!("the stream lost a record or ended: {other:?}"),
            }
            .expect("a row that was read can be written");
            let kind = row["e"].as_str().expect("a kind").to_owned();
            let count = seen
                .entry((kind, row["o"]["st"].as_i64(), row["st"].as_i64()))
                .or_default();
            *count += 1;
            if *count == 1 {
                println!("{}: {row}", stringify!($market));
            }
        }
        for ((kind, inside, outside), count) in &seen {
            println!(
                "{}: {count} {kind} with o.st {inside:?} and st {outside:?}",
                stringify!($market)
            );
        }
        println!("{}: no other row in {LISTEN:?}", stringify!($market));
        events.close().await.expect("an open stream");
        while events.recv().await.is_some() {}
        driver.await.expect("the driver").expect("a clean end");
    }};
}

#[tokio::test]
#[ignore = "explicit unsigned production read; never runs in normal CI"]
async fn futures_markets_send_each_others_rows() {
    merged_rows!(usdm, usdm::Route::Market);
    merged_rows!(coinm);
}

/// What an Options host says it lists, with its stated limits.
async fn listed(
    client: &options::RestClient,
) -> Result<options::rest_models::ExchangeInformationResponse, Error> {
    let request = options::rest_requests::ExchangeInformation::new();
    let info = client
        .exchange_information(&request, deadline())
        .await?
        .data;
    println!("{} symbols", info.option_symbols.len());
    println!("{:?}", options::budget_limits(&info)?);
    Ok(info)
}

/// The coming expiries of one underlying as symbols and streams spell them, in order. The test
/// environment also lists symbols that have expired.
fn expiries<'a>(
    info: &'a options::rest_models::ExchangeInformationResponse,
    underlying: &str,
) -> BTreeSet<&'a str> {
    info.option_symbols
        .iter()
        .filter(|row| row.underlying.as_str() == underlying && row.expiry_date > info.server_time)
        .filter_map(|row| row.symbol.as_str().split('-').nth(1))
        .collect()
}

/// Listens to these streams on their one route, and prints which of them sent nothing.
async fn listen(config: options::Config, streams: &[options::Stream]) -> Result<(), Error> {
    use options::event_payloads::MarketPayload::OpenInterest;
    use options::streams::StreamPayload::Market;
    let (mut events, driver) = options::Streams::connect(config, streams).await?;
    let driver = tokio::spawn(driver.run());
    let end = Instant::now() + LISTEN;
    let mut silent: BTreeSet<_> = streams.iter().map(options::Stream::name).collect();
    while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
        let (stream, payload) = match event {
            Some(options::StreamEvent::Established(_)) => continue,
            Some(options::StreamEvent::Data {
                payload: Market {
                    stream, payload, ..
                },
                ..
            }) => (stream, payload),
            other => panic!("the stream lost a record or ended: {other:?}"),
        };
        if let OpenInterest(rows) = &payload {
            let wide = rows.iter().filter(|row| row.h.to_decimal().is_none());
            println!(
                "{stream}: {} rows, {} wider than Decimal",
                rows.len(),
                wide.count()
            );
        } else if silent.contains(stream.as_str()) {
            println!("{stream}: read");
        }
        silent.remove(stream.as_str());
    }
    println!("no event in {LISTEN:?} on {silent:?}");
    events.close().await?;
    while events.recv().await.is_some() {}
    driver.await.expect("the driver")
}

#[tokio::test]
#[ignore = "explicit unsigned production read; never runs in normal CI"]
async fn options_production_sends_open_interest() -> Result<(), Error> {
    let config = options::Config::new(options::Environment::Production)?;
    let info = listed(&options::RestClient::new(config.clone())?).await?;
    let mut streams = Vec::new();
    for underlying in ["BTCUSDT", "ETHUSDT"] {
        for expiry in expiries(&info, underlying) {
            streams.push(options::Stream::open_interest(
                &Symbol::new(underlying)?,
                expiry,
            )?);
        }
    }
    listen(config, &streams).await
}

/// Every unsigned read and market stream that the pages document, once, on the test hosts.
#[tokio::test]
#[ignore = "explicit unsigned testnet read; never runs in normal CI"]
async fn options_test_hosts_answer() -> Result<(), Error> {
    use options::Stream;
    use options::rest_requests::{
        CheckServerTime, HistoricalExerciseRecords, IndexPrice, KlineCandlestickData, OpenInterest,
        OptionMarkPrice, OrderBook, RecentBlockTradesList, RecentTradesList, TestConnectivity,
        Ticker24hrPriceChangeStatistics,
    };
    let config = options::Config::new(options::Environment::Demo)?;
    let client = options::RestClient::new(config.clone())?;
    let info = listed(&client).await?;
    let expiries = expiries(&info, "BTCUSDT");
    let expiry = *expiries.first().expect("an expiry");
    // The middle strike is the one most likely to trade.
    let mut strikes: Vec<_> = info
        .option_symbols
        .iter()
        .filter(|row| row.symbol.as_str().starts_with(&format!("BTC-{expiry}-")))
        .collect();
    strikes.sort_by_key(|row| row.strike_price);
    let symbol = || strikes[strikes.len() / 2].symbol.clone();
    println!("{}", symbol().as_str());
    let mut failed = false;
    macro_rules! read {
        ($($operation:ident($request:expr)),+ $(,)?) => {$(
            match client.$operation(&$request, deadline()).await {
                Ok(reply) => println!("{}: HTTP {}", stringify!($operation), reply.meta.status),
                // An answer of the venue, which has no open interest data here, is read as well.
                Err(Error::Venue(refusal)) => {
                    println!("{}: code {:?}", stringify!($operation), refusal.code);
                }
                Err(error) => {
                    failed = true;
                    println!("{}: {error:?}", stringify!($operation));
                }
            }
        )+};
    }
    read!(
        test_connectivity(TestConnectivity::new()),
        check_server_time(CheckServerTime::new()),
        index_price(IndexPrice::new().underlying(btcusdt())),
        kline_candlestick_data(KlineCandlestickData::new().symbol(symbol()).interval("1h")),
        option_mark_price(OptionMarkPrice::new()),
        order_book(OrderBook::new().symbol(symbol())),
        recent_trades_list(RecentTradesList::new().symbol(symbol())),
        recent_block_trades_list(RecentBlockTradesList::new()),
        ticker24hr_price_change_statistics(Ticker24hrPriceChangeStatistics::new()),
        historical_exercise_records(HistoricalExerciseRecords::new()),
        open_interest(
            OpenInterest::new()
                .underlying_asset(Asset::new("BTC")?)
                .expiration(expiry)
        ),
    );
    assert!(!failed, "a reply could not be read");
    let mut market = vec![
        Stream::index_price_streams()?,
        Stream::option_mark_price(&btcusdt())?,
        Stream::kline_candlestick_streams(&symbol(), "1m")?,
        Stream::new_symbol_info()?,
    ];
    for expiry in expiries {
        market.push(Stream::open_interest(&btcusdt(), expiry)?);
    }
    listen(config.clone(), &market).await?;
    let public = [
        Stream::diff_book_depth_streams(&symbol(), "500ms")?,
        Stream::partial_book_depth_streams(&symbol(), "10", "500ms")?,
        Stream::individual_symbol_book_ticker_streams(&symbol())?,
        Stream::hour24_ticker(&symbol(), None)?,
        Stream::trade_streams(&symbol())?,
    ];
    listen(config, &public).await
}

/// Prints the request weight that the venue has counted this minute, to compare two requests.
fn counted(what: &str, meta: &binance_client::ResponseMeta) {
    println!("{what}: {:?}", meta.rates.counters);
}

#[tokio::test]
#[ignore = "explicit unsigned production read; never runs in normal CI"]
async fn spot_websocket_api_answers_in_sbe_and_counts_depth() -> Result<(), Error> {
    use spot::ws_requests::{Depth, ExchangeInfo, Time};
    let config = spot::Config::new(spot::Environment::Production)?;
    let (client, mut events, driver) = spot::WsClient::connect_sbe(config).await?;
    let driver = tokio::spawn(driver.run());
    let time = client
        .time(&Time::new(), RequestId::new("time")?, deadline())
        .await?;
    assert!(time.data.server_time.is_some());
    counted("time", &time.meta);
    let info = client
        .exchange_info(
            &ExchangeInfo::new().symbol(btcusdt()),
            RequestId::new("info")?,
            deadline(),
        )
        .await?;
    counted("exchangeInfo of one symbol", &info.meta);
    for limit in [5, 5_000, 5_001, 7_500] {
        let book = client
            .depth(
                &Depth::new().symbol(btcusdt()).limit(limit),
                RequestId::new(format!("depth-{limit}"))?,
                deadline(),
            )
            .await?;
        let bids = book.data.bids.expect("the bids").len();
        counted(&format!("depth {limit}, {bids} bids"), &book.meta);
    }
    let refused = client
        .depth(
            &Depth::new().symbol(Symbol::new("NOSUCHSYMBOL")?).limit(5),
            RequestId::new("refused")?,
            deadline(),
        )
        .await;
    println!("unknown symbol: {:?}", refused.expect_err("no such symbol"));
    client.close().await?;
    while events.recv().await.is_some() {}
    driver.await.expect("the driver")
}

#[tokio::test]
#[ignore = "explicit unsigned production read; never runs in normal CI"]
async fn spot_rest_counts_depth() -> Result<(), Error> {
    use spot::rest_requests::{Depth, Time};
    let client = spot::RestClient::new(spot::Config::new(spot::Environment::Production)?)?;
    counted("time", &client.time(&Time::new(), deadline()).await?.meta);
    for limit in [5_000, 5_001, 7_500] {
        let request = Depth::new().symbol(btcusdt()).limit(limit);
        let book = client.depth(&request, deadline()).await?;
        counted(
            &format!(
                "depth {limit}, {} bids",
                book.data.bids.expect("the bids").len()
            ),
            &book.meta,
        );
    }
    Ok(())
}
