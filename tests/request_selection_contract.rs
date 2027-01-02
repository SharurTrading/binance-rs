// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A page states which parameters select what a request reads, and which of them exclude each
//! other. A request that its page rules out is refused before it is sent. One that no page
//! rules out is sent.

use binance_client::{
    Asset, ClientOrderId, Decimal, Error, Symbol, advanced_trading::portfolio_margin, coinm, spot,
    usdm,
};

fn symbol() -> Symbol {
    Symbol::new("BTCUSD_PERP").expect("a valid symbol")
}

fn pair() -> Symbol {
    Symbol::new("BTCUSD").expect("a valid pair")
}

macro_rules! sent {
    ($($request:expr),+ $(,)?) => {$(
        assert!($request.build().is_ok(), "{}", stringify!($request));
    )+};
}

macro_rules! refused {
    ($($request:expr),+ $(,)?) => {$(
        assert!(
            matches!($request.build(), Err(Error::Validation(_))),
            "{}",
            stringify!($request)
        );
    )+};
}

#[test]
fn a_coinm_ticker_reads_a_symbol_or_a_pair() {
    macro_rules! symbol_or_pair {
        ($($ticker:ident),+) => {$(
            let ticker = || coinm::rest_requests::$ticker::new();
            sent!(ticker(), ticker().symbol(symbol()), ticker().pair(pair()));
            refused!(ticker().symbol(symbol()).pair(pair()));
        )+};
    }
    symbol_or_pair!(
        Ticker24hrPriceChangeStatistics,
        SymbolPriceTicker,
        SymbolOrderBookTicker
    );
}

#[test]
fn a_coinm_trade_list_reads_a_symbol_or_a_pair() {
    let trades = || coinm::rest_requests::AccountTradeList::new();
    sent!(
        trades().symbol(symbol()),
        trades().symbol(symbol()).order_id("1"),
        trades().symbol(symbol()).from_id(1),
        trades().symbol(symbol()).order_id("1").from_id(1),
        trades().pair(pair()),
        trades().pair(pair()).start_time(1).end_time(2),
    );
    refused!(
        trades(),
        trades().from_id(1),
        trades().order_id("1"),
        trades().symbol(symbol()).pair(pair()),
        trades().pair(pair()).from_id(1),
        trades().pair(pair()).order_id("1"),
    );
}

#[test]
fn a_coinm_order_history_reads_a_symbol_or_a_pair() {
    let orders = || coinm::rest_requests::AllOrders::new();
    sent!(
        orders().symbol(symbol()),
        orders().symbol(symbol()).order_id(1),
        orders().pair(pair()),
        orders().pair(pair()).start_time(1).end_time(2),
    );
    refused!(
        orders(),
        orders().order_id(1),
        orders().symbol(symbol()).pair(pair()),
        orders().pair(pair()).order_id(1),
    );
}

/// The Portfolio Margin pages have the same rules for the same reads of COIN-M.
#[test]
fn a_portfolio_margin_coinm_history_reads_a_symbol_or_a_pair() {
    use portfolio_margin::rest_requests::{CmAccountTradeList, QueryAllCmOrders};
    let trades = || CmAccountTradeList::new();
    let orders = || QueryAllCmOrders::new();
    sent!(
        trades().symbol(symbol()),
        trades().symbol(symbol()).from_id(1),
        trades().pair(pair()),
        orders().symbol(symbol()),
        orders().pair(pair()),
    );
    refused!(
        trades(),
        trades().symbol(symbol()).pair(pair()),
        trades().pair(pair()).from_id(1),
        orders(),
        orders().symbol(symbol()).pair(pair()),
    );
}

/// The Chinese notes of both pages ask not to provide the two together.
#[test]
fn a_coinm_position_read_takes_a_margin_asset_or_a_pair() {
    macro_rules! asset_or_pair {
        ($($positions:expr),+ $(,)?) => {$(
            let asset = || Asset::new("BTC").expect("a valid asset");
            sent!(
                $positions,
                $positions.margin_asset(asset()),
                $positions.pair(pair()),
            );
            refused!($positions.margin_asset(asset()).pair(pair()));
        )+};
    }
    asset_or_pair!(
        coinm::rest_requests::PositionInformation::new(),
        coinm::ws_requests::PositionInformation::new(),
        portfolio_margin::rest_requests::QueryCmPositionInformation::new(),
    );
}

