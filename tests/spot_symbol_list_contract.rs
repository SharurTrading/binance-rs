// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A price-change read takes only as many symbols as its own page allows, and the two Spot
//! transports state different maximums.
#![allow(clippy::unwrap_used, reason = "synthetic request assertions")]

use binance_client::{Error, Symbol, spot};

fn symbols(count: usize) -> Vec<Symbol> {
    vec![Symbol::new("BTCUSDT").unwrap(); count]
}

/// The documented maximum is accepted and one more symbol is refused.
macro_rules! takes_at_most {
    ($most:expr, $request:expr) => {{
        let with = |count| $request.symbols(symbols(count)).build();
        let case = stringify!($request);
        assert!(with($most).is_ok(), "{case}");
        assert!(
            matches!(with($most + 1), Err(Error::Validation(_))),
            "{case}"
        );
    }};
}

#[test]
fn a_rest_price_change_read_takes_at_most_100_symbols() {
    use spot::rest_requests as rest;
    takes_at_most!(100, rest::Ticker::new());
    takes_at_most!(100, rest::Ticker24hr::new());
    takes_at_most!(100, rest::TickerTradingDay::new());
}

#[test]
fn a_websocket_api_rolling_window_read_takes_at_most_200_symbols() {
    takes_at_most!(200, spot::ws_requests::Ticker::new());
}

/// The pages of these reads state no maximum, so the client does not invent one.
#[test]
fn a_read_without_a_documented_maximum_takes_a_longer_list() {
    use spot::{rest_requests as rest, ws_requests as ws};
    let list = || symbols(201);
    assert!(rest::TickerPrice::new().symbols(list()).build().is_ok());
    assert!(ws::Ticker24hr::new().symbols(list()).build().is_ok());
    assert!(ws::TickerTradingDay::new().symbols(list()).build().is_ok());
}
