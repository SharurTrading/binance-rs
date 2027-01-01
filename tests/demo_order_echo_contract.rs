// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Recorded Demo evidence for issue #181 (2026-12-12, operator-supplied
//! testnet credentials, owned cleanup verified flat): close-position
//! conditional orders echo `GTE_GTC` on both futures markets, and COIN-M
//! WebSocket API order results carry `priceMatch`,
//! `selfTradePreventionMode` and `goodTillDate`. Each test also names
//! what a recorded reply leaves in `extra`, so no echoed field goes unnoticed.
//! <https://github.com/SharurTrading/binance-rs/issues/181>

#![allow(clippy::unwrap_used, reason = "recorded fixture assertions")]

use binance_client::{ClientOrderId, Decimal, Symbol, coinm, usdm};
use serde_json::{Value, json};

fn gte_fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/demo-gte-gtc-2026-12-12.json")).unwrap()
}

#[test]
fn recorded_usdm_close_position_echo_decodes_as_gte_gtc() {
    let fixture = gte_fixture();
    assert_eq!(fixture["credentialed"], true);
    let usdm_fixture = &fixture["usdm"];
    // The probe left nothing behind on the venue.
    assert_eq!(usdm_fixture["finalPositionAmt"], "0.0000");
    assert_eq!(usdm_fixture["finalOpenOrders"], json!([]));
    assert_eq!(usdm_fixture["finalOpenAlgoOrders"], json!([]));
    let placed: usdm::rest_models::NewAlgoOrderResponse =
        serde_json::from_value(usdm_fixture["algoPlaceResponse"].clone()).unwrap();
    assert_eq!(placed.time_in_force, Some(usdm::enums::TimeInForce::GteGtc));
    assert_eq!(
        placed
            .time_in_force
            .as_ref()
            .map(usdm::enums::TimeInForce::as_str),
        Some("GTE_GTC")
    );
    assert!(placed.extra.is_empty(), "{:?}", placed.extra);
    let queried: usdm::rest_models::QueryAlgoOrderResponse =
        serde_json::from_value(usdm_fixture["algoQueryResponse"].clone()).unwrap();
    assert_eq!(
        queried.time_in_force,
        Some(usdm::enums::TimeInForce::GteGtc)
    );
    // No page documents this field; it is typed from this recording, as on COIN-M.
    assert_eq!(queried.is_activated, Some(false));
    assert!(queried.extra.is_empty(), "{:?}", queried.extra);
    let update: usdm::stream_models::AlgoUpdateEvent =
        serde_json::from_value(usdm_fixture["algoUpdate"].clone()).unwrap();
    assert_eq!(update.o.f, Some(usdm::enums::TimeInForce::GteGtc));
    assert_eq!(update.o.upper_s.as_str(), "SELL");
    assert!(update.o.extra.is_empty(), "{:?}", update.o.extra);
}

#[test]
fn recorded_coinm_close_position_echo_decodes_as_gte_gtc() {
    let fixture = gte_fixture();
    let coinm_fixture = &fixture["coinm"];
    assert_eq!(coinm_fixture["finalPositionAmt"], "0");
    assert_eq!(coinm_fixture["finalOpenOrders"], json!([]));
    assert_eq!(coinm_fixture["finalOpenAlgoOrders"], json!([]));
    let placed: coinm::rest_models::NewAlgoOrderResponse =
        serde_json::from_value(coinm_fixture["algoPlaceResponse"].clone()).unwrap();
    assert_eq!(
        placed.time_in_force,
        Some(coinm::enums::TimeInForce::GteGtc)
    );
    assert_eq!(
        placed
            .time_in_force
            .as_ref()
            .map(coinm::enums::TimeInForce::as_str),
        Some("GTE_GTC")
    );
    assert_eq!(placed.extra.as_value(), &json!({}));
    let queried: coinm::rest_models::QueryAlgoOrderResponse =
        serde_json::from_value(coinm_fixture["algoQueryResponse"].clone()).unwrap();
    assert_eq!(
        queried.time_in_force,
        Some(coinm::enums::TimeInForce::GteGtc)
    );
    assert_eq!(queried.is_activated, Some(false));
    assert_eq!(queried.extra.as_value(), &json!({}));
    let update: coinm::stream_models::AlgoUpdateEvent =
        serde_json::from_value(coinm_fixture["algoUpdate"].clone()).unwrap();
    assert_eq!(update.o.f, Some(coinm::enums::TimeInForce::GteGtc));
    assert_eq!(update.o.upper_s.as_str(), "SELL");
    assert_eq!(update.o.extra.as_value(), &json!({}));
}

#[test]
fn recorded_coinm_websocket_echoes_carry_typed_order_fields() {
    let fixture: Value = serde_json::from_str(include_str!(
        "fixtures/demo-coinm-ws-order-echo-2026-12-12.json"
    ))
    .unwrap();
    assert_eq!(fixture["credentialed"], true);
    assert_eq!(fixture["finalOpenOrders"], json!([]));
    let placed: coinm::ws_models::NewOrderResponse =
        serde_json::from_value(fixture["place"]["result"].clone()).unwrap();
    assert_eq!(placed.price_match, Some(coinm::enums::PriceMatch::None));
    assert_eq!(
        placed.self_trade_prevention_mode,
        Some(coinm::enums::SelfTradePreventionMode::ExpireMaker)
    );
    assert_eq!(placed.good_till_date, Some(0));
    assert_eq!(placed.extra.as_value(), &json!({}));
    let modified: coinm::ws_models::ModifyOrderResponse =
        serde_json::from_value(fixture["modify"]["result"].clone()).unwrap();
    assert_eq!(modified.price_match, Some(coinm::enums::PriceMatch::None));
    assert_eq!(
        modified.self_trade_prevention_mode,
        Some(coinm::enums::SelfTradePreventionMode::ExpireMaker)
    );
    assert_eq!(modified.good_till_date, Some(0));
    assert_eq!(modified.extra.as_value(), &json!({}));
    let cancelled: coinm::ws_models::CancelOrderResponse =
        serde_json::from_value(fixture["cancel"]["result"].clone()).unwrap();
    assert_eq!(cancelled.price_match, Some(coinm::enums::PriceMatch::None));
    assert_eq!(
        cancelled.self_trade_prevention_mode,
        Some(coinm::enums::SelfTradePreventionMode::ExpireMaker)
    );
    assert_eq!(cancelled.good_till_date, Some(0));
    assert_eq!(cancelled.extra.as_value(), &json!({}));
}

/// The venue assigns `GTE_GTC` itself; no request page lists it as an input.
#[test]
fn gte_gtc_is_refused_as_an_algo_order_input_on_both_markets() {
    macro_rules! accepted {
        ($market:ident, $symbol:literal, $time_in_force:literal) => {
            $market::rest_requests::NewAlgoOrder::new()
                .algo_type("CONDITIONAL")
                .symbol(Symbol::new($symbol).unwrap())
                .side("SELL")
                .type_value("STOP_MARKET")
                .trigger_price(Decimal::ONE)
                .close_position("true")
                .client_algo_id(ClientOrderId::new("echo181").unwrap())
                .time_in_force($time_in_force)
                .build()
                .is_ok()
        };
    }
    assert!(accepted!(usdm, "BTCUSDT", "GTC"));
    assert!(!accepted!(usdm, "BTCUSDT", "GTE_GTC"));
    assert!(accepted!(coinm, "BTCUSD_PERP", "GTC"));
    assert!(!accepted!(coinm, "BTCUSD_PERP", "GTE_GTC"));
}