/// "The `orderId` will prevail if both are sent", so both may be.
#[test]
fn a_futures_amendment_history_names_its_order() {
    macro_rules! names_its_order {
        ($($product:ident),+) => {$(
            let history = || $product::rest_requests::GetOrderModifyHistory::new().symbol(symbol());
            let id = || ClientOrderId::new("caller-1").expect("a valid client order ID");
            sent!(
                history().order_id(1),
                history().orig_client_order_id(id()),
                history().order_id(1).orig_client_order_id(id()),
            );
            refused!(history(), history().start_time(1).end_time(2));
        )+};
    }
    names_its_order!(usdm, coinm);
}

/// A request that reads, changes or cancels one order names it by either id, or by both.
macro_rules! names_its_order {
    ($($request:expr, $venue:ident, $client:ident, $id:expr);+ $(;)?) => {$(
        sent!(
            $request.$venue(1),
            $request.$client($id),
            $request.$venue(1).$client($id),
        );
        refused!($request);
    )+};
}

#[test]
fn a_futures_order_request_names_its_order() {
    let id = || ClientOrderId::new("caller-1").expect("a valid client order ID");
    macro_rules! orders {
        ($($product:ident :: $requests:ident :: $request:ident),+ $(,)?) => {
            names_its_order!($(
                $product::$requests::$request::new().symbol(symbol()),
                order_id, orig_client_order_id, id()
            );+);
        };
    }
    orders!(
        usdm::rest_requests::QueryOrder,
        usdm::rest_requests::QueryCurrentOpenOrder,
        usdm::rest_requests::CancelOrder,
        usdm::ws_requests::QueryOrder,
        usdm::ws_requests::CancelOrder,
        coinm::rest_requests::QueryOrder,
        coinm::rest_requests::QueryCurrentOpenOrder,
        coinm::rest_requests::CancelOrder,
        coinm::ws_requests::QueryOrder,
        coinm::ws_requests::CancelOrder,
    );
    macro_rules! modifications {
        ($($product:ident :: $requests:ident),+ $(,)?) => {
            names_its_order!($(
                $product::$requests::ModifyOrder::new()
                    .symbol(symbol())
                    .side("SELL")
                    .quantity(Decimal::ONE)
                    .price(Decimal::ONE),
                order_id, orig_client_order_id, id()
            );+);
        };
    }
    modifications!(
        usdm::rest_requests,
        usdm::ws_requests,
        coinm::rest_requests,
        coinm::ws_requests,
    );
    names_its_order!(
        usdm::rest_requests::QueryAlgoOrder::new(), algo_id, client_algo_id, id();
        usdm::rest_requests::CancelAlgoOrder::new(), algo_id, client_algo_id, id();
        usdm::ws_requests::CancelAlgoOrder::new(), algo_id, client_algo_id, id();
        coinm::rest_requests::QueryAlgoOrder::new(), algo_id, client_algo_id, id();
        coinm::rest_requests::CancelAlgoOrder::new(), algo_id, client_algo_id, id();
        coinm::ws_requests::CancelAlgoOrder::new(), algo_id, client_algo_id, id();
    );
}

#[test]
fn a_usdm_conversion_quote_states_one_amount() {
    let quote = || {
        usdm::rest_requests::SendQuoteRequest::new()
            .from_asset(Asset::new("USDT").expect("a valid asset"))
            .to_asset(Asset::new("BTC").expect("a valid asset"))
    };
    sent!(
        quote().from_amount(Decimal::ONE),
        quote().to_amount(Decimal::ONE),
    );
    refused!(
        quote(),
        quote().from_amount(Decimal::ONE).to_amount(Decimal::ONE),
    );
}

#[test]
fn a_usdm_conversion_is_read_by_its_order_or_its_quote() {
    let status = || usdm::rest_requests::OrderStatus::new();
    sent!(
        status().order_id("1"),
        status().quote_id("1"),
        status().order_id("1").quote_id("1"),
    );
    refused!(status());
}

