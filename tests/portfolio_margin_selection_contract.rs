// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which parameters that select what a Portfolio Margin read returns must or may be sent, as the
//! English and Chinese notes of each page say:
//! <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api>

use binance_client::advanced_trading::portfolio_margin::rest_requests as rest;
use binance_client::{Asset, ClientOrderId, Error, Symbol};

const START: i64 = 1_700_000_000_000;

fn symbol() -> Symbol {
    Symbol::new("BTCUSD_PERP").expect("a valid symbol")
}
fn pair() -> Symbol {
    Symbol::new("BTCUSD").expect("a valid pair")
}
fn asset() -> Asset {
    Asset::new("BTC").expect("a valid asset")
}
fn own() -> ClientOrderId {
    ClientOrderId::new("own-1").expect("a valid client order ID")
}

/// Whether a request is sent. Any refusal is one that names an invalid request.
macro_rules! sent {
    ($request:expr) => {
        match $request.build() {
            Ok(_) => true,
            Err(Error::Validation(_)) => false,
            Err(other) => panic!("{}: {other:?}", stringify!($request)),
        }
    };
}

#[test]
fn a_cm_history_takes_a_symbol_or_a_pair() {
    let trades = rest::CmAccountTradeList::new;
    assert!(sent!(trades().symbol(symbol())));
    assert!(sent!(trades().pair(pair())));
    assert!(!sent!(trades()));
    assert!(!sent!(trades().symbol(symbol()).pair(pair())));
    assert!(sent!(trades().symbol(symbol()).from_id(1)));
    assert!(!sent!(trades().pair(pair()).from_id(1)));
    assert!(!sent!(
        trades().symbol(symbol()).from_id(1).start_time(START)
    ));
    assert!(!sent!(trades().symbol(symbol()).from_id(1).end_time(START)));

    let orders = rest::QueryAllCmOrders::new;
    assert!(sent!(orders().symbol(symbol())));
    assert!(sent!(orders().pair(pair())));
    assert!(!sent!(orders()));
    assert!(!sent!(orders().symbol(symbol()).pair(pair())));
}

/// Only the Chinese note asks not to send both, and the example of the same COIN-M read on the
/// WebSocket API sends both. The sources conflict, so the decision is Binance's:
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-cm-position-information>
#[test]
fn a_cm_position_read_takes_a_margin_asset_and_a_pair() {
    let positions = rest::QueryCmPositionInformation::new;
    assert!(sent!(positions()));
    assert!(sent!(positions().margin_asset(asset())));
    assert!(sent!(positions().pair(pair())));
    assert!(sent!(positions().margin_asset(asset()).pair(pair())));
}

/// Either identity is enough, neither is refused, and both are sent: where a page says what
/// happens then, the order's own id prevails.
macro_rules! names_its_order {
    ($request:expr, $id:ident, $client:ident) => {{
        let request = || $request;
        assert!(sent!(request().$id(1)), "{}", stringify!($request));
        assert!(sent!(request().$client(own())), "{}", stringify!($request));
        assert!(sent!(request().$id(1).$client(own())));
        assert!(!sent!(request()), "{}", stringify!($request));
    }};
}

#[test]
fn an_order_read_names_its_order() {
    names_its_order!(
        rest::QueryCmOrder::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryUmOrder::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryCurrentCmOpenOrder::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryCurrentUmOpenOrder::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryCmModifyOrderHistory::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryUmModifyOrderHistory::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryMarginAccountOrder::new().symbol(symbol()),
        order_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::QueryCmConditionalOrderHistory::new().symbol(symbol()),
        strategy_id,
        new_client_strategy_id
    );
    names_its_order!(
        rest::QueryCurrentCmOpenConditionalOrder::new().symbol(symbol()),
        strategy_id,
        new_client_strategy_id
    );
    names_its_order!(
        rest::QueryCurrentUmOpenAlgoOrder::new(),
        algo_id,
        client_algo_id
    );
    names_its_order!(
        rest::QueryCurrentCmOpenAlgoOrder::new(),
        algo_id,
        client_algo_id
    );
}

/// The descriptions on the query page call the second identity `listClientOrderId`, but the
/// parameter that the page documents there is `origClientOrderId`:
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-margin-accounts-oco>
#[test]
fn an_order_list_is_named_by_the_parameter_its_page_documents() {
    names_its_order!(
        rest::QueryMarginAccountsOco::new(),
        order_list_id,
        orig_client_order_id
    );
    names_its_order!(
        rest::CancelMarginAccountOcoOrders::new().symbol(symbol()),
        order_list_id,
        list_client_order_id
    );
}

#[test]
fn a_loan_or_repayment_record_is_named_by_its_transaction_or_time() {
    macro_rules! transaction_or_time {
        ($request:ident) => {{
            let request = || rest::$request::new().asset(asset());
            assert!(sent!(request().tx_id(1)));
            assert!(sent!(request().start_time(START)));
            assert!(sent!(request().tx_id(1).start_time(START)));
            assert!(!sent!(request()));
            assert!(!sent!(request().end_time(START)));
        }};
    }
    transaction_or_time!(QueryMarginLoanRecord);
    transaction_or_time!(QueryMarginRepayRecord);
}

/// Only the Chinese note of this read asks for an order, by a parameter that the read does not
/// have. The English one says what it returns without an `orderId`.
#[test]
fn a_um_order_history_needs_no_order() {
    let orders = || rest::QueryAllUmOrders::new().symbol(symbol());
    assert!(sent!(orders()));
    assert!(sent!(orders().order_id(1)));
}

#[test]
fn a_um_trade_list_takes_an_id_or_a_time_range() {
    let trades = || rest::UmAccountTradeList::new().symbol(symbol());
    assert!(sent!(trades().from_id(1)));
    assert!(sent!(trades().start_time(START).end_time(START)));
    assert!(!sent!(trades().from_id(1).start_time(START)));
    assert!(!sent!(trades().from_id(1).end_time(START)));
}
