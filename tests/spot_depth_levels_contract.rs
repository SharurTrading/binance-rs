// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Spot order-book snapshots reach 7,500 levels a side on REST, the WebSocket API and FIX.
//!
//! Sources (checked 2027-01-01):
//! - <https://developers.binance.com/en/docs/products/spot/rest-api#order-book> and
//!   <https://developers.binance.com/en/docs/products/spot/web-socket-api#order-book>:
//!   the weight of each `limit`, and the truncation above 7,500.
//! - <https://developers.binance.com/en/docs/products/spot/fix-api#marketdatarequest>:
//!   `MarketDepth (264)` `1` for the book ticker, `2` to `7500` for diff depth.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{
    BudgetLimits, Budgets, Credentials, Decimal, Error, Outcome, RequestId, Signer, Symbol,
    WeightPools,
    spot::{
        self,
        fix::{
            AccountBudgets, ClientId, CompId, Event, Fields, Header, Message, Request, RequestKind,
            Role, Session, Timestamp, Value, decode, decode_sbe,
        },
        rest_requests, ws_requests,
    },
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::{fmt::Write as _, sync::Arc};
use support::{FixedClock, HttpFixture, deadline};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_websockets::{Limits, ServerBuilder};

const LEVELS: usize = 7_500;
/// Each `limit` beside its documented weight: both ends of every band.
const WEIGHTS: [(i64, u64); 10] = [
    (1, 5),
    (100, 5),
    (101, 25),
    (500, 25),
    (501, 50),
    (1_000, 50),
    (1_001, 250),
    (5_000, 250),
    (5_001, 500),
    (7_500, 500),
];

fn btcusdt() -> Symbol {
    Symbol::new("BTCUSDT").unwrap()
}

/// Best bid 100000.00 and best ask 100000.01, one cent between levels; the quantity
/// of a level is its place in the book, so a lost or swapped level shows.
fn price(side: char, level: usize) -> Decimal {
    let level = i64::try_from(level).unwrap();
    Decimal::new(
        match side {
            '0' => 10_000_000 - level,
            _ => 10_000_001 + level,
        },
        2,
    )
}
fn quantity(level: usize) -> Decimal {
    Decimal::new(i64::try_from(level).unwrap() + 1, 5)
}
fn json_levels(side: char) -> Vec<[String; 2]> {
    (0..LEVELS)
        .map(|level| [price(side, level).to_string(), quantity(level).to_string()])
        .collect()
}
fn depth_reply() -> serde_json::Value {
    json!({"lastUpdateId": 77, "bids": json_levels('0'), "asks": json_levels('1')})
}

fn config(pools: &WeightPools) -> spot::Config {
    spot::Config::with_pools(spot::Environment::Production, pools)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_041_000)))
}

/// A refusal before admission: nothing was sent and nothing was charged.
fn assert_out_of_range(error: &Error) {
    assert!(
        matches!(error, Error::Validation("integer range")),
        "{error:?}"
    );
    assert_eq!(error.outcome(), Some(Outcome::NotSent));
}

#[test]
fn a_rest_depth_request_weighs_what_the_venue_documents_for_its_limit() {
    let request = rest_requests::Depth::new().symbol(btcusdt());
    assert_eq!(request.weight().unwrap(), 5, "the venue defaults to 100");
    for (limit, weight) in WEIGHTS {
        let request = request.clone().limit(limit).build().unwrap();
        assert_eq!(request.weight().unwrap(), weight, "{limit}");
    }
    for limit in [7_501, 10_000, i64::MAX] {
        assert_out_of_range(&request.clone().limit(limit).build().unwrap_err());
        assert_out_of_range(&request.clone().limit(limit).weight().unwrap_err());
    }
}

#[tokio::test]
async fn rest_admits_depth_through_7500_levels_and_sends_nothing_above() {
    let pools = WeightPools::new();
    let mut venue = HttpFixture::new(200, "", &depth_reply().to_string(), None, false).await;
    let client = spot::RestClient::new(config(&pools).rest_url(&venue.url).unwrap()).unwrap();
    let request = rest_requests::Depth::new().symbol(btcusdt());
    let mut used = 0;
    for (limit, weight) in [(5_000, 250), (5_001, 500), (7_500, 500)] {
        let reply = client
            .depth(&request.clone().limit(limit), deadline())
            .await
            .unwrap()
            .data;
        used += weight;
        assert_eq!(client.pool_usage().unwrap().request_weight.used, used);
        let sent = venue.requests.recv().await.unwrap();
        assert!(sent.contains(&format!("limit={limit}")), "{sent}");
        assert_eq!(reply.last_update_id, Some(77));
        for (side, levels) in [('0', reply.bids.unwrap()), ('1', reply.asks.unwrap())] {
            assert_eq!(levels.len(), LEVELS);
            for (n, level) in levels.iter().enumerate() {
                assert_eq!((level.price, level.quantity), (price(side, n), quantity(n)));
            }
        }
    }
    let error = client
        .depth(&request.limit(7_501), deadline())
        .await
        .unwrap_err();
    assert_out_of_range(&error);
    assert_eq!(client.pool_usage().unwrap().request_weight.used, used);
    assert_eq!(venue.connections_accepted(), 3);
    venue.finish().await;
}

