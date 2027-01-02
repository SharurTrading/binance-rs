// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Documented response enumerations retain known variants and exact future spellings.
#![allow(clippy::unwrap_used, reason = "synthetic protocol assertions")]

use binance_client::{coinm, convert, spot, sub_account, usdm, wallet};
use serde_json::json;

#[allow(dead_code, reason = "shared recorder; public reads open no stream")]
#[path = "support/recording.rs"]
mod recording;

#[path = "support/recording_folder.rs"]
mod recording_folder;

#[allow(dead_code, reason = "shared fixtures; only the HTTP one is used here")]
mod support;

macro_rules! strings {
    ($ty:path, $values:expr) => {{
        use $ty as Enum;
        for spelling in $values {
            let decoded: Enum = serde_json::from_value(json!(spelling)).unwrap();
            assert!(!matches!(decoded, Enum::Unknown(_)), "documented {spelling}");
            assert_eq!(decoded.as_str(), spelling);
            assert_eq!(serde_json::to_value(&decoded).unwrap(), json!(spelling));
        }
        for spelling in ["VENUE_FUTURE_VALUE", "future value", ""] {
            let decoded: Enum = serde_json::from_value(json!(spelling)).unwrap();
            assert!(matches!(&decoded, Enum::Unknown(value) if value == spelling));
            assert_eq!(serde_json::to_value(decoded).unwrap(), json!(spelling));
        }
        assert!(serde_json::from_value::<Enum>(json!(null)).is_err());
        assert!(serde_json::from_value::<Enum>(json!(3)).is_err());
    }};
}

#[test]
fn futures_documented_order_values_round_trip_without_borrowing_other_markets() {
    strings!(usdm::enums::OrderSide, ["BUY", "SELL"]);
    strings!(coinm::enums::OrderSide, ["BUY", "SELL"]);
    strings!(
        usdm::enums::OrderStatus,
        [
            "NEW",
            "PARTIALLY_FILLED",
            "FILLED",
            "CANCELED",
            "REJECTED",
            "EXPIRED",
            "EXPIRED_IN_MATCH"
        ]
    );
    strings!(
        coinm::enums::OrderStatus,
        [
            "NEW",
            "PARTIALLY_FILLED",
            "FILLED",
            "CANCELED",
            "EXPIRED",
            "EXPIRED_IN_MATCH"
        ]
    );
    strings!(
        usdm::enums::OrderType,
        [
            "LIMIT",
            "MARKET",
            "STOP",
            "STOP_MARKET",
            "TAKE_PROFIT",
            "TAKE_PROFIT_MARKET",
            "TRAILING_STOP_MARKET",
            "LIQUIDATION"
        ]
    );
    strings!(
        coinm::enums::OrderType,
        [
            "LIMIT",
            "MARKET",
            "STOP",
            "STOP_MARKET",
            "TAKE_PROFIT",
            "TAKE_PROFIT_MARKET",
            "TRAILING_STOP_MARKET",
            "LIQUIDATION"
        ]
    );
    strings!(usdm::enums::PositionSide, ["BOTH", "LONG", "SHORT"]);
    strings!(coinm::enums::PositionSide, ["BOTH", "LONG", "SHORT"]);
    strings!(
        usdm::enums::TimeInForce,
        ["GTC", "IOC", "FOK", "GTX", "GTD", "RPI", "OTC", "GTE_GTC"]
    );
    strings!(
        coinm::enums::TimeInForce,
        ["GTC", "IOC", "FOK", "GTX", "GTD", "GTE_GTC"]
    );
    strings!(usdm::enums::WorkingType, ["MARK_PRICE", "CONTRACT_PRICE"]);
    strings!(coinm::enums::WorkingType, ["MARK_PRICE", "CONTRACT_PRICE"]);
    strings!(
        usdm::enums::PriceMatch,
        [
            "NONE",
            "OPPONENT",
            "OPPONENT_5",
            "OPPONENT_10",
            "OPPONENT_20",
            "QUEUE",
            "QUEUE_5",
            "QUEUE_10",
            "QUEUE_20"
        ]
    );
    strings!(
        coinm::enums::PriceMatch,
        [
            "NONE",
            "OPPONENT",
            "OPPONENT_5",
            "OPPONENT_10",
            "OPPONENT_20",
            "QUEUE",
            "QUEUE_5",
            "QUEUE_10",
            "QUEUE_20"
        ]
    );
}

#[test]
fn spot_order_and_exchange_information_values_round_trip() {
    strings!(spot::enums::OrderSide, ["BUY", "SELL"]);
    strings!(
        spot::enums::OrderType,
        [
            "LIMIT",
            "MARKET",
            "STOP_LOSS",
            "STOP_LOSS_LIMIT",
            "TAKE_PROFIT",
            "TAKE_PROFIT_LIMIT",
            "LIMIT_MAKER"
        ]
    );
    strings!(
        spot::enums::OrderStatus,
        [
            "NEW",
            "PENDING_NEW",
            "PARTIALLY_FILLED",
            "FILLED",
            "CANCELED",
            "PENDING_CANCEL",
            "REJECTED",
            "EXPIRED",
            "EXPIRED_IN_MATCH"
        ]
    );
    strings!(spot::enums::TimeInForce, ["GTC", "IOC", "FOK"]);
    strings!(
        spot::enums::SelfTradePreventionMode,
        [
            "NONE",
            "EXPIRE_MAKER",
            "EXPIRE_TAKER",
            "EXPIRE_BOTH",
            "DECREMENT",
            "TRANSFER"
        ]
    );
    strings!(
        spot::enums::ListStatusType,
        ["RESPONSE", "EXEC_STARTED", "UPDATED", "ALL_DONE"]
    );
    strings!(
        spot::enums::ListOrderStatus,
        ["EXECUTING", "ALL_DONE", "REJECT"]
    );
    strings!(spot::enums::ContingencyType, ["OCO", "OTO"]);
    strings!(
        spot::enums::ExecutionType,
        [
            "NEW",
            "CANCELED",
            "REPLACED",
            "REJECTED",
            "TRADE",
            "EXPIRED",
            "TRADE_PREVENTION"
        ]
    );
}

