// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A history read starts at an id or covers a time range. Where its page rules out both
//! together, neither bound of a range may stand beside the id.

use binance_client::{Error, Symbol, coinm, spot, usdm};

const START: i64 = 1_700_000_000_000;

fn symbol() -> Symbol {
    Symbol::new("BTCUSDT").expect("a valid symbol")
}

/// The id alone and the range alone are accepted. The id with either bound, or both, is refused.
macro_rules! id_or_times {
    ($id:ident, $request:expr) => {{
        let plain = || $request;
        let by_id = || plain().$id(1);
        let case = concat!(stringify!($request), " with ", stringify!($id));
        assert!(by_id().build().is_ok(), "{case}");
        assert!(
            plain().start_time(START).end_time(START).build().is_ok(),
            "{case}"
        );
        for refused in [
            by_id().start_time(START).build(),
            by_id().end_time(START).build(),
            by_id().start_time(START).end_time(START).build(),
        ] {
            assert!(matches!(refused, Err(Error::Validation(_))), "{case}");
        }
    }};
}

#[test]
fn a_spot_trade_list_takes_an_id_or_a_time_range() {
    use spot::{rest_requests as rest, ws_requests as socket};
    id_or_times!(from_id, rest::MyTrades::new().symbol(symbol()));
    id_or_times!(order_id, rest::MyTrades::new().symbol(symbol()));
    id_or_times!(from_id, socket::MyTrades::new().symbol(symbol()));
    id_or_times!(order_id, socket::MyTrades::new().symbol(symbol()));
}

#[test]
fn a_spot_allocation_list_takes_an_id_or_a_time_range() {
    use spot::{rest_requests as rest, ws_requests as socket};
    id_or_times!(
        from_allocation_id,
        rest::MyAllocations::new().symbol(symbol())
    );
    id_or_times!(order_id, rest::MyAllocations::new().symbol(symbol()));
    id_or_times!(
        from_allocation_id,
        socket::MyAllocations::new().symbol(symbol())
    );
    id_or_times!(order_id, socket::MyAllocations::new().symbol(symbol()));
}

/// The WebSocket API page says that the times win instead, so `allOrderLists` takes both.
#[test]
fn a_spot_order_list_history_takes_an_id_or_a_time_range_over_rest() {
    id_or_times!(from_id, spot::rest_requests::AllOrderList::new());
}

/// Only the WebSocket API page rules the two out for aggregate trades.
#[test]
fn spot_aggregate_trades_take_an_id_or_a_time_range_on_the_websocket_api() {
    id_or_times!(
        from_id,
        spot::ws_requests::TradesAggregate::new().symbol(symbol())
    );
    assert!(
        spot::rest_requests::AggTrades::new()
            .symbol(symbol())
            .from_id(1)
            .start_time(START)
            .build()
            .is_ok()
    );
}

#[test]
fn a_futures_trade_list_takes_an_id_or_a_time_range() {
    id_or_times!(
        from_id,
        usdm::rest_requests::AccountTradeList::new().symbol(symbol())
    );
    id_or_times!(
        from_id,
        coinm::rest_requests::AccountTradeList::new().symbol(symbol())
    );
}

/// The supported combinations pair an order with the id to continue from.
#[test]
fn an_order_and_the_id_to_continue_from_go_together() {
    use spot::{rest_requests as rest, ws_requests as socket};
    assert!(
        rest::MyTrades::new()
            .symbol(symbol())
            .order_id(1)
            .from_id(1)
            .build()
            .is_ok()
    );
    assert!(
        socket::MyTrades::new()
            .symbol(symbol())
            .order_id(1)
            .from_id(1)
            .build()
            .is_ok()
    );
    assert!(
        rest::MyAllocations::new()
            .symbol(symbol())
            .order_id(1)
            .from_allocation_id(1)
            .build()
            .is_ok()
    );
}
