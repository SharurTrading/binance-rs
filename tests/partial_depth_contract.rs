// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Partial book depth levels are exact price and quantity pairs, as in every other depth
//! event. An event with a malformed level is one record loss that names the level.
//!
//! Sources (checked 2027-01-02):
//! - Spot: <https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-streams.md#partial-book-depth-streams>
//! - USDⓈ-M: <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams/public#partial-book-depth-streams>
//! - COIN-M: <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams/market-data#partial-book-depth-streams>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]

use binance_client::{Decimal, Error, Symbol, WeightPools, coinm, spot, usdm};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_websockets::{Message, ServerBuilder};

const SECRET: &str = "SECRET-WIRE-VALUE";
const DECIMAL: &str = "an exact decimal";
const TYPE: &str = "an exact decimal (string or JSON number)";
const PAIR: &str = "a price and quantity pair";

/// Each malformed level, the path of its refused part, and what belongs there.
type Malformed = (Value, &'static str, &'static str);

fn malformed_levels() -> Vec<Malformed> {
    vec![
        (json!([SECRET, "10"]), "[0]", DECIMAL),
        (json!(["0.0024", SECRET]), "[1]", DECIMAL),
        (json!(["", "10"]), "[0]", DECIMAL),
        (json!([null, "10"]), "[0]", TYPE),
        (json!(["0.0024", true]), "[1]", TYPE),
        (
            json!(["79228162514264337593543950336", "10"]),
            "[0]",
            DECIMAL,
        ),
        (json!(["0.0024", "1e-29"]), "[1]", DECIMAL),
        (json!([]), "", PAIR),
        (json!(["0.0024"]), "", PAIR),
        (json!(["0.0024", "10", "3"]), "", "fewer elements in array"),
        (json!(SECRET), "", PAIR),
    ]
}

/// Futures quantities are absolute, so a negative one is malformed there as well.
fn malformed_futures_levels() -> Vec<Malformed> {
    let negative = "an exact decimal of zero or more";
    let mut levels = malformed_levels();
    levels.push((json!(["7403.89", "-0.002"]), "[1]", negative));
    levels
}

/// A loopback venue that sends `frames` and waits for the client to close.
async fn venue(frames: Vec<Value>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        for frame in frames {
            ws.send(Message::text(frame.to_string())).await.unwrap();
        }
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    (url, server)
}

/// Every malformed level on both sides of the book, each followed by the documented event.
fn frames(stream: &str, event: &Value, sides: [&str; 2], malformed: &[Malformed]) -> Vec<Value> {
    let mut frames = Vec::new();
    for side in sides {
        for (level, _, _) in malformed {
            let mut bad = event.clone();
            bad[side].as_array_mut().unwrap().push(level.clone());
            frames.push(json!({"stream": stream, "data": bad}));
            frames.push(json!({"stream": stream, "data": event}));
        }
    }
    frames
}

fn assert_loss(error: &Error, kind: &str, level: usize, side: &str, malformed: &Malformed) {
    let (sent, inside, wanted) = malformed;
    let shown = format!("{kind} {sent}: {error} {error:?}");
    let Error::MalformedEvent {
        kind: lost,
        field,
        expected,
    } = error
    else {
        panic!("{shown}");
    };
    assert_eq!(lost, kind, "{shown}");
    assert_eq!(*field, format!("{side}[{level}]{inside}"), "{shown}");
    assert_eq!(expected, wanted, "{shown}");
    assert!(!format!("{error} {error:?}").contains(SECRET));
}