#[test]
fn kline_month_and_minute_intervals_remain_distinct() {
    let minute: usdm::enums::KlineInterval = serde_json::from_value(json!("1m")).unwrap();
    let month: usdm::enums::KlineInterval = serde_json::from_value(json!("1M")).unwrap();
    assert_eq!(minute, usdm::enums::KlineInterval::Minute1);
    assert_eq!(month, usdm::enums::KlineInterval::Month1);
    assert_ne!(minute, month);
    strings!(
        usdm::enums::KlineInterval,
        [
            "1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "3d",
            "1w", "1M"
        ]
    );
    strings!(
        coinm::enums::KlineInterval,
        [
            "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "3d", "1w",
            "1M"
        ]
    );
}

#[test]
fn futures_order_models_type_known_and_future_order_evidence() {
    let wire = json!({"orderId":1,"symbol":"BTCUSDT","side":"BUY","positionSide":"BOTH","status":"NEW","type":"LIMIT","origType":"LIMIT","timeInForce":"GTC","workingType":"CONTRACT_PRICE","priceMatch":"NONE","selfTradePreventionMode":"VENUE_FUTURE_VALUE"});
    let rest: usdm::rest_models::NewOrderResponse = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(rest.side, Some(usdm::enums::OrderSide::Buy));
    assert_eq!(rest.status, Some(usdm::enums::OrderStatus::New));
    assert!(
        matches!(rest.self_trade_prevention_mode, Some(usdm::enums::SelfTradePreventionMode::Unknown(ref value)) if value == "VENUE_FUTURE_VALUE")
    );
    let ws: usdm::ws_models::NewOrderResponse = serde_json::from_value(wire).unwrap();
    assert_eq!(ws.side, Some(usdm::enums::OrderSide::Buy));
    assert_eq!(serde_json::to_value(rest).unwrap()["side"], "BUY");
}

#[test]
fn contract_spellings_without_evidence_for_their_market_stay_unknown() {
    // Weekly types are recorded for USDⓈ-M listings only. `PERPETUAL DELIVERING`
    // is on COIN-M's Chinese page; the English page spells it with an underscore.
    for spelling in ["CURRENT_WEEK", "NEXT_WEEK", "PERPETUAL DELIVERING"] {
        let value: coinm::enums::ContractType = serde_json::from_value(json!(spelling)).unwrap();
        assert!(matches!(&value, coinm::enums::ContractType::Unknown(v) if v == spelling));
        assert_eq!(serde_json::to_value(value).unwrap(), json!(spelling));
    }
}

#[test]
fn sub_account_documented_account_types_round_trip() {
    strings!(
        sub_account::enums::AccountType,
        [
            "SPOT",
            "USDT_FUTURE",
            "COIN_FUTURE",
            "MARGIN",
            "ISOLATED_MARGIN",
            "ALPHA"
        ]
    );
}

#[test]
fn convert_order_status_retains_typed_native_receipt() {
    let receipt: convert::rest_models::AcceptQuoteResponse = serde_json::from_value(json!({"orderId":"933256278426274426","createTime":1_623_381_330_472_i64,"orderStatus":"SUCCESS"})).unwrap();
    assert_eq!(receipt.order_status, convert::enums::OrderStatus::Success);
    assert_eq!(
        serde_json::to_value(receipt).unwrap()["orderStatus"],
        "SUCCESS"
    );
}

macro_rules! integers {
    ($ty:path, $values:expr) => {{
        use $ty as Enum;
        for code in $values {
            let decoded: Enum = serde_json::from_value(json!(code)).unwrap();
            assert!(!matches!(decoded, Enum::Unknown(_)), "documented code {code}");
            assert_eq!(decoded.value(), code);
            assert_eq!(serde_json::to_value(decoded).unwrap(), json!(code));
        }
        for code in [-100_i64, 999] {
            let decoded: Enum = serde_json::from_value(json!(code)).unwrap();
            assert!(matches!(decoded, Enum::Unknown(value) if value == code));
            assert_eq!(serde_json::to_value(decoded).unwrap(), json!(code));
        }
        assert!(serde_json::from_value::<Enum>(json!("1")).is_err());
        assert!(serde_json::from_value::<Enum>(json!(1.5)).is_err());
    }};
}

#[test]
fn usdm_remaining_documented_values_keep_native_shape() {
    strings!(
        usdm::enums::FilterType,
        [
            "PRICE_FILTER",
            "LOT_SIZE",
            "MARKET_LOT_SIZE",
            "MAX_NUM_ORDERS",
            "MAX_NUM_ALGO_ORDERS",
            "PERCENT_PRICE",
            "MIN_NOTIONAL"
        ]
    );
    strings!(
        usdm::enums::ExecutionType,
        [
            "NEW",
            "CANCELED",
            "CALCULATED",
            "EXPIRED",
            "TRADE",
            "AMENDMENT"
        ]
    );
    strings!(
        usdm::enums::AlgoStatus,
        [
            "NEW",
            "CANCELED",
            "TRIGGERING",
            "TRIGGERED",
            "FINISHED",
            "REJECTED",
            "EXPIRED"
        ]
    );
    strings!(usdm::enums::AlgoType, ["CONDITIONAL"]);
    strings!(
        usdm::enums::SelfTradePreventionMode,
        ["NONE", "EXPIRE_TAKER", "EXPIRE_BOTH", "EXPIRE_MAKER"]
    );
}

#[test]
fn coinm_remaining_documented_values_keep_native_shape() {
    strings!(
        coinm::enums::FilterType,
        [
            "PRICE_FILTER",
            "LOT_SIZE",
            "MARKET_LOT_SIZE",
            "MAX_NUM_ORDERS",
            "PERCENT_PRICE"
        ]
    );
    strings!(
        coinm::enums::ExecutionType,
        [
            "NEW",
            "CANCELED",
            "CALCULATED",
            "EXPIRED",
            "TRADE",
            "AMENDMENT"
        ]
    );
    strings!(
        coinm::enums::AlgoStatus,
        [
            "NEW",
            "CANCELED",
            "TRIGGERING",
            "TRIGGERED",
            "FINISHED",
            "REJECTED",
            "EXPIRED"
        ]
    );
    strings!(coinm::enums::AlgoType, ["CONDITIONAL"]);
    strings!(
        coinm::enums::SelfTradePreventionMode,
        ["NONE", "EXPIRE_TAKER", "EXPIRE_BOTH", "EXPIRE_MAKER"]
    );
}

