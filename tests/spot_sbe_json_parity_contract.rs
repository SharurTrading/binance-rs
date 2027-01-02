// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! One Spot message, sent as JSON or as SBE, reaches the caller as the same native value.
//!
//! The SBE bytes come from the pinned official schema through the binary corpus; the
//! JSON is written out here with the spellings and exact decimals the venue documents.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
// One execution report has more members than the default expansion depth of `json!`.
#![recursion_limit = "256"]
use binance_client::spot::{
    enums::{SelfTradePreventionMode, SymbolStatus},
    rest_models as rest, sbe, stream_models, ws_models as ws,
};
use binance_client::{Asset, Decimal, StatedIdentity, Symbol, WeightPools, spot};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const MICROS: i64 = 1_700_000_000_000_000;

fn wire(id: &str) -> Vec<u8> {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let case = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["id"] == id)
        .unwrap_or_else(|| panic!("no corpus case {id}"));
    let hex = case["hex"].as_str().unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

fn binary<T: DeserializeOwned>(id: &str) -> T {
    sbe::decode_api(&wire(id)).unwrap()
}

fn decimal(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

fn expired_order() -> Value {
    json!({
        "symbol": "BTCUSDT", "orderId": 1, "orderListId": 1, "clientOrderId": "audit-1",
        "transactTime": MICROS, "price": "0.00000001", "origQty": "0.01", "executedQty": "0.01",
        "cummulativeQuoteQty": "0.00000001", "status": "EXPIRED", "timeInForce": "GTC",
        "type": "MARKET", "side": "BUY", "stopPrice": "0.00000001", "trailingDelta": 1,
        "trailingTime": MICROS, "workingTime": MICROS, "icebergQty": "0.01", "strategyId": 1,
        "strategyType": 1, "orderCapacity": "PRINCIPAL", "workingFloor": "EXCHANGE",
        "selfTradePreventionMode": "TRANSFER", "tradeGroupId": 1, "preventedQuantity": "0.01",
        "usedSor": false, "origQuoteOrderQty": "0.00000001", "pegPriceType": "PRIMARY_PEG",
        "pegOffsetType": "PRICE_LEVEL", "pegOffsetValue": 1, "peggedPrice": "0.00000001",
        "expiryReason": "INSUFFICIENT_QUOTE_NOTIONAL_LIMIT", "quoteNotionalLimit": "90.00000001",
        "fills": [{"matchType": "AUTO_MATCH", "price": "0.00000001", "qty": "0.01",
            "commission": "0.01", "tradeId": 1, "allocId": 1, "commissionAsset": "BTC"}],
        "preventedMatches": [{"preventedMatchId": 1, "makerOrderId": 1, "price": "0.0000025",
            "takerPreventedQuantity": "0.01", "makerPreventedQuantity": "0.01",
            "effectiveSelfTradePreventionMode": "DECREMENT", "makerSymbol": "BTCUSDT"}]
    })
}

#[test]
fn an_order_that_spent_its_quote_notional_limit_is_equal_in_both_formats() {
    let id = "api_302_quote_notional_limit_reached";
    let order: rest::NewOrderResponse = binary(id);
    assert_eq!(order.quote_notional_limit, Some(decimal("90.00000001")));
    assert_eq!(order.order_capacity.as_deref(), Some("PRINCIPAL"));
    assert_eq!(order.trade_group_id, Some(1));
    let fill = &order.fills.as_ref().unwrap()[0];
    assert_eq!(fill.match_type.as_deref(), Some("AUTO_MATCH"));
    assert_eq!(fill.alloc_id, Some(1));
    assert_eq!(
        order.expiry_reason.as_deref(),
        Some("INSUFFICIENT_QUOTE_NOTIONAL_LIMIT")
    );
    let matched = &order.prevented_matches.as_ref().unwrap()[0];
    assert_eq!(matched.price, Some(decimal("0.0000025")));
    assert_eq!(
        matched.effective_self_trade_prevention_mode,
        Some(SelfTradePreventionMode::Decrement)
    );
    assert_eq!(order, serde_json::from_value(expired_order()).unwrap());
    assert_eq!(
        binary::<ws::OrderPlaceResponse>(id),
        serde_json::from_value(expired_order()).unwrap()
    );
}

#[test]
fn an_execution_report_is_equal_in_both_formats() {
    let json = json!({
        "e": "executionReport", "E": MICROS, "T": MICROS, "O": MICROS, "W": MICROS, "i": 1,
        "g": 1, "q": "0.01", "p": "0.00000001", "Q": "0.00000001", "F": "0.01",
        "P": "0.00000001", "o": "MARKET", "S": "BUY", "f": "GTC", "x": "EXPIRED",
        "X": "EXPIRED", "t": 1, "I": 1, "z": "0.01", "Z": "0.00000001", "l": "0.01",
        "L": "0.00000001", "Y": "0.00000001", "n": "0.01", "w": false, "m": false, "M": false,
        "b": "AUTO_MATCH", "V": "TRANSFER", "y": "PRINCIPAL", "k": "EXCHANGE", "uS": false,
        "a": 1, "d": 1, "D": MICROS, "u": 1, "A": "0.01", "B": "0.01", "v": 1, "pl": "0.01",
        "pL": "0.00000001", "pY": "0.00000001", "J": 1, "j": 1, "U": 1, "gP": "PRIMARY_PEG",
        "gOT": "PRICE_LEVEL", "gOV": 1, "gp": "0.00000001", "eR": "EXHAUSTED",
        "Qq": "90.00000001", "eV": "DECREMENT", "s": "BTCUSDT", "c": "audit-1",
        "C": "audit-1", "N": "BTC", "r": "NONE", "Cs": "BTCUSDT"
    });
    let mut envelope: Value = binary("api_603_exhausted_with_applied_prevention_mode");
    let report: stream_models::ExecutionReportEvent =
        serde_json::from_value(envelope["event"].take()).unwrap();
    assert_eq!(report.qq, Some(decimal("90.00000001")));
    assert_eq!(report.e_v, Some(SelfTradePreventionMode::Decrement));
    assert_eq!(report.y.as_deref(), Some("PRINCIPAL"));
    assert_eq!(report.upper_v, Some(SelfTradePreventionMode::Transfer));
    assert_eq!(report, serde_json::from_value(json).unwrap());
}

/// The venue omits these fields from JSON and sends their null value in SBE.
#[test]
fn an_order_without_the_new_facts_states_none_of_them() {
    let order: rest::NewOrderResponse = binary("api_302_empty");
    assert_eq!(order.quote_notional_limit, None);
    let mut envelope: Value = binary("api_603_empty");
    let report: stream_models::ExecutionReportEvent =
        serde_json::from_value(envelope["event"].take()).unwrap();
    assert_eq!((report.qq, report.e_v), (None, None));
}

#[test]
fn a_symbol_states_the_same_flags_and_status_in_both_formats() {
    let json = json!({
        "rateLimits": [{"rateLimitType": "RAW_REQUESTS", "interval": "SECOND", "intervalNum": 1,
            "limit": 1}],
        "exchangeFilters": [{"filterType": "EXCHANGE_MAX_NUM_ORDERS", "maxNumOrders": 1}],
        "symbols": [{
            "status": "CANCEL_ONLY", "baseAssetPrecision": 1, "quoteAssetPrecision": 1,
            "baseCommissionPrecision": 1, "quoteCommissionPrecision": 1, "orderTypes": [],
            "icebergAllowed": false, "ocoAllowed": false, "otoAllowed": false,
            "quoteOrderQtyMarketAllowed": false, "allowTrailingStop": false,
            "cancelReplaceAllowed": false, "amendAllowed": false, "isSpotTradingAllowed": false,
            "isMarginTradingAllowed": false, "defaultSelfTradePreventionMode": "NONE",
            "allowedSelfTradePreventionModes": [], "pegInstructionsAllowed": false,
            "opoAllowed": true, "marketQuoteNotionalLimitAllowed": true,
            "limitQuoteNotionalLimitAllowed": false,
            "filters": [{"filterType": "PRICE_FILTER", "minPrice": "0.01", "maxPrice": "0.01",
                "tickSize": "0.01"}],
            "permissionSets": [["audit-1"]], "symbol": "BTCUSDT", "baseAsset": "BTC",
            "quoteAsset": "BTC"
        }],
        "sors": [{"symbols": ["BTCUSDT"], "baseAsset": "BTC"}]
    });
    let id = "api_103_quote_notional_limit_flags";
    let info: rest::ExchangeInfoResponse = binary(id);
    let symbol = &info.symbols.as_ref().unwrap()[0];
    assert_eq!(symbol.status, Some(SymbolStatus::CancelOnly));
    assert_eq!(symbol.opo_allowed, Some(true));
    assert_eq!(symbol.market_quote_notional_limit_allowed, Some(true));
    assert_eq!(symbol.limit_quote_notional_limit_allowed, Some(false));
    assert_eq!(info, serde_json::from_value(json.clone()).unwrap());
    assert_eq!(
        binary::<ws::ExchangeInfoResponse>(id),
        serde_json::from_value(json).unwrap()
    );
}

/// Every template that echoes an order carries its limit into the typed model.
#[test]
fn every_order_response_types_the_quote_notional_limit() {
    let limit = Some(decimal("0.01"));
    macro_rules! states_the_limit {
        ($($case:literal => $model:ty, |$value:ident| $read:expr;)+) => {$({
            let $value: $model = binary($case);
            assert_eq!($read, limit, "{} {}", $case, stringify!($model));
        })+};
    }
    states_the_limit! {
        "api_301_populated" => rest::NewOrderResponse, |v| v.quote_notional_limit;
        "api_301_populated" => ws::OrderPlaceResponse, |v| v.quote_notional_limit;
        "api_304_populated" => rest::GetOrderResponse, |v| v.quote_notional_limit;
        "api_304_populated" => ws::OrderStatusResponse, |v| v.quote_notional_limit;
        "api_305_populated" => rest::DeleteOrderResponse, |v| match v {
            rest::DeleteOrderResponse::Order(order) => order.quote_notional_limit,
            other => panic!("unexpected cancel reply {other:?}"),
        };
        "api_305_populated" => ws::OrderCancelResponse, |v| match v {
            ws::OrderCancelResponse::Order(order) => order.quote_notional_limit,
            other => panic!("unexpected cancel reply {other:?}"),
        };
        "api_308_populated" => rest::AllOrdersResponse, |v| v[0].quote_notional_limit;
        "api_308_populated" => rest::GetOpenOrdersResponse, |v| v[0].quote_notional_limit;
        "api_308_populated" => ws::AllOrdersResponse, |v| v[0].quote_notional_limit;
        "api_308_populated" => ws::OpenOrdersStatusResponse, |v| v[0].quote_notional_limit;
        "api_310_populated" => rest::OrderListOcoResponse, |v| v.order_reports.unwrap()[0].quote_notional_limit;
        "api_311_populated" => rest::OrderListOtoResponse, |v| v.order_reports.unwrap()[0].quote_notional_limit;
        "api_311_populated" => ws::OrderListPlaceOtocoResponse, |v| v.order_reports.unwrap()[0].quote_notional_limit;
        "api_312_populated" => rest::DeleteOrderListResponse, |v| v.order_reports.unwrap()[0].quote_notional_limit;
        "api_312_populated" => ws::OrderListCancelResponse, |v| v.order_reports.unwrap()[0].quote_notional_limit;
        "api_317_populated" => rest::OrderAmendKeepPriorityResponse, |v| v.amended_order.unwrap().quote_notional_limit;
        "api_317_populated" => ws::OrderAmendKeepPriorityResponse, |v| v.amended_order.unwrap().quote_notional_limit;
    }
}

/// The JSON pages do not show these fields, and the SBE schema states them.
#[test]
fn the_fields_that_only_sbe_states_are_typed() {
    let account: rest::GetAccountResponse = binary("api_400_populated");
    assert_eq!(account.trade_group_id, Some(1));
    let reduce_only = account.reduce_only_assets.unwrap();
    assert_eq!(
        reduce_only,
        [StatedIdentity::Named(Asset::new("BTC").unwrap())]
    );

    let allocations: rest::MyAllocationsResponse = binary("api_404_populated");
    assert_eq!(allocations[0].source_trade_id, Some(1));
    assert_eq!(allocations[0].source_allocation_id, Some(1));
    let source = allocations[0].source_symbol.as_ref();
    assert_eq!(source.map(Symbol::as_str), Some("BTCUSDT"));

    let subscriptions: ws::SessionSubscriptionsResponse = binary("api_54_populated");
    assert_eq!(subscriptions[0].expiration_time, Some(MICROS));

    let cancelled: ws::OrderListCancelResponse = binary("api_312_populated");
    let report = &cancelled.order_reports.unwrap()[0];
    let original = report.orig_client_order_id.as_ref();
    assert_eq!(original.map(spot::ClientOrderId::as_str), Some("audit-1"));

    let refused: spot::wire::BatchFailure = serde_json::from_value(json!({
        "code": -1015, "msg": null, "serverTime": MICROS, "retryAfter": MICROS + 1, "data": null
    }))
    .unwrap();
    assert_eq!(refused.server_time, Some(MICROS));
    assert_eq!(refused.retry_after, Some(MICROS + 1));
    assert_eq!(refused.data, None);
}

#[test]
fn a_reply_in_a_retired_schema_is_refused_by_name() {
    let mut old = wire("api_302_populated");
    old[6..8].copy_from_slice(&4_u16.to_le_bytes());
    assert!(matches!(
        sbe::decode_api::<Value>(&old),
        Err(binance_client::Error::BinaryDecode {
            schema_id: Some(3),
            version: Some(4),
            template_id: Some(302),
            reason: "unsupported binary schema",
            ..
        })
    ));
}

#[tokio::test]
async fn the_api_socket_reports_the_shutdown_time_from_a_binary_notice() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_websockets::{Limits, Message, ServerBuilder};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut peer) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap();
        peer.send(Message::binary(wire("api_610_stated_shutdown_time")))
            .await
            .unwrap();
        while let Some(frame) = peer.next().await {
            if frame.unwrap().is_close() {
                break;
            }
        }
    });
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&endpoint)
        .unwrap();
    let (client, mut events, driver) = spot::WsClient::connect_sbe(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    assert!(matches!(
        events.recv().await,
        Some(spot::ApiEvent::Established(_))
    ));
    let Some(spot::ApiEvent::ServerShutdown {
        shutdown_time,
        payload,
        ..
    }) = events.recv().await
    else {
        panic!("expected the shutdown notice")
    };
    assert_eq!(shutdown_time.unwrap(), Some(1_700_000_600_000_000));
    assert_eq!(payload.as_value()["E"], MICROS);
    client.close().await.unwrap();
    assert!(matches!(
        events.recv().await,
        Some(spot::ApiEvent::Retired(_))
    ));
    owner.await.unwrap().unwrap();
    server.await.unwrap();
}