#[tokio::test]
async fn the_websocket_api_admits_depth_through_7500_levels_and_sends_nothing_above() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut peer = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap()
            .1;
        let mut limits = Vec::new();
        while let Some(message) = peer.next().await {
            let message = message.unwrap();
            if message.is_close() {
                peer.flush().await.unwrap();
                break;
            }
            let request: serde_json::Value = serde_json::from_slice(message.as_payload()).unwrap();
            assert_eq!(request["method"], "depth");
            limits.push(request["params"]["limit"].as_i64().unwrap());
            let reply = json!({"id": request["id"], "status": 200, "result": depth_reply()});
            peer.send(tokio_websockets::Message::text(reply.to_string()))
                .await
                .unwrap();
        }
        limits
    });
    let pools = WeightPools::new();
    let observer = config(&pools);
    let used = || observer.pool_usage().unwrap().request_weight.used;
    let (client, mut events, driver) =
        spot::WsClient::connect(config(&pools).websocket_url(&url).unwrap())
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    let request = ws_requests::Depth::new().symbol(btcusdt());
    for (limit, weight) in WEIGHTS {
        let before = used();
        let reply = client
            .depth(
                &request.clone().limit(limit),
                RequestId::new(format!("depth-{limit}")).unwrap(),
                deadline(),
            )
            .await
            .unwrap()
            .data;
        assert_eq!(used() - before, weight, "{limit}");
        for (side, levels) in [('0', reply.bids.unwrap()), ('1', reply.asks.unwrap())] {
            assert_eq!(levels.len(), LEVELS);
            let last = &levels[LEVELS - 1];
            assert_eq!(
                (last.price, last.quantity),
                (price(side, LEVELS - 1), quantity(LEVELS - 1))
            );
        }
    }
    let before = used();
    for limit in [7_501, 10_000] {
        assert_out_of_range(&request.clone().limit(limit).build().unwrap_err());
        let error = client
            .depth(
                &request.clone().limit(limit),
                RequestId::new(format!("depth-{limit}")).unwrap(),
                deadline(),
            )
            .await
            .unwrap_err();
        assert_out_of_range(&error);
    }
    assert_eq!(used(), before);
    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    assert_eq!(server.await.unwrap(), WEIGHTS.map(|(limit, _)| limit));
}

/// A book subscription: both sides, at the given `MarketDepth (264)`.
fn book(id: &str, action: &str, depth: i64) -> Result<Request, Error> {
    let side = |side: &str| {
        Fields::new(Role::MarketData)
            .with("MDEntryType", Value::Code(side.into()))
            .unwrap()
    };
    let symbol = Fields::new(Role::MarketData)
        .with("Symbol", Value::Symbol(btcusdt()))
        .unwrap();
    Request::builder(Role::MarketData, RequestKind::MarketData)
        .field("MDReqID", Value::ClientId(ClientId::new(id).unwrap()))?
        .field("SubscriptionRequestType", Value::Code(action.into()))?
        .field("MarketDepth", Value::Integer(depth))?
        .field("AggregatedBook", Value::Boolean(true))?
        .field("NoRelatedSym", Value::Group(vec![symbol]))?
        .field("NoMDEntryTypes", Value::Group(vec![side("0"), side("1")]))?
        .build()
}

