// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A history read may span only the time its own catalog page allows. The Futures markets and
//! Spot are covered here; the other products have theirs in their own contract tests.

use binance_client::{Error, Symbol, coinm, spot, usdm};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;
/// The longest calendar year.
const YEAR: i64 = 366 * DAY;
const START: i64 = 1_700_000_000_000;

fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").expect("a valid symbol")
}

/// The longest documented span is accepted, one millisecond more is refused, and so is a range
/// that ends before it starts. One bound alone is the venue's to complete.
macro_rules! spans_at_most {
    ($longest:expr, $request:expr) => {{
        let request = || $request;
        let between = |span: i64| request().start_time(START).end_time(START + span).build();
        let case = stringify!($request);
        assert!(between(0).is_ok(), "{case}");
        assert!(between($longest).is_ok(), "{case}");
        for refused in [$longest + 1, -1] {
            assert!(
                matches!(between(refused), Err(Error::Validation(_))),
                "{case} over {refused} ms"
            );
        }
    }};
}

/// Each `less than` limit refuses the stated length itself.
#[test]
fn usdm_history_reads_stay_within_their_documented_time_range() {
    use usdm::rest_requests as rest;
    spans_at_most!(
        HOUR - 1,
        rest::CompressedAggregateTradesList::new().symbol(symbol())
    );
    spans_at_most!(7 * DAY - 1, rest::AllOrders::new().symbol(symbol()));
    spans_at_most!(
        7 * DAY - 1,
        rest::QueryAllAlgoOrders::new().symbol(symbol())
    );
    spans_at_most!(7 * DAY, rest::AccountTradeList::new().symbol(symbol()));
    spans_at_most!(
        30 * DAY,
        rest::GetPositionMarginChangeHistory::new().symbol(symbol())
    );
    spans_at_most!(YEAR, rest::GetDownloadIdForFuturesOrderHistory::new());
    spans_at_most!(YEAR, rest::GetDownloadIdForFuturesTradeHistory::new());
    spans_at_most!(YEAR, rest::GetDownloadIdForFuturesTransactionHistory::new());
}

#[test]
fn coinm_history_reads_stay_within_their_documented_time_range() {
    use coinm::rest_requests as rest;
    spans_at_most!(
        HOUR - 1,
        rest::CompressedAggregateTradesList::new().symbol(symbol())
    );
    spans_at_most!(7 * DAY - 1, rest::AllOrders::new().symbol(symbol()));
    spans_at_most!(
        7 * DAY - 1,
        rest::QueryAllAlgoOrders::new().symbol(symbol())
    );
    spans_at_most!(7 * DAY, rest::AccountTradeList::new().symbol(symbol()));
    spans_at_most!(
        200 * DAY,
        rest::KlineCandlestickData::new()
            .symbol(symbol())
            .interval("1d")
    );
    spans_at_most!(
        200 * DAY,
        rest::MarkPriceKlineCandlestickData::new()
            .symbol(symbol())
            .interval("1d")
    );
    spans_at_most!(
        200 * DAY,
        rest::IndexPriceKlineCandlestickData::new()
            .pair(symbol())
            .interval("1d")
    );
    spans_at_most!(
        200 * DAY,
        rest::ContinuousContractKlineCandlestickData::new()
            .pair(symbol())
            .contract_type("PERPETUAL")
            .interval("1d")
    );
    spans_at_most!(YEAR, rest::GetIncomeHistory::new());
    spans_at_most!(YEAR, rest::GetDownloadIdForFuturesOrderHistory::new());
    spans_at_most!(YEAR, rest::GetDownloadIdForFuturesTradeHistory::new());
    spans_at_most!(YEAR, rest::GetDownloadIdForFuturesTransactionHistory::new());
}

#[test]
fn spot_account_history_spans_a_day_on_both_transports() {
    use spot::{rest_requests as rest, ws_requests as socket};
    spans_at_most!(DAY, rest::AllOrders::new().symbol(symbol()));
    spans_at_most!(DAY, rest::AllOrderList::new());
    spans_at_most!(DAY, rest::MyTrades::new().symbol(symbol()));
    spans_at_most!(DAY, rest::MyAllocations::new().symbol(symbol()));
    spans_at_most!(DAY, socket::AllOrders::new().symbol(symbol()));
    spans_at_most!(DAY, socket::AllOrderLists::new());
    spans_at_most!(DAY, socket::MyTrades::new().symbol(symbol()));
    spans_at_most!(DAY, socket::MyAllocations::new().symbol(symbol()));
}