#[test]
fn spot_remaining_documented_values_keep_native_shape() {
    strings!(
        spot::enums::Permission,
        [
            "SPOT",
            "MARGIN",
            "LEVERAGED",
            "TRD_GRP_002",
            "TRD_GRP_003",
            "TRD_GRP_004",
            "TRD_GRP_005",
            "TRD_GRP_006",
            "TRD_GRP_007",
            "TRD_GRP_008",
            "TRD_GRP_009",
            "TRD_GRP_010",
            "TRD_GRP_011",
            "TRD_GRP_012",
            "TRD_GRP_013",
            "TRD_GRP_014",
            "TRD_GRP_015",
            "TRD_GRP_016",
            "TRD_GRP_017",
            "TRD_GRP_018",
            "TRD_GRP_019",
            "TRD_GRP_020",
            "TRD_GRP_021",
            "TRD_GRP_022",
            "TRD_GRP_023",
            "TRD_GRP_024",
            "TRD_GRP_025"
        ]
    );
    strings!(spot::enums::AllocationType, ["SOR"]);
    strings!(spot::enums::WorkingFloor, ["EXCHANGE", "SOR"]);
    strings!(
        spot::enums::KlineInterval,
        [
            "1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "3d",
            "1w", "1M"
        ]
    );
}

#[test]
fn wallet_remaining_documented_values_keep_native_shape() {
    integers!(wallet::enums::DepositStatus, [0, 1, 2, 6, 7, 8]);
    integers!(wallet::enums::WithdrawStatus, [0, 1, 2, 3, 4, 6, 7]);
    integers!(wallet::enums::TransferDirection, [0, 1]);
    integers!(wallet::enums::WalletType, [0, 1]);
    integers!(wallet::enums::DepositTravelRuleStatus, [0, 1]);
    integers!(wallet::enums::SystemStatus, [0, 1]);
    strings!(
        wallet::enums::TravelRuleVerificationStatus,
        ["PASSED", "PENDING", "REJECTED"]
    );
    integers!(wallet::enums::CloudMiningPaymentType, [248, 249]);
    strings!(wallet::enums::CloudMiningStatus, ["S"]);
}

#[test]
fn convert_remaining_documented_values_keep_native_shape() {
    strings!(
        convert::enums::OrderStatus,
        ["PROCESS", "ACCEPT_SUCCESS", "SUCCESS", "FAIL"]
    );
}

#[test]
fn exchange_information_fields_are_typed_in_rest_and_websocket_models() {
    let futures = json!({"symbol":"BTCUSDT","orderTypes":["LIMIT","FUTURE_TYPE"],"timeInForce":["GTC","FUTURE_TIME"],"filters":[{"filterType":"PRICE_FILTER"},{"filterType":"FUTURE_FILTER"}]});
    let value: usdm::rest_models::ExchangeInformationResponseSymbolsItem =
        serde_json::from_value(futures.clone()).unwrap();
    assert_eq!(
        value.order_types.as_ref().unwrap()[0],
        usdm::enums::OrderType::Limit
    );
    assert!(
        matches!(&value.order_types.as_ref().unwrap()[1], usdm::enums::OrderType::Unknown(v) if v=="FUTURE_TYPE")
    );
    assert_eq!(
        value.time_in_force.as_ref().unwrap()[0],
        usdm::enums::TimeInForce::Gtc
    );
    assert_eq!(
        value.filters.as_ref().unwrap()[0].filter_type,
        Some(usdm::enums::FilterType::PriceFilter)
    );
    assert_eq!(
        serde_json::to_value(value).unwrap()["filters"],
        futures["filters"]
    );
    let coin: coinm::rest_models::ExchangeInformationResponseSymbolsItem =
        serde_json::from_value(futures).unwrap();
    assert_eq!(
        coin.order_types.as_ref().unwrap()[0],
        coinm::enums::OrderType::Limit
    );
    let spot_wire = json!({"symbol":"BTCUSDT","status":"TRADING","orderTypes":["LIMIT"],"permissions":["SPOT","FUTURE_PERMISSION"],"permissionSets":[["MARGIN","FUTURE_PERMISSION"]],"defaultSelfTradePreventionMode":"NONE","allowedSelfTradePreventionModes":["NONE","FUTURE_STP"]});
    let rest: spot::rest_models::ExchangeInfoResponseSymbolsItem =
        serde_json::from_value(spot_wire.clone()).unwrap();
    assert_eq!(
        rest.permissions.as_ref().unwrap()[0],
        spot::enums::Permission::Spot
    );
    assert!(
        matches!(&rest.permission_sets.as_ref().unwrap()[0][1],spot::enums::Permission::Unknown(v) if v=="FUTURE_PERMISSION")
    );
    assert_eq!(
        serde_json::to_value(rest).unwrap()["permissionSets"],
        spot_wire["permissionSets"]
    );
    let ws: spot::ws_models::ExchangeInfoResponseSymbolsItem =
        serde_json::from_value(spot_wire).unwrap();
    assert_eq!(
        ws.default_self_trade_prevention_mode,
        Some(spot::enums::SelfTradePreventionMode::None)
    );
}

