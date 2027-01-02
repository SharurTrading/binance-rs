// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Product boundaries, exact balances, and unsent order validation.

#![allow(clippy::unwrap_used, reason = "synthetic contract assertions")]

use binance_client::{Decimal, Symbol, advanced_trading::alpha, coinm, options, spot, usdm};
use serde_json::json;

#[test]
fn spot_quote_spend_is_distinct_from_base_quantity() {
    let order = spot::rest_requests::NewOrder::new()
        .symbol(Symbol::new("这是测试币456").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .new_client_order_id(spot::ClientOrderId::new("operator-id").unwrap());
    assert!(order.clone().quote_order_qty(Decimal::ONE).build().is_ok());
    assert!(order.clone().quantity(Decimal::ONE).build().is_ok());
    assert!(order.clone().build().is_err());
    assert!(
        order
            .quantity(Decimal::ONE)
            .quote_order_qty(Decimal::ONE)
            .build()
            .is_err()
    );
}

#[test]
fn spot_balance_retains_asset_and_free_locked_amounts() {
    let account: spot::rest_models::GetAccountResponse = serde_json::from_value(json!({
        "balances":[{"asset":"这是测试币","free":"0.0000000000000000000000000001","locked":"2"}]
    }))
    .unwrap();
    let balance = &account.balances[0];
    assert_eq!(balance.asset.as_str(), "这是测试币");
    assert_eq!(
        balance.free,
        Decimal::from_str_exact("0.0000000000000000000000000001").unwrap()
    );
    assert_eq!(balance.locked, Decimal::TWO);
    assert!(
        serde_json::from_value::<spot::rest_models::GetAccountResponse>(json!({
            "balances":[{"asset":"BTC","free":"1e-29","locked":"0"}]
        }))
        .is_err()
    );
}

#[test]
fn inverse_balances_and_contracts_have_their_own_wire_types() {
    let balances: coinm::rest_models::FuturesAccountBalanceResponse =
        serde_json::from_value(json!([
            {"asset":"BTC","balance":"0.1","withdrawAvailable":"0.02"}
        ]))
        .unwrap();
    assert_eq!(balances[0].asset.as_str(), "BTC");
    assert_eq!(balances[0].balance, Decimal::new(1, 1));
    let kline: coinm::wire::Kline = serde_json::from_value(json!([
        1, "1", "2", "1", "2", "100", 2, "0.5", 3, "40", "0.2", "0"
    ]))
    .unwrap();
    assert_eq!(kline.contract_volume, Decimal::new(100, 0));
    assert_eq!(kline.base_volume, Decimal::new(5, 1));
}

#[test]
fn spot_fractional_receive_window_has_no_rounding() {
    assert!(
        spot::rest_requests::GetAccount::new()
            .recv_window(Decimal::new(6_000_346, 3))
            .build()
            .is_ok()
    );
    assert!(
        spot::rest_requests::GetAccount::new()
            .recv_window(Decimal::new(12345, 4))
            .build()
            .is_err()
    );
    assert!(
        spot::rest_requests::GetAccount::new()
            .recv_window(Decimal::new(60001, 0))
            .build()
            .is_err()
    );
}

#[test]
fn spot_depth_events_and_snapshots_keep_their_update_ids() {
    use spot::{rest_models::DepthResponse, stream_models::DiffBookDepthEvent};
    let snapshot: DepthResponse =
        serde_json::from_value(json!({"lastUpdateId":100,"bids":[["1.10","2"]],"asks":[]}))
            .unwrap();
    assert_eq!(snapshot.last_update_id, Some(100));
    assert_eq!(snapshot.bids.unwrap()[0].price, Decimal::new(110, 2));
    let event: DiffBookDepthEvent = serde_json::from_value(
        json!({"e":"depthUpdate","E":1,"s":"BTCUSDT","U":101,"u":102,"b":[["1.10","0"]],"a":[]}),
    )
    .unwrap();
    assert_eq!((event.first_update_id, event.final_update_id), (101, 102));
    assert_eq!(event.b[0].quantity, Decimal::ZERO);
}

#[test]
fn coinm_depth_events_and_snapshots_keep_their_update_ids() {
    use coinm::{rest_models::OrderBookResponse, stream_models::DiffBookDepthStreamsEvent};
    let snapshot: OrderBookResponse =
        serde_json::from_value(json!({"lastUpdateId":100,"bids":[],"asks":[["2.5","7"]]})).unwrap();
    assert_eq!(snapshot.last_update_id, Some(100));
    assert_eq!(snapshot.asks.unwrap()[0].quantity(), Decimal::new(7, 0));
    let event: DiffBookDepthStreamsEvent = serde_json::from_value(json!({"e":"depthUpdate","E":1,"T":1,"s":"BTCUSD_PERP","U":99,"u":101,"pu":98,"b":[],"a":[["2.5","3"]]})).unwrap();
    assert_eq!(
        (
            event.first_update_id,
            event.final_update_id,
            event.previous_final_update_id
        ),
        (99, 101, 98)
    );
    assert_eq!(event.a[0].price(), Decimal::new(25, 1));
}

#[test]
fn coinm_conditional_algo_and_funding_evidence_decode_from_observed_wire() {
    use binance_client::Decimal as D;
    use coinm::rest_models::{
        CancelAlgoOrderResponse, FundingInfoResponse, NewAlgoOrderResponse, OpenAlgoOrdersResponse,
    };
    fn replies(recording: &str) -> Vec<String> {
        let recording: serde_json::Value = serde_json::from_str(recording).unwrap();
        let events = recording["events"].as_array().unwrap();
        events
            .iter()
            .map(|event| event["raw"].as_str().unwrap().to_owned())
            .collect()
    }
    // Demo replies to an authorized probe that placed, listed and cancelled one order.
    let algo = replies(include_str!(
        "fixtures/demo-coinm-algo-lifecycle-2026-10-03.json"
    ));
    let funding = replies(include_str!(
        "fixtures/demo-coinm-funding-info-2026-10-03.json"
    ));
    let ack: NewAlgoOrderResponse = serde_json::from_str(&algo[0]).unwrap();
    assert_eq!(ack.algo_id, 1_000_000_000_000_001);
    assert_eq!(
        ack.algo_status
            .as_ref()
            .map(coinm::enums::AlgoStatus::as_str),
        Some("NEW")
    );
    assert_eq!(
        ack.working_type
            .as_ref()
            .map(binance_client::coinm::enums::WorkingType::as_str),
        Some("CONTRACT_PRICE")
    );
    assert_eq!(ack.trigger_price, Some(D::from(10_000)));
    assert_eq!(ack.iceberg_quantity, None);

    let open: OpenAlgoOrdersResponse = serde_json::from_str(&algo[1]).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].actual_qty, Some(D::ZERO));
    assert!(!open[0].is_activated.unwrap_or(true));

    let cancel: CancelAlgoOrderResponse = serde_json::from_str(&algo[2]).unwrap();
    assert_eq!(cancel.algo_id, 1_000_000_000_000_001);
    assert_eq!(cancel.code, "200");

    let funding: FundingInfoResponse = serde_json::from_str(&funding[0]).unwrap();
    assert_eq!(funding.len(), 1);
    assert_eq!(
        funding[0].adjusted_funding_rate_cap,
        Some(D::from_str_exact("0.0075").unwrap())
    );
    assert_eq!(funding[0].update_time, None);
    assert_eq!(funding[0].disclaimer, Some(true));
    assert!(funding[0].last_funding_rate.is_none());
}

