// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A liquidation row names its pair and its market where Binance sends them and where its pages
//! put them, and a pair is never read as a position side.

#![allow(clippy::unwrap_used, reason = "synthetic contract assertions")]

use binance_client::{StatedIdentity, Symbol, coinm, usdm};

fn name(stated: Option<&StatedIdentity<Symbol>>) -> Option<&str> {
    stated.and_then(StatedIdentity::named).map(Symbol::as_str)
}

/// The form in which both markets send `!forceOrder@arr`, read on 2027-01-02. Both markets' pages
/// put `st` outside `o`, and the USDⓈ-M page also `ps`.
const SENT: &str = r#"{"e":"forceOrder","E":2,"o":{"s":"API3USDT","S":"SELL","o":"LIMIT","f":"IOC","q":"1091.6","p":"0.1322","ap":"0.1340","X":"FILLED","l":"591.7","z":"1091.6","T":1,"ps":"API3USDT","st":1}}"#;

#[test]
fn a_sent_row_names_its_pair_and_market_inside_the_order_on_either_stream() {
    let coinm: coinm::stream_models::AllMarketLiquidationOrderStreamsEvent =
        serde_json::from_str(SENT).unwrap();
    assert_eq!(name(coinm.o.ps.as_ref()), Some("API3USDT"));
    assert_eq!((coinm.o.st, coinm.st), (Some(1), None));
    let usdm: usdm::stream_models::AllMarketLiquidationOrderStreamsEvent =
        serde_json::from_str(SENT).unwrap();
    let order = usdm.o.as_ref().unwrap();
    assert_eq!(name(order.ps.as_ref()), Some("API3USDT"));
    assert_eq!((order.st, usdm.st), (Some(1), None));
    assert_eq!(usdm.ps, None);
    // Neither copy reads the other, and each row is written back as it came.
    let sent: serde_json::Value = serde_json::from_str(SENT).unwrap();
    for read in [serde_json::to_value(&coinm), serde_json::to_value(&usdm)] {
        assert_eq!(read.unwrap(), sent);
    }
}

#[test]
fn a_row_as_the_pages_show_it_keeps_its_pair_and_market() {
    // https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams/market-data#all-market-liquidation-order-streams
    let row = r#"{"e":"forceOrder","E":1591154240950,"o":{"s":"BTCUSD_200925","ps":"BTCUSD","S":"SELL","T":1591154240949},"st":2}"#;
    let all: coinm::stream_models::AllMarketLiquidationOrderStreamsEvent =
        serde_json::from_str(row).unwrap();
    assert_eq!(name(all.o.ps.as_ref()), Some("BTCUSD"));
    assert_eq!((all.o.st, all.st), (None, Some(2)));
    let one: coinm::stream_models::MarketLiquidationOrderStreamsEvent =
        serde_json::from_str(row).unwrap();
    assert_eq!(name(one.o.ps.as_ref()), Some("BTCUSD"));
    // https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams/market#all-market-liquidation-order-streams
    let row = r#"{"e":"forceOrder","E":1568014460893,"o":{"s":"BTCUSDT"},"ps":"BTCUSDT","st":1}"#;
    let usdm: usdm::stream_models::AllMarketLiquidationOrderStreamsEvent =
        serde_json::from_str(row).unwrap();
    assert_eq!(name(usdm.ps.as_ref()), Some("BTCUSDT"));
    assert_eq!(usdm.st, Some(1));
    // Both streams carry the rows of both markets, so the COIN-M stream can send that row too.
    let both: coinm::stream_models::AllMarketLiquidationOrderStreamsEvent =
        serde_json::from_str(row).unwrap();
    assert_eq!(name(both.ps.as_ref()), Some("BTCUSDT"));
    assert_eq!(both.o.ps, None);
}

/// A liquidation is reported once, so a name the type refuses stays on it as it was sent.
#[test]
fn a_liquidation_arrives_with_a_name_the_type_refuses() {
    use coinm::stream_models as coinm;
    use usdm::stream_models as usdm;
    fn kept<T: serde::de::DeserializeOwned + serde::Serialize>(row: &serde_json::Value) {
        let read: T = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(&serde_json::to_value(read).unwrap(), row);
    }
    for field in ["s", "ps"] {
        for stated in [serde_json::json!(""), serde_json::json!(7)] {
            let mut row: serde_json::Value = serde_json::from_str(SENT).unwrap();
            row["o"][field] = stated;
            kept::<coinm::AllMarketLiquidationOrderStreamsEvent>(&row);
            kept::<coinm::MarketLiquidationOrderStreamsEvent>(&row);
            kept::<usdm::AllMarketLiquidationOrderStreamsEvent>(&row);
            kept::<usdm::LiquidationOrderStreamsEvent>(&row);
        }
    }
    // The USDⓈ-M page puts the pair outside the order, and either stream can send that row.
    for stated in [serde_json::json!(""), serde_json::json!(7)] {
        let mut row: serde_json::Value = serde_json::from_str(SENT).unwrap();
        row["ps"] = stated;
        kept::<usdm::AllMarketLiquidationOrderStreamsEvent>(&row);
        kept::<coinm::AllMarketLiquidationOrderStreamsEvent>(&row);
        let usdm: usdm::AllMarketLiquidationOrderStreamsEvent =
            serde_json::from_value(row.clone()).unwrap();
        let coinm: coinm::AllMarketLiquidationOrderStreamsEvent =
            serde_json::from_value(row).unwrap();
        for pair in [usdm.ps, coinm.ps] {
            assert!(matches!(pair, Some(StatedIdentity::Unreadable(_))));
        }
    }
}