#[test]
fn native_order_and_kline_events_preserve_typed_evidence_and_financial_values() {
    let wire = json!({"e":"ORDER_TRADE_UPDATE","E":1,"T":1,"o":{"s":"BTCUSDT","c":"native-order","i":42,"q":"1","l":"1","z":"1","L":"1","T":1,"t":1,"S":"SELL","o":"LIMIT","f":"GTC","x":"TRADE","X":"FILLED","ps":"LONG","wt":"CONTRACT_PRICE","V":"NONE","pm":"NONE","p":"-0.123456789123456789"}});
    let event: usdm::stream_models::OrderTradeUpdateEvent =
        serde_json::from_value(wire.clone()).unwrap();
    let order = &event.o;
    assert_eq!(order.upper_s, usdm::enums::OrderSide::Sell);
    assert_eq!(order.upper_x, usdm::enums::OrderStatus::Filled);
    assert_eq!(order.x, usdm::enums::ExecutionType::Trade);
    assert_eq!(order.p.to_string(), "-0.123456789123456789");
    assert_eq!(serde_json::to_value(event).unwrap()["o"]["S"], "SELL");
    let coin: coinm::stream_models::OrderTradeUpdateEvent = serde_json::from_value(wire).unwrap();
    assert_eq!(coin.o.upper_x, coinm::enums::OrderStatus::Filled);
    let event: spot::stream_models::KlineEvent = serde_json::from_value(
        json!({"e":"kline","E":1,"s":"BTCUSDT","k":{"i":"1M","o":"1","c":"2","h":"3","l":"0"}}),
    )
    .unwrap();
    assert_eq!(event.k.i, Some(spot::enums::KlineInterval::Month1));
    let event: usdm::stream_models::AllMarketLiquidationOrderStreamsEvent = serde_json::from_value(
        json!({"e":"forceOrder","E":1,"o":{"S":"SELL","o":"LIMIT","f":"IOC","X":"FILLED"}}),
    )
    .unwrap();
    assert_eq!(
        event.o.as_ref().unwrap().f,
        Some(usdm::enums::TimeInForce::Ioc)
    );
}

#[test]
fn wallet_status_codes_remain_integer_and_future_codes_are_preserved() {
    let value:wallet::rest_models::DepositHistoryResponseItem=serde_json::from_value(json!({"coin":"BTC","amount":"0.001","status":1,"transferType":0,"walletType":0,"travelRuleStatus":1})).unwrap();
    assert_eq!(value.status, Some(wallet::enums::DepositStatus::Success));
    assert_eq!(value.wallet_type, Some(wallet::enums::WalletType::Spot));
    assert_eq!(serde_json::to_value(value).unwrap()["status"], 1);
    let value: wallet::rest_models::WithdrawHistoryResponseItem = serde_json::from_value(
        json!({"coin":"BTC","amount":"0.001","status":5,"transferType":1,"walletType":1}),
    )
    .unwrap();
    assert_eq!(
        value.status,
        Some(wallet::enums::WithdrawStatus::Unknown(5))
    );
    assert_eq!(serde_json::to_value(value).unwrap()["status"], 5);
}

#[test]
fn spot_sbe_exchange_information_decodes_into_the_same_typed_public_model() {
    // Official spot_3_6.xml, template 103: no fixed root fields; native groups.
    let mut wire = [0_u16, 103, 3, 6]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    wire.extend_from_slice(&11_u16.to_le_bytes());
    wire.extend_from_slice(&1_u32.to_le_bytes());
    wire.extend_from_slice(&[2, 1, 1]); // REQUEST_WEIGHT, MINUTE, intervalNum
    wire.extend_from_slice(&6000_i64.to_le_bytes());
    for (width, count) in [(0_u16, 0_u32), (22, 1)] {
        wire.extend_from_slice(&width.to_le_bytes());
        wire.extend_from_slice(&count.to_le_bytes());
    }
    wire.extend_from_slice(&[0, 8, 8, 8, 8]); // TRADING and precisions
    wire.extend_from_slice(&3_u16.to_le_bytes()); // MARKET and LIMIT bits
    wire.extend_from_slice(&[1; 9]); // native boolEnum fields
    wire.extend_from_slice(&[1, 3, 1]); // NONE; allowed NONE + EXPIRE_TAKER; peg bool
    wire.extend_from_slice(&[1, 0, 255]); // OPO, MARKET limit, unstated LIMIT limit
    for (width, count) in [(0_u16, 0_u32), (0, 1), (0, 2)] {
        wire.extend_from_slice(&width.to_le_bytes());
        wire.extend_from_slice(&count.to_le_bytes());
    }
    for text in ["SPOT", "FUTURE_PERMISSION", "BTCUSDT", "BTC", "USDT"] {
        wire.push(u8::try_from(text.len()).unwrap());
        wire.extend_from_slice(text.as_bytes());
    }
    wire.extend_from_slice(&0_u16.to_le_bytes());
    wire.extend_from_slice(&0_u32.to_le_bytes()); // sors
    let result: spot::rest_models::ExchangeInfoResponse = spot::sbe::decode_api(&wire).unwrap();
    assert_eq!(
        result.rate_limits.as_ref().unwrap()[0].rate_limit_type,
        Some(spot::enums::RateLimitType::RequestWeight)
    );
    assert_eq!(
        result.rate_limits.as_ref().unwrap()[0].interval,
        Some(spot::enums::RateLimitInterval::Minute)
    );
    let symbol = &result.symbols.as_ref().unwrap()[0];
    assert_eq!(symbol.status, Some(spot::enums::SymbolStatus::Trading));
    assert_eq!(symbol.opo_allowed, Some(true));
    assert_eq!(symbol.market_quote_notional_limit_allowed, Some(false));
    assert_eq!(symbol.limit_quote_notional_limit_allowed, None);
    assert_eq!(
        symbol.order_types.as_ref().unwrap(),
        &[
            spot::enums::OrderType::Market,
            spot::enums::OrderType::Limit
        ]
    );
    assert_eq!(
        symbol.default_self_trade_prevention_mode,
        Some(spot::enums::SelfTradePreventionMode::None)
    );
    assert!(
        matches!(&symbol.permission_sets.as_ref().unwrap()[0][1],spot::enums::Permission::Unknown(v) if v=="FUTURE_PERMISSION")
    );
    assert_eq!(
        serde_json::to_value(result).unwrap()["symbols"][0]["permissionSets"][0][1],
        "FUTURE_PERMISSION"
    );
}