#[test]
fn a_fix_subscription_carries_every_documented_depth_and_no_other() {
    let header = Header::request(
        CompId::new("CLIENT").unwrap(),
        2,
        Timestamp::from_micros(1_790_471_000_123_456).unwrap(),
    )
    .unwrap();
    for depth in [1, 2, 5_000, 5_001, 7_500] {
        let request = book("book", "1", depth).unwrap();
        let text = decode(Role::MarketData, &request.encode(&header).unwrap()).unwrap();
        let binary =
            decode_sbe(Role::MarketData, &request.encode_sbe(&header, &[]).unwrap()).unwrap();
        for message in [text, binary] {
            assert_eq!(message.field("MarketDepth"), Some(&Value::Integer(depth)));
        }
    }
    for action in ["1", "2"] {
        for depth in [i64::MIN, -1, 0, 7_501, 65_536, i64::MAX] {
            let error = book("book", action, depth).unwrap_err();
            assert!(
                matches!(error, Error::Validation("FIX market depth")),
                "{depth}: {error:?}"
            );
            assert_eq!(error.outcome(), Some(Outcome::NotSent));
        }
    }
}

struct FixedSigner;
impl Signer for FixedSigner {
    fn sign(&self, _: &[u8]) -> Result<String, Error> {
        Ok("synthetic-signature".into())
    }
}
fn frame(body: &str) -> Vec<u8> {
    let body = body.replace('|', "\x01");
    let mut message = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
    let sum = message.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    message.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    message
}
async fn read(stream: &mut TcpStream) -> Message {
    let mut bytes = vec![];
    while !(bytes.len() >= 7
        && bytes[bytes.len() - 7..].starts_with(b"10=")
        && bytes.last() == Some(&1))
    {
        bytes.push(stream.read_u8().await.unwrap());
    }
    decode(Role::MarketData, &bytes).unwrap()
}
fn venue_header(kind: &str, sequence: u32) -> String {
    format!("35={kind}|34={sequence}|49=SPOT|56=CLIENT|52=20270101-01:02:03.000001|")
}
/// A `MarketDataSnapshot <W>` with this many levels a side, best level first.
fn snapshot(sequence: u32, id: &str, levels: usize) -> Vec<u8> {
    let mut body = venue_header("W", sequence);
    write!(body, "262={id}|55=BTCUSDT|25044=77|268={}|", 2 * levels).unwrap();
    for side in ['0', '1'] {
        for level in 0..levels {
            let (price, quantity) = (price(side, level), quantity(level));
            write!(body, "269={side}|270={price}|271={quantity}|").unwrap();
        }
    }
    frame(&body)
}
fn assert_snapshot(message: &Message, id: &str, levels: usize) {
    assert_eq!(message.kind.as_str(), "W");
    assert!(
        matches!(message.field("MDReqID"), Some(Value::ClientId(v)) if v.as_str() == id),
        "{id}"
    );
    assert_eq!(message.field("LastBookUpdateID"), Some(&Value::Integer(77)));
    let Some(Value::Group(entries)) = message.field("NoMDEntries") else {
        panic!("snapshot entries");
    };
    assert_eq!(entries.len(), 2 * levels);
    for (n, entry) in entries.iter().enumerate() {
        let (side, level) = if n < levels {
            ('0', n)
        } else {
            ('1', n - levels)
        };
        assert_eq!(
            entry.get("MDEntryType"),
            Some(&Value::Code(side.to_string()))
        );
        assert_level(entry, side, level);
    }
}
fn assert_level(entry: &Fields, side: char, level: usize) {
    assert_eq!(
        entry.get("MDEntryPx"),
        Some(&Value::Price(price(side, level)))
    );
    assert_eq!(
        entry.get("MDEntrySize"),
        Some(&Value::Quantity(quantity(level)))
    );
}