#[test]
fn coinm_conditional_algo_builder_enforces_the_notice_vocabulary() {
    use binance_client::{ClientOrderId, Decimal as D};
    let order = || {
        coinm::rest_requests::NewAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(Symbol::new("BTCUSD_PERP").unwrap())
            .side("SELL")
            .type_value("STOP_MARKET")
            .client_algo_id(ClientOrderId::new("caller/algo:1").unwrap())
    };
    // A STOP_MARKET conditional requires a trigger price.
    assert!(order().build().is_err());
    // A plain LIMIT type is not in the notice's conditional vocabulary.
    assert!(
        order()
            .type_value("LIMIT")
            .trigger_price(D::from(10_000))
            .build()
            .is_err()
    );
    // A TRAILING_STOP_MARKET requires quantity and callback rate.
    assert!(
        order()
            .type_value("TRAILING_STOP_MARKET")
            .callback_rate(D::from(2))
            .build()
            .is_err()
    );
    // The caller identity and the working price type survive to the wire.
    let request = order()
        .trigger_price(D::from(10_000))
        .quantity(D::ONE)
        .working_type("MARK_PRICE")
        .build()
        .unwrap();
    let wire = serde_json::to_value(&request).unwrap();
    assert_eq!(wire["clientAlgoId"], "caller/algo:1");
    assert_eq!(wire["workingType"], "MARK_PRICE");
    assert_eq!(wire["triggerPrice"], "10000");
    // Unset documented parameters stay absent.
    assert!(wire.get("priceMatch").is_none());
    assert!(wire.get("callbackRate").is_none());
}