/// The exchange listings that one run records: market, venue, host and path.
const LISTINGS: [(&str, &str, &str, &str); 4] = [
    (
        "usdm",
        "production",
        "https://fapi.binance.com",
        "/fapi/v1/exchangeInfo",
    ),
    (
        "usdm",
        "demo",
        "https://demo-fapi.binance.com",
        "/fapi/v1/exchangeInfo",
    ),
    (
        "coinm",
        "production",
        "https://dapi.binance.com",
        "/dapi/v1/exchangeInfo",
    ),
    (
        "coinm",
        "demo",
        "https://demo-dapi.binance.com",
        "/dapi/v1/exchangeInfo",
    ),
];

/// Explicitly invoked, unsigned exchange-information GETs on public production
/// and Demo (#80). Writes the minimal contract facts of one run to a file dated
/// by that run, never an account payload, and refuses to replace an earlier one.
/// A spelling that a run does not carry is not proven impossible.
#[tokio::test]
#[ignore = "explicit operator invocation required: public production and Demo exchangeInfo GETs"]
async fn record_exchange_information_enum_evidence() {
    let target = recording::Target::today("exchange-info").unwrap();
    record_listings(target, str::to_owned).await.unwrap();
}

/// Reads every listing, also after one of them failed, and only then says how it went.
/// `upstream` gives the address that stands for a Binance host.
async fn record_listings(
    target: recording::Target,
    upstream: impl Fn(&str) -> String,
) -> Result<(), String> {
    let observed = jiff::Timestamp::now();
    let date = observed.to_zoned_datetime(jiff::tz::TimeZone::UTC).date();
    let mut evidence = json!({"run":format!("exchange-info-enum-evidence-{date}"),
        "observedAtUnixSeconds":observed.as_second(),"credentialed":false,"usdm":{},"coinm":{}});
    let (mut answered, mut outcome) = (false, Ok(()));
    for (market, venue, host, path) in LISTINGS {
        let recorder = recording::Recorder::default();
        let relay = recorder.rest(&upstream(host)).await;
        let read = read_listing(market, venue, &relay.url).await;
        relay.finish().await;
        let mut listing = json!({"endpoint":format!("{host}{path}")});
        if let Some(reply) = recorder.events().get(0) {
            answered = true;
            listing["evidence"] = listing_facts(market, reply);
        }
        evidence[market][venue] = listing;
        outcome = outcome.and(read.map_err(|error| format!("{market} {venue}: {error}")));
    }
    if !answered {
        return outcome;
    }
    target.save_with(evidence, outcome)
}

/// Whether this crate can read the listing at `url`.
async fn read_listing(market: &str, venue: &str, url: &str) -> Result<(), String> {
    use recording::told;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    let listed = if market == "usdm" {
        let environment = match venue {
            "production" => usdm::Environment::Production,
            _ => usdm::Environment::Demo,
        };
        let config = told(usdm::Config::new(environment).and_then(|config| config.rest_url(url)))?;
        let request = usdm::rest_requests::ExchangeInformation::new();
        let client = told(usdm::RestClient::new(config))?;
        let reply = told(client.exchange_information(&request, deadline).await)?;
        reply.data.symbols.is_some()
    } else {
        let environment = match venue {
            "production" => coinm::Environment::Production,
            _ => coinm::Environment::Demo,
        };
        let config = told(coinm::Config::new(environment).and_then(|config| config.rest_url(url)))?;
        let request = coinm::rest_requests::ExchangeInformation::new();
        let client = told(coinm::RestClient::new(config))?;
        let reply = told(client.exchange_information(&request, deadline).await)?;
        reply.data.symbols.is_some()
    };
    listed
        .then_some(())
        .ok_or_else(|| "a listing without symbols".to_owned())
}

/// What a recording keeps of one listing: three fields of each row, with the values as Binance
/// sent them, or the code and message of a refusal. Of a reply that is not JSON, only the HTTP
/// status is left. COIN-M calls its status `contractStatus`. Taken from the raw reply, so it does
/// not depend on what this crate can read.
fn listing_facts(market: &str, reply: &serde_json::Value) -> serde_json::Value {
    let sent: serde_json::Value = reply["raw"]
        .as_str()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    let status = if market == "coinm" {
        "contractStatus"
    } else {
        "status"
    };
    let keep = |from: &serde_json::Value, fields: &[(&str, &str)]| -> serde_json::Value {
        fields
            .iter()
            .filter_map(|(kept, name)| Some(((*kept).to_owned(), from.get(name)?.clone())))
            .collect()
    };
    let mut facts = keep(&sent, &[("code", "code"), ("msg", "msg")]);
    facts["httpStatus"] = reply["httpStatus"].clone();
    if let Some(rows) = sent["symbols"].as_array() {
        let fields = [
            ("symbol", "symbol"),
            ("contractType", "contractType"),
            ("status", status),
        ];
        facts["symbols"] = rows.iter().map(|row| keep(row, &fields)).collect();
    }
    facts
}

/// Explicitly invoked, unsigned read of the COIN-M Demo funding information. Records the whole
/// reply as Binance sent it, also when this crate cannot read it; the recording of 2026-10-03
/// holds one of its rows.
#[tokio::test]
#[ignore = "explicit operator invocation required: public Demo fundingInfo GET"]
async fn record_coinm_demo_funding_information() {
    let target = recording::Target::today("demo-coinm-funding-info").unwrap();
    record_funding(target, "https://demo-dapi.binance.com")
        .await
        .unwrap();
}

/// `upstream` is Binance, or a stand-in for it.
async fn record_funding(target: recording::Target, upstream: &str) -> Result<(), String> {
    let recorder = recording::Recorder::default();
    let relay = recorder.rest(upstream).await;
    let config = coinm::Config::new(coinm::Environment::Demo)
        .and_then(|config| config.rest_url(&relay.url))
        .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    let reply = coinm::RestClient::new(config)
        .unwrap()
        .funding_info(&coinm::rest_requests::FundingInfo::new(), deadline)
        .await;
    relay.finish().await;
    let recording = json!({"run":"demo-coinm-funding-info",
        "observedAtUnixSeconds":jiff::Timestamp::now().as_second(),"credentialed":false,
        "endpoint":"https://demo-dapi.binance.com","events":recorder.events()});
    target.save_with(recording, recording::told(reply).map(drop))
}

