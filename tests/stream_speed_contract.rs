// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Every documented update speed of a stream can be subscribed. The default speed is the
//! stream name without a suffix, and only the documented suffixes are accepted.
//!
//! Sources (checked 2027-01-02):
//! - Spot depth, "<symbol>@depth OR <symbol>@depth@100ms":
//!   <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-streams.md#diff-depth-stream>,
//!   <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-streams.md#partial-book-depth-streams>
//! - USDⓈ-M depth and mark price:
//!   <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams/public>,
//!   <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams/market>
//! - COIN-M depth, mark price and index price:
//!   <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams/market-data>
//! - COIN-M index price at one speed only:
//!   <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/change-log#2026-06-30>
//! - Options tickers, with or without an expiration date:
//!   <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/ws-streams/public#hour24-ticker>
#![allow(clippy::unwrap_used, reason = "synthetic contract assertions")]

use binance_client::{Error, Symbol, coinm, options, spot, usdm};

/// Assert the name at the default speed and at each suffix, and that nothing else is a speed.
fn speeds<S>(
    stream: impl Fn(Option<&str>) -> Result<S, Error>,
    name: impl Fn(&S) -> &str,
    default: &str,
    suffixes: &[&str],
) {
    assert_eq!(name(&stream(None).unwrap()), default);
    for suffix in ["0ms", "100ms", "250ms", "500ms", "1000ms", "1s", "3s", ""] {
        match stream(Some(suffix)) {
            Ok(stream) => {
                assert!(suffixes.contains(&suffix), "{default} accepts {suffix:?}");
                assert_eq!(name(&stream), format!("{default}@{suffix}"));
            }
            Err(error) => {
                assert!(!suffixes.contains(&suffix), "{default} refuses {suffix:?}");
                assert!(matches!(error, Error::Validation(_)), "{error:?}");
            }
        }
    }
}

#[test]
fn spot_depth_streams_subscribe_at_either_documented_speed() {
    let symbol = Symbol::new("BTCUSDT").unwrap();
    speeds(
        |speed| spot::Stream::diff_book_depth(&symbol, speed),
        spot::Stream::name,
        "btcusdt@depth",
        &["100ms"],
    );
    speeds(
        |speed| spot::Stream::partial_book_depth(&symbol, "20", speed),
        spot::Stream::name,
        "btcusdt@depth20",
        &["100ms"],
    );
}

#[test]
fn usdm_depth_and_mark_price_streams_subscribe_at_every_documented_speed() {
    let symbol = Symbol::new("BTCUSDT").unwrap();
    speeds(
        |speed| usdm::Stream::diff_book_depth_streams(&symbol, speed),
        usdm::Stream::name,
        "btcusdt@depth",
        &["100ms", "500ms"],
    );
    speeds(
        |speed| usdm::Stream::partial_book_depth_streams(&symbol, "5", speed),
        usdm::Stream::name,
        "btcusdt@depth5",
        &["100ms", "500ms"],
    );
    speeds(
        |speed| usdm::Stream::mark_price_stream(&symbol, speed),
        usdm::Stream::name,
        "btcusdt@markPrice",
        &["1s"],
    );
    speeds(
        usdm::Stream::mark_price_stream_for_all_market,
        usdm::Stream::name,
        "!markPrice@arr",
        &["1s"],
    );
}

#[test]
fn coinm_depth_and_mark_price_streams_subscribe_at_every_documented_speed() {
    let symbol = Symbol::new("BTCUSD_PERP").unwrap();
    let pair = Symbol::new("BTCUSD").unwrap();
    speeds(
        |speed| coinm::Stream::diff_book_depth_streams(&symbol, speed),
        coinm::Stream::name,
        "btcusd_perp@depth",
        &["100ms", "500ms"],
    );
    speeds(
        |speed| coinm::Stream::partial_book_depth_streams(&symbol, "10", speed),
        coinm::Stream::name,
        "btcusd_perp@depth10",
        &["100ms", "500ms"],
    );
    speeds(
        |speed| coinm::Stream::mark_price_stream(&symbol, speed),
        coinm::Stream::name,
        "btcusd_perp@markPrice",
        &["1s"],
    );
    speeds(
        |speed| coinm::Stream::mark_price_of_all_symbols_of_a_pair(&pair, speed),
        coinm::Stream::name,
        "btcusd@markPrice",
        &["1s"],
    );
}

/// Binance removed `<pair>@indexPrice@1s`, and the plain name now has that speed.
#[test]
fn the_coinm_index_price_stream_has_one_speed_and_no_suffix() {
    let stream = coinm::Stream::index_price_stream(&Symbol::new("BTCUSD").unwrap()).unwrap();
    assert_eq!(stream.name(), "btcusd@indexPrice");
}

/// The suffix of an Options depth stream is required, and an expiration date is not.
#[test]
fn options_streams_require_a_depth_speed_and_take_an_optional_expiration_date() {
    let symbol = options::Symbol::new("BTCUSDT").unwrap();
    for speed in ["100ms", "500ms"] {
        let stream = options::Stream::diff_book_depth_streams(&symbol, speed).unwrap();
        assert_eq!(stream.name(), format!("btcusdt@depth@{speed}"));
    }
    assert!(options::Stream::diff_book_depth_streams(&symbol, "").is_err());
    let dated = options::Stream::hour24_ticker(&symbol, Some("251230")).unwrap();
    assert_eq!(dated.name(), "btcusdt@optionTicker251230");
    let every = options::Stream::hour24_ticker(&symbol, None).unwrap();
    assert_eq!(every.name(), "btcusdt@optionTicker");
    assert!(options::Stream::hour24_ticker(&symbol, Some("")).is_err());
}