#[test]
fn a_spot_ticker_reads_a_symbol_or_a_list_on_both_transports() {
    macro_rules! symbol_or_list {
        ($($requests:ident :: $ticker:ident),+ $(,)?) => {$(
            let ticker = || spot::$requests::$ticker::new();
            sent!(ticker().symbol(symbol()), ticker().symbols(vec![symbol()]));
            refused!(ticker().symbol(symbol()).symbols(vec![symbol()]));
        )+};
    }
    symbol_or_list!(
        rest_requests::Ticker,
        rest_requests::TickerTradingDay,
        rest_requests::Ticker24hr,
        rest_requests::TickerPrice,
        rest_requests::TickerBookTicker,
        ws_requests::Ticker,
        ws_requests::TickerTradingDay,
        ws_requests::Ticker24hr,
        ws_requests::TickerPrice,
        ws_requests::TickerBook,
    );
    // Only these two have to name what they read.
    refused!(
        spot::rest_requests::Ticker::new(),
        spot::rest_requests::TickerTradingDay::new(),
        spot::ws_requests::Ticker::new(),
        spot::ws_requests::TickerTradingDay::new(),
    );
}

#[test]
fn a_spot_order_request_names_its_order_on_both_transports() {
    use spot::{rest_requests as rest, ws_requests as socket};
    let id = || spot::ClientOrderId::new("caller-1").expect("a valid client order ID");
    macro_rules! replacement {
        ($requests:ident) => {
            $requests::OrderCancelReplace::new()
                .symbol(symbol())
                .side("SELL")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .cancel_replace_mode("STOP_ON_FAILURE")
                .cancel_new_client_order_id(id())
                .new_client_order_id(id())
        };
    }
    macro_rules! amendment {
        ($requests:ident) => {
            $requests::OrderAmendKeepPriority::new()
                .symbol(symbol())
                .new_client_order_id(id())
                .new_qty(Decimal::ONE)
        };
    }
    macro_rules! cancellation {
        ($requests:ident :: $request:ident) => {
            $requests::$request::new()
                .symbol(symbol())
                .new_client_order_id(id())
        };
    }
    names_its_order!(
        rest::GetOrder::new().symbol(symbol()), order_id, orig_client_order_id, id();
        socket::OrderStatus::new().symbol(symbol()), order_id, orig_client_order_id, id();
        cancellation!(rest::DeleteOrder), order_id, orig_client_order_id, id();
        cancellation!(socket::OrderCancel), order_id, orig_client_order_id, id();
        replacement!(rest), cancel_order_id, cancel_orig_client_order_id, id();
        replacement!(socket), cancel_order_id, cancel_orig_client_order_id, id();
        amendment!(rest), order_id, orig_client_order_id, id();
        amendment!(socket), order_id, orig_client_order_id, id();
        rest::GetOrderList::new(), order_list_id, orig_client_order_id, id();
        socket::OrderListStatus::new(), order_list_id, orig_client_order_id, id();
        cancellation!(rest::DeleteOrderList), order_list_id, list_client_order_id, id();
        cancellation!(socket::OrderListCancel), order_list_id, list_client_order_id, id();
    );
}

/// The id of a cancel is optional: "Used to uniquely identify this cancel. Automatically generated
/// by default." The order or list to cancel still has to be named. The id of an amendment becomes
/// the id of the order, and a new order is found again by its own, so the caller supplies those:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade>
#[test]
fn a_spot_cancel_needs_no_id_of_its_own_on_either_transport() {
    use spot::{rest_requests as rest, ws_requests as socket};
    let id = || spot::ClientOrderId::new("caller-1").expect("a valid client order ID");
    macro_rules! replacement {
        ($requests:ident) => {
            $requests::OrderCancelReplace::new()
                .symbol(symbol())
                .side("SELL")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .cancel_replace_mode("STOP_ON_FAILURE")
                .new_client_order_id(id())
        };
    }
    names_its_order!(
        rest::DeleteOrder::new().symbol(symbol()), order_id, orig_client_order_id, id();
        socket::OrderCancel::new().symbol(symbol()), order_id, orig_client_order_id, id();
        rest::DeleteOrderList::new().symbol(symbol()), order_list_id, list_client_order_id, id();
        socket::OrderListCancel::new().symbol(symbol()), order_list_id, list_client_order_id, id();
        replacement!(rest), cancel_order_id, cancel_orig_client_order_id, id();
        replacement!(socket), cancel_order_id, cancel_orig_client_order_id, id();
    );
    macro_rules! needs_its_own_id {
        ($($requests:ident),*) => {$(
            let replacement = $requests::OrderCancelReplace::new()
                .symbol(symbol())
                .side("SELL")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .cancel_replace_mode("STOP_ON_FAILURE")
                .cancel_order_id(7);
            assert!(matches!(replacement.build(), Err(Error::Validation(_))));
            let amendment = $requests::OrderAmendKeepPriority::new()
                .symbol(symbol())
                .order_id(7)
                .new_qty(Decimal::ONE);
            assert!(matches!(amendment.build(), Err(Error::Validation(_))));
        )*};
    }
    needs_its_own_id!(rest, socket);
}