/// Connect `$product` to a venue sending the malformed events and check what it delivers.
macro_rules! loses_only_the_malformed_event {
    ($product:ident, [$($subscription:expr),+], $name:expr, $kind:expr, $variant:ident, $event:expr, $sides:expr, $malformed:expr) => {{
        let (event, malformed) = ($event, $malformed);
        let (url, server) = venue(frames($name, &event, $sides, &malformed)).await;
        let config = $product::Config::with_pools($product::Environment::Demo, &WeightPools::new())
            .unwrap()
            .streams_url(&url)
            .unwrap();
        let (mut streams, driver) = $product::Streams::connect(config, $($subscription),+)
            .await
            .unwrap();
        let driver = tokio::spawn(driver.run());
        let Some($product::StreamEvent::Established(opened)) = streams.recv().await else {
            panic!("established socket required");
        };
        for side in $sides {
            let level = event[side].as_array().unwrap().len();
            for malformed in &malformed {
                match streams.recv().await {
                    Some($product::StreamEvent::RecordLoss {
                        generation,
                        stream,
                        error,
                    }) => {
                        assert_eq!(generation, opened);
                        assert_eq!(stream.as_deref(), Some($name));
                        assert_loss(&error, $kind, level, side, malformed);
                    }
                    other => panic!("{side} {malformed:?}: record loss required, got {other:?}"),
                }
                match streams.recv().await {
                    Some($product::StreamEvent::Data {
                        generation,
                        payload:
                            $product::streams::StreamPayload::Market {
                                payload: $product::event_payloads::MarketPayload::$variant(kept),
                                ..
                            },
                    }) => {
                        assert_eq!(generation, opened);
                        assert_eq!(serde_json::to_value(&*kept).unwrap(), event);
                    }
                    other => {
                        panic!("{side} {malformed:?}: documented event required, got {other:?}")
                    }
                }
            }
        }
        streams.close().await.unwrap();
        while !matches!(
            streams.recv().await,
            Some($product::StreamEvent::Retired(_))
        ) {}
        driver.await.unwrap().unwrap();
        server.await.unwrap();
    }};
}

/// The documented Spot payload.
fn spot_event() -> Value {
    json!({"lastUpdateId": 160, "bids": [["0.0024", "10"]], "asks": [["0.0026", "100"]]})
}

/// The documented USDⓈ-M payload.
fn usdm_event() -> Value {
    json!({
        "e": "depthUpdate", "E": 1_571_889_248_277_i64, "T": 1_571_889_248_276_i64,
        "s": "BTCUSDT", "U": 390_497_796, "u": 390_497_878, "pu": 390_497_794,
        "b": [["7403.89", "0.002"], ["7403.90", "3.906"]],
        "a": [["7405.96", "3.340"], ["7406.63", "4.525"]],
        "ps": "BTCUSDT", "st": 1
    })
}

/// The documented COIN-M payload.
fn coinm_event() -> Value {
    json!({
        "e": "depthUpdate", "E": 1_591_269_996_801_i64, "T": 1_591_269_996_646_i64,
        "s": "BTCUSD_200626", "ps": "BTCUSD",
        "U": 17_276_694, "u": 17_276_701, "pu": 17_276_678,
        "b": [["9523.0", "5"], ["9522.8", "8"]],
        "a": [["9524.6", "2"], ["9524.7", "3"]],
        "st": 1
    })
}

#[test]
fn spot_levels_are_the_exact_pairs_diff_depth_carries() {
    let event: spot::stream_models::PartialBookDepthEvent =
        serde_json::from_value(spot_event()).unwrap();
    let diff: spot::stream_models::DiffBookDepthEvent = serde_json::from_value(json!({
        "e": "depthUpdate", "E": 1_672_515_782_136_i64, "s": "BNBBTC", "U": 157, "u": 160,
        "b": [["0.0024", "10"]], "a": [["0.0026", "100"]]
    }))
    .unwrap();
    assert_eq!(event.last_update_id, 160);
    assert_eq!((&event.bids, &event.asks), (&diff.b, &diff.a));
    let pairs = [&event.bids, &event.asks].map(|side| (side[0].price, side[0].quantity));
    assert_eq!(
        pairs,
        [
            (Decimal::new(24, 4), Decimal::new(10, 0)),
            (Decimal::new(26, 4), Decimal::new(100, 0)),
        ]
    );
}