/// The venue answers both subscriptions with a snapshot first: one level a side for
/// the book ticker, the requested number for diff depth. An update follows each.
async fn market_data_venue(listener: TcpListener) {
    let (mut stream, _) = listener.accept().await.unwrap();
    assert_eq!(read(&mut stream).await.kind.as_str(), "A");
    let logon = venue_header("A", 1) + "98=0|108=5|25037=synthetic-server|";
    stream.write_all(&frame(&logon)).await.unwrap();

    let ticker = read(&mut stream).await;
    assert_eq!(ticker.field("MarketDepth"), Some(&Value::Integer(1)));
    stream.write_all(&snapshot(2, "ticker", 1)).await.unwrap();
    let best = venue_header("X", 3)
        + "262=ticker|268=1|279=1|269=0|270=100000.00|271=3.00000|55=BTCUSDT|25044=78|";
    stream.write_all(&frame(&best)).await.unwrap();

    let depth = read(&mut stream).await;
    assert_eq!(depth.field("MarketDepth"), Some(&Value::Integer(7_500)));
    stream
        .write_all(&snapshot(4, "depth", LEVELS))
        .await
        .unwrap();
    let update = venue_header("X", 5)
        + "262=depth|268=1|279=2|269=1|270=100000.01|55=BTCUSDT|25043=78|25044=79|";
    stream.write_all(&frame(&update)).await.unwrap();
    stream.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_fix_session_delivers_each_initial_snapshot_whole_and_before_its_updates() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(market_data_venue(listener));
    let config = spot::fix::Config::new(
        Role::MarketData,
        CompId::new("CLIENT").unwrap(),
        Credentials::external_ed25519("synthetic-key", Arc::new(FixedSigner)).unwrap(),
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .endpoint(&address)
    .unwrap()
    .heartbeat(5)
    .unwrap();
    let (session, mut events, driver) = Session::connect(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    assert!(matches!(
        events.recv().await,
        Some(Event::Established { .. })
    ));
    for (id, depth) in [("ticker", 1), ("depth", 7_500)] {
        session
            .send(RequestId::new(id).unwrap(), book(id, "1", depth).unwrap())
            .await
            .unwrap();
    }
    let mut messages = Vec::new();
    while let Some(event) = events.recv().await {
        if let Event::Message { message, .. } = event {
            messages.push(message);
        }
    }
    owner.await.unwrap().unwrap();
    server.await.unwrap();

    let [ticker, best, depth, update] = messages.as_slice() else {
        panic!("{} messages", messages.len());
    };
    assert_snapshot(ticker, "ticker", 1);
    assert_snapshot(depth, "depth", LEVELS);
    for (message, action, last) in [(best, "1", 78), (update, "2", 79)] {
        assert_eq!(message.kind.as_str(), "X");
        let Some(Value::Group(entries)) = message.field("NoMDEntries") else {
            panic!("update entries");
        };
        assert_eq!(
            entries[0].get("MDUpdateAction"),
            Some(&Value::Code(action.into()))
        );
        assert_eq!(
            entries[0].get("LastBookUpdateID"),
            Some(&Value::Integer(last))
        );
    }
}

#[test]
fn a_fix_snapshot_of_an_empty_book_has_no_levels() {
    // The book ticker's snapshot in the FIX page's own sample.
    let body = "35=W|49=SPOT|56=EXAMPLE|34=34|52=20241019-05:41:52.867164|262=BOOK_TICKER_1_2|55=BNBBUSD|25044=0|268=0|";
    let message = decode(Role::MarketData, &frame(body)).unwrap();
    assert_eq!(message.field("NoMDEntries"), Some(&Value::Group(vec![])));
}

#[test]
fn a_binary_fix_snapshot_keeps_7500_levels_on_each_side() {
    // FIX SBE schema 1:2, template 204: bids and asks are separate groups whose 16-bit
    // counts hold 7,500, and no field names the subscription.
    let mut bytes = vec![0; 6];
    for value in [10_u16, 204, 1, 2] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&1_790_471_000_123_456_i64.to_le_bytes());
    bytes.extend_from_slice(&77_i64.to_le_bytes());
    bytes.extend_from_slice(&(-2_i8).to_le_bytes());
    bytes.extend_from_slice(&(-5_i8).to_le_bytes());
    for side in ['0', '1'] {
        bytes.push(16);
        bytes.extend_from_slice(&u16::try_from(LEVELS).unwrap().to_le_bytes());
        for level in 0..LEVELS {
            for value in [price(side, level), quantity(level)] {
                let mantissa = i64::try_from(value.mantissa()).unwrap();
                bytes.extend_from_slice(&mantissa.to_le_bytes());
            }
        }
    }
    bytes.push(7);
    bytes.extend_from_slice(b"BTCUSDT");
    let length = u32::try_from(bytes.len()).unwrap();
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    bytes[4..6].copy_from_slice(&0xeb50_u16.to_le_bytes());

    let message = decode_sbe(Role::MarketData, &bytes).unwrap();
    assert_eq!(message.kind.as_str(), "W");
    assert_eq!(message.field("Symbol"), Some(&Value::Symbol(btcusdt())));
    assert_eq!(message.field("LastBookUpdateID"), Some(&Value::Integer(77)));
    for (side, group) in [('0', "MDEntriesBids"), ('1', "MDEntriesAsks")] {
        let Some(Value::Group(entries)) = message.field(group) else {
            panic!("{group}");
        };
        assert_eq!(entries.len(), LEVELS);
        for (level, entry) in entries.iter().enumerate() {
            assert_level(entry, side, level);
        }
    }
}