/// Spot takes either bound in milliseconds or microseconds, whatever unit the client reads:
/// <https://developers.binance.com/en/docs/products/spot/rest-api#general-api-information>
/// <https://developers.binance.com/en/docs/products/spot/web-socket-api#general-api-information>
#[test]
fn a_spot_history_range_is_measured_in_the_unit_its_bounds_are_sent_in() {
    use spot::{rest_requests as rest, ws_requests as socket};
    const MICROS: i64 = START * 1_000;
    const DAY_MICROS: i64 = DAY * 1_000;
    macro_rules! either_unit {
        ($request:expr) => {{
            let case = stringify!($request);
            let between = |start: i64, end: i64| $request.start_time(start).end_time(end).build();
            for span in [0, DAY + 1, HOUR * 1_000, DAY_MICROS] {
                assert!(
                    between(MICROS, MICROS + span).is_ok(),
                    "{case} over {span} us"
                );
            }
            for refused in [DAY_MICROS + 1, -1] {
                assert!(
                    matches!(between(MICROS, MICROS + refused), Err(Error::Validation(_))),
                    "{case} over {refused} us"
                );
            }
            // Bounds in different units are the venue's to compare.
            assert!(between(MICROS, START + HOUR).is_ok(), "{case}");
            assert!(between(START, MICROS + HOUR * 1_000).is_ok(), "{case}");
            // A time before 1970 is no time in either unit.
            for (start, end) in [(-1, START), (-1, MICROS), (MICROS, -1)] {
                assert!(
                    matches!(between(start, end), Err(Error::Validation(_))),
                    "{case} from {start} to {end}"
                );
            }
        }};
    }
    either_unit!(rest::AllOrders::new().symbol(symbol()));
    either_unit!(rest::AllOrderList::new());
    either_unit!(rest::MyTrades::new().symbol(symbol()));
    either_unit!(rest::MyAllocations::new().symbol(symbol()));
    either_unit!(socket::AllOrders::new().symbol(symbol()));
    either_unit!(socket::AllOrderLists::new());
    either_unit!(socket::MyTrades::new().symbol(symbol()));
    either_unit!(socket::MyAllocations::new().symbol(symbol()));
}

/// The pages of these reads state no longest range, so none is invented. Reversed bounds are
/// refused all the same, and bounds in different units are not compared.
#[test]
fn a_spot_market_read_compares_only_bounds_in_one_unit() {
    let read = |start: i64, end: i64| {
        spot::rest_requests::Klines::new()
            .symbol(symbol())
            .interval("1m")
            .start_time(start)
            .end_time(end)
            .build()
    };
    let micros = START * 1_000;
    assert!(read(micros, micros + 10 * YEAR * 1_000).is_ok());
    assert!(read(micros, START + HOUR).is_ok());
    assert!(matches!(
        read(micros, micros - 1),
        Err(Error::Validation(_))
    ));
}

/// The pages of these reads state no longest range, so none is invented.
#[test]
fn a_read_without_a_documented_range_is_left_to_the_venue() {
    let years = START + 10 * YEAR;
    assert!(
        usdm::rest_requests::GetIncomeHistory::new()
            .start_time(START)
            .end_time(years)
            .build()
            .is_ok()
    );
    assert!(
        usdm::rest_requests::KlineCandlestickData::new()
            .symbol(symbol())
            .interval("1d")
            .start_time(START)
            .end_time(years)
            .build()
            .is_ok()
    );
    assert!(
        coinm::rest_requests::GetPositionMarginChangeHistory::new()
            .symbol(symbol())
            .start_time(START)
            .end_time(years)
            .build()
            .is_ok()
    );
    assert!(
        spot::rest_requests::AggTrades::new()
            .symbol(symbol())
            .start_time(START)
            .end_time(years)
            .build()
            .is_ok()
    );
}

/// A single bound is not a range: the venue fills in the other one.
#[test]
fn one_bound_alone_is_accepted() {
    let orders = || usdm::rest_requests::AllOrders::new().symbol(symbol());
    assert!(orders().start_time(0).build().is_ok());
    assert!(orders().end_time(START).build().is_ok());
}