#[test]
fn futures_levels_are_the_exact_pairs_diff_depth_carries() {
    let event: usdm::stream_models::PartialBookDepthStreamsEvent =
        serde_json::from_value(usdm_event()).unwrap();
    let diff: usdm::stream_models::DiffBookDepthStreamsEvent =
        serde_json::from_value(usdm_event()).unwrap();
    assert_eq!((&event.b, &event.a), (&diff.b, &diff.a));
    assert_eq!(event.b[1].price(), Decimal::new(740_390, 2));
    assert_eq!(event.b[1].quantity(), Decimal::new(3_906, 3));

    let event: coinm::stream_models::PartialBookDepthStreamsEvent =
        serde_json::from_value(coinm_event()).unwrap();
    let diff: coinm::stream_models::DiffBookDepthStreamsEvent =
        serde_json::from_value(coinm_event()).unwrap();
    assert_eq!((&event.b, &event.a), (&diff.b, &diff.a));
    assert_eq!(event.a[1].price(), Decimal::new(95_247, 1));
    assert_eq!(event.a[1].quantity(), Decimal::new(3, 0));
}

#[test]
fn zero_and_negative_level_prices_are_kept() {
    let (zero, negative) = (json!([["0", "1.5"]]), json!([["-37.625", "0"]]));
    let prices = [Decimal::ZERO, Decimal::new(-37_625, 3)];
    let mut signed = spot_event();
    (signed["bids"], signed["asks"]) = (zero.clone(), negative.clone());
    let event: spot::stream_models::PartialBookDepthEvent = serde_json::from_value(signed).unwrap();
    assert_eq!([event.bids[0].price, event.asks[0].price], prices);
    assert_eq!(event.asks[0].quantity, Decimal::ZERO);
    let mut signed = usdm_event();
    (signed["b"], signed["a"]) = (zero, negative);
    let event: usdm::stream_models::PartialBookDepthStreamsEvent =
        serde_json::from_value(signed.clone()).unwrap();
    assert_eq!([event.b[0].price(), event.a[0].price()], prices);
    assert_eq!(event.a[0].quantity(), Decimal::ZERO);
    let event: coinm::stream_models::PartialBookDepthStreamsEvent =
        serde_json::from_value(signed).unwrap();
    assert_eq!([event.b[0].price(), event.a[0].price()], prices);
    assert_eq!(event.a[0].quantity(), Decimal::ZERO);
}

#[tokio::test]
async fn a_malformed_spot_level_loses_only_its_event_and_names_the_level() {
    let symbol = Symbol::new("BNBBTC").unwrap();
    let stream = spot::Stream::partial_book_depth(&symbol, "5", Some("100ms")).unwrap();
    loses_only_the_malformed_event!(
        spot,
        [&[stream]],
        "bnbbtc@depth5@100ms",
        "partialBookDepth",
        PartialBookDepth,
        spot_event(),
        ["bids", "asks"],
        malformed_levels()
    );
}

#[tokio::test]
async fn a_malformed_usdm_level_loses_only_its_event_and_names_the_level() {
    let symbol = Symbol::new("BTCUSDT").unwrap();
    let stream = usdm::Stream::partial_book_depth_streams(&symbol, "10", None).unwrap();
    loses_only_the_malformed_event!(
        usdm,
        [usdm::Route::Public, &[stream]],
        "btcusdt@depth10",
        "partialBookDepthStreams",
        PartialBookDepthStreams,
        usdm_event(),
        ["b", "a"],
        malformed_futures_levels()
    );
}

#[tokio::test]
async fn a_malformed_coinm_level_loses_only_its_event_and_names_the_level() {
    let symbol = Symbol::new("BTCUSD_200626").unwrap();
    let stream = coinm::Stream::partial_book_depth_streams(&symbol, "20", Some("500ms")).unwrap();
    loses_only_the_malformed_event!(
        coinm,
        [&[stream]],
        "btcusd_200626@depth20@500ms",
        "partialBookDepthStreams",
        PartialBookDepthStreams,
        coinm_event(),
        ["b", "a"],
        malformed_futures_levels()
    );
}