/// The third listing holds a contract type of a new JSON type, the fourth is not JSON, and the
/// others are refused or readable. Each is kept, without the field that a recording leaves out.
#[tokio::test]
async fn a_listing_that_cannot_be_read_is_recorded_and_does_not_lose_the_others() {
    let bodies = [
        r#"{"symbols":[{"symbol":"BTCUSDT","pair":"BTCUSDT","contractType":"PERPETUAL","status":"TRADING"}]}"#,
        r#"{"code":-1003,"msg":"Too many requests."}"#,
        r#"{"symbols":[{"symbol":"BTCUSD_PERP","contractType":7,"contractStatus":"TRADING"}]}"#,
        "<html>Bad gateway</html>",
    ];
    let mut fixtures = Vec::new();
    for (body, status) in bodies.into_iter().zip([200, 400, 200, 502]) {
        fixtures.push(support::HttpFixture::new(status, "", body, None, false).await);
    }
    let folder = recording_folder::Folder::new("listings", "exchange-info");
    let ended = record_listings(folder.target(), |host| {
        let at = LISTINGS.iter().position(|listing| listing.2 == host);
        fixtures[at.unwrap()].url.clone()
    })
    .await;

    assert!(ended.unwrap_err().starts_with("usdm demo: "));
    let written = folder.written();
    assert_eq!(written["note"], recording::INCOMPLETE_NOTE);
    assert_eq!(
        LISTINGS.map(|(market, venue, ..)| written[market][venue]["evidence"].clone()),
        [
            json!({"httpStatus":200,"symbols":[{"symbol":"BTCUSDT","contractType":"PERPETUAL","status":"TRADING"}]}),
            json!({"httpStatus":400,"code":-1003,"msg":"Too many requests."}),
            json!({"httpStatus":200,"symbols":[{"symbol":"BTCUSD_PERP","contractType":7,"status":"TRADING"}]}),
            json!({"httpStatus":502}),
        ]
    );
    for fixture in fixtures {
        fixture.finish().await;
    }
}

#[tokio::test]
async fn funding_information_that_cannot_be_read_is_recorded_as_a_failed_run() {
    let body = r#"[{"symbol":"SUSHIUSDT","disclaimer":"true"}]"#;
    let fixture = support::HttpFixture::new(200, "", body, None, false).await;
    let folder = recording_folder::Folder::new("funding", "demo-coinm-funding-info");
    let ended = record_funding(folder.target(), &fixture.url).await;
    assert!(ended.unwrap_err().contains("ResponseDecodeFailed"));
    let written = folder.written();
    assert_eq!(written["note"], recording::INCOMPLETE_NOTE);
    assert_eq!(
        written["events"],
        json!([{"reply":"GET fundingInfo","httpStatus":200,"raw":body}])
    );
    fixture.finish().await;
}

/// Without an answer there is nothing to write, and the error still says what happened.
#[tokio::test]
async fn a_public_read_without_an_answer_writes_nothing_and_keeps_its_failure() {
    let fixture = support::HttpFixture::new(200, "", "{}", Some(99), false).await;
    let folder = recording_folder::Folder::new("unanswered", "demo-coinm-funding-info");
    let error = record_funding(folder.target(), &fixture.url)
        .await
        .unwrap_err();
    assert!(error.contains("Transport") && error.contains("nothing was recorded"));
    assert!(!folder.file().exists());

    let listings = recording_folder::Folder::new("unanswered-listings", "exchange-info");
    let ended = record_listings(listings.target(), |_| fixture.url.clone()).await;
    assert!(ended.unwrap_err().contains("Transport"));
    assert!(!listings.file().exists());
    fixture.finish().await;
}

fn assert_listing_decodes_by_name(evidence: &serde_json::Value, market: &str, venue: &str) {
    let listing = &evidence[market][venue]["evidence"];
    assert_eq!(listing["httpStatus"], 200, "{market}/{venue}");
    let symbols = listing["symbols"].as_array().unwrap();
    assert!(!symbols.is_empty(), "{market}/{venue}");
    for symbol in symbols {
        binance_client::Symbol::new(symbol["symbol"].as_str().unwrap()).unwrap();
        let contract = symbol["contractType"].clone();
        let status = symbol["status"].clone();
        if market == "usdm" {
            let decoded: usdm::enums::ContractType =
                serde_json::from_value(contract.clone()).unwrap();
            assert!(
                !matches!(decoded, usdm::enums::ContractType::Unknown(_)),
                "usdm/{venue} contractType {contract}"
            );
            assert_eq!(serde_json::to_value(decoded).unwrap(), contract);
            let decoded: usdm::enums::ContractStatus =
                serde_json::from_value(status.clone()).unwrap();
            assert!(
                !matches!(decoded, usdm::enums::ContractStatus::Unknown(_)),
                "usdm/{venue} status {status}"
            );
            assert_eq!(serde_json::to_value(decoded).unwrap(), status);
        } else {
            let decoded: coinm::enums::ContractType =
                serde_json::from_value(contract.clone()).unwrap();
            assert!(
                !matches!(decoded, coinm::enums::ContractType::Unknown(_)),
                "coinm/{venue} contractType {contract}"
            );
            assert_eq!(serde_json::to_value(decoded).unwrap(), contract);
            let decoded: coinm::enums::ContractStatus =
                serde_json::from_value(status.clone()).unwrap();
            assert!(
                !matches!(decoded, coinm::enums::ContractStatus::Unknown(_)),
                "coinm/{venue} status {status}"
            );
            assert_eq!(serde_json::to_value(decoded).unwrap(), status);
        }
    }
}

