// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The USDⓈ-M and COIN-M `ALGO_UPDATE` CHASE fields (`spt`, `spv`, `splv`)
//! decode to typed fields with the meanings each official ws-streams schema
//! documents, and stay out of unknown fields. No numeric unit is documented, so
//! the venue strings are retained exactly. See issues #179 and #215:
//! <https://github.com/SharurTrading/binance-rs/issues/179>
//! <https://github.com/SharurTrading/binance-rs/issues/215>

#![allow(clippy::unwrap_used, reason = "synthetic contract assertions")]

use binance_client::{coinm, usdm};
use serde_json::json;

fn algo_update() -> serde_json::Value {
    json!({
        "e": "ALGO_UPDATE",
        "E": 1_736_996_475_556_i64,
        "T": 1_736_996_475_556_i64,
        "o": {
            "caid": "synthetic-client-algo-id",
            "aid": 42,
            "s": "BTCUSDT",
            "S": "BUY",
            "ps": "BOTH",
            "X": "NEW",
            "q": "0.001",
            "o": "LIMIT"
        }
    })
}

#[test]
fn chase_fields_decode_to_typed_strings_and_leave_unknown_fields() {
    let mut value = algo_update();
    value["o"]["spt"] = json!("ChaseRatio");
    value["o"]["spv"] = json!("0.01");
    value["o"]["splv"] = json!("65000.00");
    let decoded: usdm::stream_models::AlgoUpdateEvent = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.o.spt.as_deref(), Some("ChaseRatio"));
    assert_eq!(decoded.o.spv.as_deref(), Some("0.01"));
    assert_eq!(decoded.o.splv.as_deref(), Some("65000.00"));
    assert!(!decoded.o.extra.contains_key("spt"));
    assert!(!decoded.o.extra.contains_key("spv"));
    assert!(!decoded.o.extra.contains_key("splv"));
}

#[test]
fn coinm_chase_fields_decode_to_typed_strings_and_leave_unknown_fields() {
    let mut value = algo_update();
    value["o"]["s"] = json!("BTCUSD_PERP");
    value["o"]["spt"] = json!("ChaseRatio");
    value["o"]["spv"] = json!("0.01");
    value["o"]["splv"] = json!("65000.00");
    let decoded: coinm::stream_models::AlgoUpdateEvent = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.o.spt.as_deref(), Some("ChaseRatio"));
    assert_eq!(decoded.o.spv.as_deref(), Some("0.01"));
    assert_eq!(decoded.o.splv.as_deref(), Some("65000.00"));
    assert_eq!(decoded.o.extra.as_value(), &json!({}));
}

#[test]
fn chase_fields_stay_absent_on_conditional_algo_updates() {
    let decoded: usdm::stream_models::AlgoUpdateEvent =
        serde_json::from_value(algo_update()).unwrap();
    assert_eq!(decoded.o.spt, None);
    assert_eq!(decoded.o.spv, None);
    assert_eq!(decoded.o.splv, None);
}