#[test]
fn known_event_and_filter_evidence_cannot_be_invented() {
    use spot::rest_models::ExchangeInfoResponseSymbolsItemFiltersItem as Filter;
    assert!(
        serde_json::from_value::<spot::stream_models::ExecutionReportEvent>(
            json!({"e":"executionReport","E":1})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<coinm::stream_models::OrderTradeUpdateEvent>(
            json!({"e":"ORDER_TRADE_UPDATE","E":1,"T":1,"o":{}})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<Filter>(json!({"filterType":"PRICE_FILTER","tickSize":"0.1"}))
            .is_err()
    );
    let lot: Filter = serde_json::from_value(
        json!({"filterType":"MARKET_LOT_SIZE","minQty":"0","maxQty":"100","stepSize":"0"}),
    )
    .unwrap();
    assert!(matches!(lot, Filter::MarketLotSize(_)));
    let future: Filter = serde_json::from_value(
        json!({"filterType":"FUTURE_FILTER","token":"sensitive-future-value"}),
    )
    .unwrap();
    assert!(matches!(future, Filter::Unknown(_)));
    assert!(!format!("{future:?}").contains("sensitive-future-value"));
}

#[test]
fn spot_cancel_all_keeps_every_member_and_its_partial_evidence() {
    use spot::{rest_models::DeleteOpenOrdersResponse, wire::BatchResult};
    let result: DeleteOpenOrdersResponse = serde_json::from_value(json!([
        {"orderId":7,"clientOrderId":"original","origClientOrderId":"original","status":"CANCELED"},
        {"orderId":8,"price":"invalid-financial-value"},
        {"code":-2011,"msg":"unknown order"},
        {"code":-999_999,"msg":"future code"}
    ]))
    .unwrap();
    assert_eq!(result.len(), 4);
    assert!(
        matches!(&result[0], BatchResult::Success(spot::rest_models::DeleteOpenOrdersResponseItem::Order(v)) if v.order_id == 7)
    );
    assert!(matches!(&result[1], BatchResult::Unknown(_)));
    assert!(
        matches!(&result[2], BatchResult::Failure(v) if v.outcome() == binance_client::Outcome::Rejected)
    );
    assert!(
        matches!(&result[3], BatchResult::Failure(v) if v.outcome() == binance_client::Outcome::Unknown)
    );
}

#[test]
fn websocket_ticker_financials_cannot_fall_back_to_raw_envelope_maps() {
    use spot::ws_models::TickerPriceResponse;
    assert!(
        serde_json::from_value::<TickerPriceResponse>(
            json!({"symbol":"BTCUSDT","price":"invalid-financial-value"})
        )
        .is_err()
    );
}

#[test]
fn coinm_trade_query_keeps_the_catalog_string_order_identity() {
    let request = coinm::rest_requests::AccountTradeList::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap())
        .order_id("9223372036854775807");
    assert_eq!(
        serde_json::to_value(request).unwrap()["orderId"],
        "9223372036854775807"
    );
}

/// Each column has its own value, so a column read into another field is a failure.
#[test]
fn every_candle_reads_each_column_into_its_own_field() {
    let wire = json!([1, "2", "3", "4", "5", "6", 7, "8", 9, "10", "11", "12"]);
    macro_rules! assert_columns {
        ($kline:ty, $volume:ident, $other:ident, $taker:ident, $taker_other:ident) => {{
            let candle: $kline = serde_json::from_value(wire.clone()).unwrap();
            let times = (candle.open_time, candle.close_time, candle.trades);
            assert_eq!(times, (1, 7, 9));
            let prices = [candle.open, candle.high, candle.low, candle.close];
            assert_eq!(prices, [2, 3, 4, 5].map(Decimal::from));
            let volumes = [
                candle.$volume,
                candle.$other,
                candle.$taker,
                candle.$taker_other,
            ];
            assert_eq!(volumes, [6, 8, 10, 11].map(Decimal::from));
            assert_eq!(candle.reserved, json!("12"));
            assert_eq!(serde_json::to_value(&candle).unwrap(), wire);
        }};
    }
    assert_columns!(
        spot::wire::Kline,
        volume,
        quote_volume,
        taker_buy_volume,
        taker_buy_quote_volume
    );
    assert_columns!(
        usdm::wire::Kline,
        volume,
        quote_volume,
        taker_buy_volume,
        taker_buy_quote_volume
    );
    assert_columns!(
        options::wire::Kline,
        volume,
        quote_volume,
        taker_buy_volume,
        taker_buy_quote_volume
    );
    assert_columns!(
        alpha::Kline,
        volume,
        quote_volume,
        taker_buy_base_volume,
        taker_buy_quote_volume
    );
    assert_columns!(
        coinm::wire::Kline,
        contract_volume,
        base_volume,
        taker_buy_contract_volume,
        taker_buy_base_volume
    );
}

#[test]
fn futures_price_candles_keep_ignored_columns_without_volume_claims() {
    use usdm::{rest_models as usdm_models, wire::PriceKline};
    let wire = json!([[
        1, "-0.0001", "0.0002", "-0.0003", "0.0001", "c5", 2, "c7", 8, "c9", "c10", "c11"
    ]]);
    let ignored = [5, 7, 8, 9, 10, 11].map(|column| wire[0][column].clone());
    let index: usdm_models::IndexPriceKlineCandlestickDataResponse =
        serde_json::from_value(wire.clone()).unwrap();
    let mark: usdm_models::MarkPriceKlineCandlestickDataResponse =
        serde_json::from_value(wire.clone()).unwrap();
    let premium: usdm_models::PremiumIndexKlineDataResponse =
        serde_json::from_value(wire.clone()).unwrap();
    let coinm: Vec<coinm::wire::PriceKline> = serde_json::from_value(wire.clone()).unwrap();
    for candles in [index, mark, premium, coinm] {
        let [candle]: &[PriceKline; 1] = candles.as_slice().try_into().unwrap();
        assert_eq!((candle.open_time, candle.close_time), (1, 2));
        let prices = [candle.open, candle.high, candle.low, candle.close];
        assert_eq!(prices, [-1, 2, -3, 1].map(|price| Decimal::new(price, 4)));
        assert_eq!(candle.ignored_columns, ignored);
        assert_eq!(serde_json::to_value(&candles).unwrap(), wire);
    }
    for (column, malformed) in [(0, json!("x")), (1, json!("1x")), (4, json!(""))] {
        let mut row = wire[0].clone();
        row[column] = malformed;
        assert!(serde_json::from_value::<PriceKline>(row).is_err());
    }
    assert!(
        serde_json::from_value::<binance_client::usdm::ws_models::SymbolOrderBookTickerResponse>(
            json!({"symbol":"BTCUSDT","bidPrice":"invalid-financial-value"})
        )
        .is_err()
    );
}