#[test]
fn dated_exchange_information_runs_hold_the_evidence_for_their_own_market() {
    for (source, run) in [
        (
            include_str!("fixtures/demo-exchange-info-2026-12-12.json"),
            "futures-followups-exchange-info-2026-12-12",
        ),
        (
            include_str!("fixtures/exchange-info-2027-01-01.json"),
            "exchange-info-enum-evidence-2027-01-01",
        ),
    ] {
        let evidence: serde_json::Value = serde_json::from_str(source).unwrap();
        assert_eq!(evidence["run"], run);
        assert!(evidence["observedAtUnixSeconds"].as_u64().is_some());
        assert_eq!(evidence["credentialed"], false);
        for market in ["usdm", "coinm"] {
            for venue in ["production", "demo"] {
                assert_listing_decodes_by_name(&evidence, market, venue);
            }
        }
        let carries = |market: &str, venue: &str, field: &str, spelling: &str| {
            let symbols = evidence[market][venue]["evidence"]["symbols"].as_array();
            symbols.unwrap().iter().any(|row| row[field] == spelling)
        };
        // On no page: these Demo listings are the evidence for the named variants.
        for (market, spelling) in [
            ("usdm", "CURRENT_WEEK"),
            ("usdm", "NEXT_WEEK"),
            ("usdm", "CURRENT_QUARTER DELIVERING"),
            ("coinm", "CURRENT_QUARTER DELIVERING"),
        ] {
            assert!(
                carries(market, "demo", "contractType", spelling),
                "{run}: {market} {spelling}"
            );
        }
        // No COIN-M listing carries a USDⓈ-M value. COIN-M names the documented
        // ones because its contract info stream also sends USDⓈ-M rows.
        for (field, spelling) in [
            ("contractType", "TRADIFI_PERPETUAL"),
            ("contractType", "CURRENT_MONTH"),
            ("contractType", "NEXT_MONTH"),
            ("contractType", "CURRENT_WEEK"),
            ("contractType", "NEXT_WEEK"),
            ("status", "PRE_SETTLE"),
            ("status", "SETTLING"),
            ("status", "CLOSE"),
        ] {
            for venue in ["production", "demo"] {
                assert!(
                    !carries("coinm", venue, field, spelling),
                    "{run}: coinm {venue} {spelling}"
                );
            }
        }
    }
}

#[test]
fn dated_public_exchange_information_facts_decode_in_their_own_market() {
    for source in [
        include_str!("fixtures/public-exchange-info-2026-10-11.json"),
        include_str!("fixtures/public-exchange-info-followup-2026-10-11.json"),
    ] {
        let evidence: serde_json::Value = serde_json::from_str(source).unwrap();
        assert!(evidence["run"].as_str().is_some_and(|run| !run.is_empty()));
        assert!(evidence["observedAtUnixSeconds"].as_u64().is_some());
        assert_eq!(evidence["credentialed"], false);
        for market in ["usdm", "coinm"] {
            assert_eq!(evidence[market]["evidence"]["httpStatus"], 200);
            let symbols = evidence[market]["evidence"]["symbols"].as_array().unwrap();
            assert_ne!(symbols.as_slice(), [] as [serde_json::Value; 0]);
            for symbol in symbols {
                binance_client::Symbol::new(symbol["symbol"].as_str().unwrap()).unwrap();
                let contract = symbol["contractType"].clone();
                let status = symbol["status"].clone();
                if market == "usdm" {
                    let decoded: usdm::enums::ContractType =
                        serde_json::from_value(contract.clone()).unwrap();
                    assert_eq!(serde_json::to_value(decoded).unwrap(), contract);
                    let decoded: usdm::enums::ContractStatus =
                        serde_json::from_value(status.clone()).unwrap();
                    assert_eq!(serde_json::to_value(decoded).unwrap(), status);
                } else {
                    let decoded: coinm::enums::ContractType =
                        serde_json::from_value(contract.clone()).unwrap();
                    assert_eq!(serde_json::to_value(decoded).unwrap(), contract);
                    let decoded: coinm::enums::ContractStatus =
                        serde_json::from_value(status.clone()).unwrap();
                    assert_eq!(serde_json::to_value(decoded).unwrap(), status);
                }
            }
        }
    }
}

#[test]
fn wallet_universal_transfer_directions_keep_native_spelling() {
    strings!(
        wallet::enums::UniversalTransferType,
        [
            "MAIN_UMFUTURE",
            "MAIN_CMFUTURE",
            "MAIN_MARGIN",
            "UMFUTURE_MAIN",
            "UMFUTURE_MARGIN",
            "CMFUTURE_MAIN",
            "CMFUTURE_MARGIN",
            "MARGIN_MAIN",
            "MARGIN_UMFUTURE",
            "MARGIN_CMFUTURE",
            "ISOLATEDMARGIN_MARGIN",
            "MARGIN_ISOLATEDMARGIN",
            "ISOLATEDMARGIN_ISOLATEDMARGIN",
            "MAIN_FUNDING",
            "FUNDING_MAIN",
            "FUNDING_UMFUTURE",
            "UMFUTURE_FUNDING",
            "MARGIN_FUNDING",
            "FUNDING_MARGIN",
            "FUNDING_CMFUTURE",
            "CMFUTURE_FUNDING",
            "MAIN_OPTION",
            "OPTION_MAIN",
            "UMFUTURE_OPTION",
            "OPTION_UMFUTURE",
            "MARGIN_OPTION",
            "OPTION_MARGIN",
            "FUNDING_OPTION",
            "OPTION_FUNDING",
            "MAIN_PORTFOLIO_MARGIN",
            "PORTFOLIO_MARGIN_MAIN",
            "MAIN_P2P",
            "P2P_MAIN",
            "FUNDING_P2P",
            "P2P_FUNDING"
        ]
    );
}

#[test]
fn localentity_travel_status_keeps_its_distinct_native_codes() {
    integers!(wallet::enums::TravelRuleStatus, [0, 1, 2]);
}