#[test]
fn spot_exchange_information_takes_one_selection_on_both_transports() {
    macro_rules! one_selection {
        ($($requests:ident),+) => {$(
            let info = || spot::$requests::ExchangeInfo::new();
            let one = || info().symbol(symbol());
            let list = || info().symbols(vec![symbol()]);
            let permissions = || vec!["SPOT".to_owned()];
            sent!(
                info(),
                one().show_permission_sets(false),
                list().show_permission_sets(false),
                info().permissions(permissions()),
                info().symbol_status("TRADING"),
                info().permissions(permissions()).symbol_status("TRADING"),
            );
            refused!(
                one().symbols(vec![symbol()]),
                one().permissions(permissions()),
                list().permissions(permissions()),
                one().symbol_status("TRADING"),
                list().symbol_status("TRADING"),
            );
        )+};
    }
    one_selection!(rest_requests, ws_requests);
}

#[test]
fn spot_execution_rules_take_one_parameter_on_both_transports() {
    macro_rules! one_parameter {
        ($($requests:ident),+) => {$(
            let rules = || spot::$requests::ExecutionRules::new();
            sent!(
                rules(),
                rules().symbol(symbol()),
                rules().symbols(vec![symbol()]),
                rules().symbol_status("TRADING"),
            );
            refused!(
                rules().symbol(symbol()).symbols(vec![symbol()]),
                rules().symbol(symbol()).symbol_status("TRADING"),
                rules().symbols(vec![symbol()]).symbol_status("TRADING"),
            );
        )+};
    }
    one_parameter!(rest_requests, ws_requests);
}

#[test]
fn spot_prevented_matches_take_a_supported_combination_on_both_transports() {
    macro_rules! supported {
        ($($requests:ident),+) => {$(
            let matches = || spot::$requests::MyPreventedMatches::new().symbol(symbol());
            sent!(
                matches().prevented_match_id(1),
                matches().order_id(1),
                matches().order_id(1).from_prevented_match_id(1),
                matches().order_id(1).from_prevented_match_id(1).limit(10),
                // The pages list no such pair, and do not rule it out either.
                matches().order_id(1).limit(10),
            );
            refused!(
                matches(),
                matches().from_prevented_match_id(1),
                matches().order_id(1).prevented_match_id(1),
                matches().prevented_match_id(1).from_prevented_match_id(1),
                matches()
                    .order_id(1)
                    .prevented_match_id(1)
                    .from_prevented_match_id(1),
            );
        )+};
    }
    supported!(rest_requests, ws_requests);
}

/// Each of these has a page that asks for less, or that says what it does with the request.
#[test]
fn a_selection_that_its_page_allows_is_sent() {
    sent!(
        // The weight table charges for the request that names no symbol.
        spot::rest_requests::Ticker24hr::new(),
        // "Only partial token pairs will be returned" when neither asset is named.
        usdm::rest_requests::ListAllConvertPairs::new(),
        // Both select the same pair's trades, and may only answer late.
        usdm::rest_requests::CompressedAggregateTradesList::new()
            .symbol(symbol())
            .from_id(1)
            .start_time(1),
        coinm::rest_requests::CompressedAggregateTradesList::new()
            .symbol(symbol())
            .from_id(1)
            .start_time(1),
        // "Only `origClientOrderId` is used and `orderListId` is ignored."
        spot::ws_requests::OrderListStatus::new()
            .order_list_id(1)
            .orig_client_order_id(spot::ClientOrderId::new("list-1").expect("a valid list ID")),
        // The pages ask for one of the two and do not say what happens with both.
        spot::rest_requests::GetOrderList::new()
            .order_list_id(1)
            .orig_client_order_id(spot::ClientOrderId::new("list-1").expect("a valid list ID")),
        // "If `startTime` and/or `endTime` are specified, `orderId` is ignored."
        spot::ws_requests::AllOrders::new()
            .symbol(symbol())
            .order_id(1)
            .start_time(1),
        // The same sentence about `fromId`. The REST page rules the two out instead.
        spot::ws_requests::AllOrderLists::new()
            .from_id(1)
            .start_time(1)
            .end_time(2),
    );
}