#[test]
fn trade_lite_side_and_margin_call_position_side_have_native_types() {
    let wire = json!({"e":"TRADE_LITE","E":1_721_895_408_092_i64,"T":1_721_895_408_214_i64,"s":"BTCUSDT","q":"0.001","p":"0","m":false,"c":"native-order","S":"BUY","L":"64089.20","l":"0.040","t":109_100_866,"i":8_886_774});
    let event: usdm::stream_models::TradeLiteEvent = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(event.upper_s, usdm::enums::OrderSide::Buy);
    assert_eq!(serde_json::to_value(event).unwrap()["S"], "BUY");
    let mut future = wire;
    future["S"] = json!("FUTURE_SIDE");
    let event: usdm::stream_models::TradeLiteEvent = serde_json::from_value(future).unwrap();
    assert!(
        matches!(event.upper_s,usdm::enums::OrderSide::Unknown(ref spelling) if spelling=="FUTURE_SIDE")
    );
    assert_eq!(serde_json::to_value(event).unwrap()["S"], "FUTURE_SIDE");
    let event: usdm::stream_models::MarginCallEvent = serde_json::from_value(
        json!({"e":"MARGIN_CALL","E":1,"p":[{"s":"BTCUSDT","ps":"LONG","pa":"1","mt":"CROSSED","mp":"100","up":"0","mm":"1"}]}),
    )
    .unwrap();
    assert_eq!(event.p[0].ps, usdm::enums::PositionSide::Long);
    let event: coinm::stream_models::MarginCallEvent = serde_json::from_value(
        json!({"e":"MARGIN_CALL","E":1,"p":[{"s":"BTCUSD_PERP","ps":"LONG","pa":"1","mt":"CROSSED","mp":"100","up":"0","mm":"1"}]}),
    )
    .unwrap();
    assert_eq!(
        event.p.as_ref().unwrap()[0].ps,
        Some(coinm::enums::PositionSide::Long)
    );
}

#[test]
fn account_update_reasons_use_each_markets_documented_values() {
    strings!(
        usdm::enums::AccountUpdateReason,
        [
            "DEPOSIT",
            "WITHDRAW",
            "ORDER",
            "FUNDING_FEE",
            "WITHDRAW_REJECT",
            "ADJUSTMENT",
            "INSURANCE_CLEAR",
            "ADMIN_DEPOSIT",
            "ADMIN_WITHDRAW",
            "MARGIN_TRANSFER",
            "MARGIN_TYPE_CHANGE",
            "ASSET_TRANSFER",
            "OPTIONS_PREMIUM_FEE",
            "OPTIONS_SETTLE_PROFIT",
            "AUTO_EXCHANGE",
            "COIN_SWAP_DEPOSIT",
            "COIN_SWAP_WITHDRAW"
        ]
    );
    strings!(
        coinm::enums::AccountUpdateReason,
        [
            "DEPOSIT",
            "WITHDRAW",
            "ORDER",
            "FUNDING_FEE",
            "ADJUSTMENT",
            "INSURANCE_CLEAR",
            "ADMIN_DEPOSIT",
            "ADMIN_WITHDRAW",
            "MARGIN_TRANSFER",
            "MARGIN_TYPE_CHANGE",
            "ASSET_TRANSFER",
            "COIN_SWAP_DEPOSIT",
            "COIN_SWAP_WITHDRAW"
        ]
    );
    let wire = json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"a":{"m":"ORDER","B":[],"P":[]}});
    let um: usdm::stream_models::AccountUpdateEvent = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(um.a.m, usdm::enums::AccountUpdateReason::Order);
    let cm: coinm::stream_models::AccountUpdateEvent =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(cm.a.m, Some(coinm::enums::AccountUpdateReason::Order));
    let mut future = wire;
    future["a"]["m"] = json!("OPTIONS_PREMIUM_FEE");
    let cm: coinm::stream_models::AccountUpdateEvent =
        serde_json::from_value(future.clone()).unwrap();
    assert!(
        matches!(&cm.a.m,Some(coinm::enums::AccountUpdateReason::Unknown(v)) if v=="OPTIONS_PREMIUM_FEE")
    );
    assert_eq!(
        serde_json::to_value(cm).unwrap()["a"]["m"],
        future["a"]["m"]
    );
    future["a"]["m"] = json!("FUTURE_REASON");
    let um: usdm::stream_models::AccountUpdateEvent = serde_json::from_value(future).unwrap();
    assert!(matches!(&um.a.m,usdm::enums::AccountUpdateReason::Unknown(v) if v=="FUTURE_REASON"));
    assert_eq!(serde_json::to_value(um).unwrap()["a"]["m"], "FUTURE_REASON");
}

#[test]
fn response_rate_enums_keep_product_specific_known_and_unknown_values() {
    strings!(usdm::enums::RateLimitType, ["REQUEST_WEIGHT", "ORDERS"]);
    strings!(coinm::enums::RateLimitType, ["REQUEST_WEIGHT", "ORDERS"]);
    strings!(usdm::enums::RateLimitInterval, ["SECOND", "MINUTE"]);
    strings!(coinm::enums::RateLimitInterval, ["MINUTE"]);
    strings!(
        spot::enums::RateLimitType,
        ["REQUEST_WEIGHT", "ORDERS", "RAW_REQUESTS", "CONNECTIONS"]
    );
    strings!(
        spot::enums::RateLimitInterval,
        ["SECOND", "MINUTE", "HOUR", "DAY"]
    );
    let wire =
        json!({"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":2400});
    let um: usdm::rest_models::ExchangeInformationResponseRateLimitsItem =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        um.rate_limit_type,
        Some(usdm::enums::RateLimitType::RequestWeight)
    );
    assert_eq!(um.interval, Some(usdm::enums::RateLimitInterval::Minute));
    let cm: coinm::rest_models::ExchangeInformationResponseRateLimitsItem =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(cm.interval, Some(coinm::enums::RateLimitInterval::Minute));
    let spot_rest: spot::rest_models::ExchangeInfoResponseRateLimitsItem =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        spot_rest.interval,
        Some(spot::enums::RateLimitInterval::Minute)
    );
    let spot_ws: spot::ws_models::ExchangeInfoResponseRateLimitsItem =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        spot_ws.rate_limit_type,
        Some(spot::enums::RateLimitType::RequestWeight)
    );
    let unknown = json!({"rateLimitType":"FUTURE_BUDGET","interval":"FUTURE_INTERVAL","intervalNum":1,"limit":2400});
    let um: usdm::rest_models::ExchangeInformationResponseRateLimitsItem =
        serde_json::from_value(unknown.clone()).unwrap();
    assert!(
        matches!(&um.interval,Some(usdm::enums::RateLimitInterval::Unknown(v)) if v=="FUTURE_INTERVAL")
    );
    assert_eq!(serde_json::to_value(um).unwrap(), unknown);
}
