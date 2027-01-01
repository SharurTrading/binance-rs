// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Issue #209: a known event that fails to decode names its kind, the path
//! of the failing field, and the expected type — and never the wire value —
//! in every product. Unknown event kinds stay preserved payloads.
//! <https://github.com/SharurTrading/binance-rs/issues/209>

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{
    Error, SensitiveString, Symbol, WeightPools,
    advanced_trading::{alpha, portfolio_margin, portfolio_margin_pro, stocks},
    coinm, margin, options, spot, usdm,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

const SECRET: &str = "SECRET-WIRE-VALUE-209";
const DECIMAL: &str = "an exact decimal";

fn assert_named(error: &Error, kind: &str, field: &str, expected_type: &str) {
    let shown = format!("{error} {error:?}");
    let Error::MalformedEvent {
        kind: actual_kind,
        field: actual_field,
        expected,
    } = error
    else {
        panic!("malformed-event diagnostic required, got {error:?}");
    };
    assert_eq!(actual_kind, kind, "{shown}");
    assert_eq!(actual_field, field, "{shown}");
    assert_eq!(expected, expected_type, "{shown}");
    for part in SECRET.split('-') {
        assert!(!shown.contains(part), "{shown}");
    }
}

#[test]
fn margin_known_event_names_the_failing_field_without_its_value() {
    let mut value = json!({"e":"liabilityChange","E":1_789_024_038_062_i64,"t":"BORROW","L":[{"a":"USDT","p":"1","i":"0"}]});
    value["L"][0]["p"] = json!(SECRET);
    assert_named(
        &margin::event_payloads::user_payload(value).unwrap_err(),
        "liabilityChange",
        "L[0].p",
        DECIMAL,
    );
    let unknown =
        margin::event_payloads::user_payload(json!({"e":"futureMarginEvent","E":1})).unwrap();
    assert!(matches!(
        unknown,
        margin::event_payloads::UserPayload::Unknown(_)
    ));
}

#[test]
fn options_known_event_names_the_failing_field_without_its_value() {
    let value =
        json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"eq":SECRET,"aeq":"1","b":"1","m":"1","u":"1"});
    assert_named(
        &options::event_payloads::user_payload(value).unwrap_err(),
        "ACCOUNT_UPDATE",
        "eq",
        DECIMAL,
    );
    let unknown =
        options::event_payloads::user_payload(json!({"e":"futureOptionsEvent","E":1})).unwrap();
    assert!(matches!(
        unknown,
        options::event_payloads::UserPayload::Unknown(_)
    ));
}

#[test]
fn portfolio_margin_known_event_names_the_failing_field_without_its_value() {
    let mut value = json!({"e":"ACCOUNT_UPDATE","fs":"CM","E":1_700_000_001_000_i64,"T":1_700_000_000_999_i64,"a":{"m":"ORDER","B":[{"a":"BTC","wb":"1","cw":"0.1","bc":"0"}],"P":[]}});
    value["a"]["B"][0]["wb"] = json!(SECRET);
    assert_named(
        &portfolio_margin::event_payloads::decode(None, value).unwrap_err(),
        "ACCOUNT_UPDATE",
        "a.B[0].wb",
        DECIMAL,
    );
    let unknown =
        portfolio_margin::event_payloads::decode(None, json!({"e":"futurePmEvent","E":1})).unwrap();
    assert!(matches!(
        unknown,
        portfolio_margin::event_payloads::Payload::Unknown(_)
    ));
}

#[test]
fn portfolio_margin_pro_known_event_names_the_failing_field_without_its_value() {
    let value = json!({"e":"PM_PRO_ACCOUNT_UPDATE","E":1,"eq":SECRET});
    assert_named(
        &portfolio_margin_pro::event_payloads::decode(None, value).unwrap_err(),
        "PM_PRO_ACCOUNT_UPDATE",
        "eq",
        DECIMAL,
    );
    let unknown =
        portfolio_margin_pro::event_payloads::decode(None, json!({"e":"futurePmProEvent","E":1}))
            .unwrap();
    assert!(matches!(
        unknown,
        portfolio_margin_pro::event_payloads::Payload::Unknown(_)
    ));
}

#[test]
fn alpha_known_event_names_the_failing_field_without_its_value() {
    let value = json!({"e":"depthUpdate","E":1,"s":"ALPHA_1USDT","U":7,"u":9,"pu":6,"b":[[SECRET,"0"]],"a":[]});
    assert_named(
        &alpha::event_payloads::decode(Some("fullDepthStream"), value).unwrap_err(),
        "fullDepthStream",
        "b[0][0]",
        DECIMAL,
    );
    let unknown =
        alpha::event_payloads::decode(Some("futureAlphaStream"), json!({"e":"future","E":1}))
            .unwrap();
    assert!(matches!(
        unknown,
        alpha::event_payloads::Payload::Unknown(_)
    ));
}

#[test]
fn stocks_known_event_names_the_failing_field_without_its_value() {
    let mut value = json!({"e":"orderReport","E":1_700_000_001_000_i64,"T":1_700_000_000_999_i64,"s":"AAPL","i":"synthetic-order","c":"0123456789abcdef0123456789abcdef","S":"BUY","o":"LIMIT","X":"PARTIALLY_FILLED","q":"USD","b":"EQ_AAPL","p":185.5,"Q":10,"fq":5,"FN":927.5,"tc":1856.2,"Z":50});
    value["p"] = json!(SECRET);
    assert_named(
        &stocks::event_payloads::decode(Some("orderReportStream"), value).unwrap_err(),
        "orderReportStream",
        "p",
        DECIMAL,
    );
    let unknown =
        stocks::event_payloads::decode(Some("futureStocksStream"), json!({"e":"future","E":1}))
            .unwrap();
    assert!(matches!(
        unknown,
        stocks::event_payloads::Payload::Unknown(_)
    ));
}

#[test]
fn portfolio_margin_names_the_account_and_commission_evidence_an_event_lacks() {
    use portfolio_margin::event_payloads::decode;
    let account = |a| json!({"e":"ACCOUNT_UPDATE","fs":"UM","E":1,"T":1,"a":a});
    for (value, field, expected) in [
        (
            account(json!({"m": SECRET})),
            "a",
            "an object stating balances (B) or positions (P)",
        ),
        (
            json!({"e":"executionReport","E":1,"n":"0.1","N":null,"c":SECRET}),
            "N",
            "the asset of a nonzero commission",
        ),
        (
            json!({"e":"executionReport","E":1,"n":SECRET,"N":"BNB"}),
            "n",
            DECIMAL,
        ),
        (
            json!({"e":"ORDER_TRADE_UPDATE","fs":"UM","E":1,"T":1,"o":{"n":"0.1"}}),
            "o.N",
            "the asset of a nonzero commission",
        ),
        (
            json!({"e":"ORDER_TRADE_UPDATE","fs":"UM","E":1,"T":1,"o":{"N":SECRET}}),
            "o.n",
            "the amount of a commission whose asset is stated",
        ),
    ] {
        let kind = value["e"].as_str().unwrap().to_owned();
        assert_named(&decode(None, value).unwrap_err(), &kind, field, expected);
    }
}

#[test]
fn options_names_the_asset_a_nonzero_commission_lacks() {
    let value = json!({"e":"ORDER_TRADE_UPDATE","E":1,"T":1,"o":{
        "s":"BTC-261030-90000-C","c":"caller-1","S":"SELL","q":"1","p":"2","ap":"2",
        "x":"TRADE","X":"FILLED","i":7,"l":"1","z":"1","L":"2","n":"-0.01",
        "T":1,"b":"0","a":"0","rp":"0"
    }});
    assert_named(
        &options::event_payloads::user_payload(value).unwrap_err(),
        "ORDER_TRADE_UPDATE",
        "o.N",
        "the asset of a nonzero commission",
    );
}

#[tokio::test]
async fn spot_user_record_loss_names_the_failing_field_or_the_missing_subscription() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let balance = |amount: &str| json!({"e":"balanceUpdate","E":1,"a":"BTC","d":amount,"T":1});
    let frames = [
        json!({"subscriptionId":7,"event":balance(SECRET)}),
        json!({"subscriptionId":SECRET,"event":balance("1")}),
        json!({"subscriptionId":-1,"event":balance(SECRET)}),
        json!({"event":{"e":SECRET,"E":1}}),
        json!({"subscriptionId":7,"event":{"e":"futureSpotEvent","E":2}}),
    ];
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
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .websocket_url(&url)
        .unwrap();
    let (client, mut events, driver) = spot::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        events.recv().await,
        Some(spot::ApiEvent::Established(_))
    ));
    for (field, expected) in [
        ("d", DECIMAL),
        ("subscriptionId", "a nonnegative 64-bit integer"),
        ("d", DECIMAL),
    ] {
        let Some(spot::ApiEvent::RecordLoss { error, .. }) = events.recv().await else {
            panic!("record loss required");
        };
        assert_named(&error, "balanceUpdate", field, expected);
    }
    // The kind of an event this build does not model is venue text, so it is not named.
    let Some(spot::ApiEvent::RecordLoss {
        error: error @ Error::Gap(_),
        ..
    }) = events.recv().await
    else {
        panic!("record loss required");
    };
    assert!(!format!("{error} {error:?}").contains(SECRET));
    let Some(spot::ApiEvent::UserData {
        payload: spot::event_payloads::UserPayload::Unknown(message),
        ..
    }) = events.recv().await
    else {
        panic!("unknown event required");
    };
    assert_eq!(message.as_value(), &json!({"e":"futureSpotEvent","E":2}));
    client.close().await.unwrap();
    while !matches!(events.recv().await, Some(spot::ApiEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn margin_user_record_loss_names_the_failing_field_or_the_missing_subscription() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let balance = |amount: &str| json!({"e":"balanceUpdate","E":1,"a":"BTC","d":amount,"T":1});
    let frames = [
        json!({"subscriptionId":7,"event":balance(SECRET)}),
        json!({"event":balance("1")}),
        json!({"event":{"e":SECRET,"E":1}}),
        json!({"subscriptionId":7,"event":{"e":"futureMarginEvent","E":2}}),
    ];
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
    let config = margin::WsConfig::with_pools(&WeightPools::new())
        .unwrap()
        .api_url(&url)
        .unwrap();
    let (client, mut events, driver) = margin::WsClient::connect(config).await.unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        events.recv().await,
        Some(margin::ApiEvent::Established(_))
    ));
    for (field, expected) in [
        ("d", DECIMAL),
        ("subscriptionId", "a nonnegative 64-bit integer"),
    ] {
        let Some(margin::ApiEvent::RecordLoss { error, .. }) = events.recv().await else {
            panic!("record loss required");
        };
        assert_named(&error, "balanceUpdate", field, expected);
    }
    assert!(matches!(
        events.recv().await,
        Some(margin::ApiEvent::RecordLoss {
            error: Error::Gap(_),
            ..
        })
    ));
    assert!(matches!(
        events.recv().await,
        Some(margin::ApiEvent::UserData {
            payload: margin::event_payloads::UserPayload::Unknown(_),
            ..
        })
    ));
    client.close().await.unwrap();
    while !matches!(events.recv().await, Some(margin::ApiEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn usdm_record_loss_names_the_failing_field_without_its_value() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        let bad = json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"a":{"m":"ORDER","P":[{"s":"BTCUSDT","pa":"1","ep":"100","cr":"0","up":"0","mt":"cross","ps":"BOTH","iw":SECRET}]}});
        ws.send(Message::text(bad.to_string())).await.unwrap();
        ws.send(Message::text(
            json!({"e":"futureUsdmEvent","E":2}).to_string(),
        ))
        .await
        .unwrap();
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let config = usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .streams_url(&url)
        .unwrap();
    let (mut streams, driver) =
        usdm::Streams::user_data(config, &SensitiveString::new("synthetic-listen-key"))
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(usdm::StreamEvent::Established(_))
    ));
    let Some(usdm::StreamEvent::RecordLoss { error, .. }) = streams.recv().await else {
        panic!("record loss required");
    };
    assert_named(&error, "ACCOUNT_UPDATE", "a.P[0].iw", DECIMAL);
    assert!(matches!(
        streams.recv().await,
        Some(usdm::StreamEvent::Data {
            payload: usdm::streams::StreamPayload::User(
                usdm::event_payloads::UserPayload::Unknown(_)
            ),
            ..
        })
    ));
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(usdm::StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn coinm_record_loss_names_the_failing_field_without_its_value() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        let bad = json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"a":{"m":"ORDER","P":[{"s":"BTCUSD_PERP","pa":"1","ep":"100","cr":"0","up":"0","mt":"cross","ps":"BOTH","iw":SECRET}]}});
        ws.send(Message::text(bad.to_string())).await.unwrap();
        ws.send(Message::text(
            json!({"e":"futureCoinmEvent","E":2}).to_string(),
        ))
        .await
        .unwrap();
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let config = coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .streams_url(&url)
        .unwrap();
    let (mut streams, driver) =
        coinm::Streams::user_data(config, &SensitiveString::new("synthetic-listen-key"))
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(coinm::StreamEvent::Established(_))
    ));
    let Some(coinm::StreamEvent::RecordLoss { error, .. }) = streams.recv().await else {
        panic!("record loss required");
    };
    assert_named(&error, "ACCOUNT_UPDATE", "a.P[0].iw", DECIMAL);
    assert!(matches!(
        streams.recv().await,
        Some(coinm::StreamEvent::Data {
            payload: coinm::streams::StreamPayload::User(
                coinm::event_payloads::UserPayload::Unknown(_)
            ),
            ..
        })
    ));
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(coinm::StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn spot_record_loss_names_the_failing_field_without_its_value() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(stream).await.unwrap();
        let bad = json!({"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":1,"a":5,"s":"BTCUSDT","p":SECRET,"q":"2","f":100,"l":101,"T":1,"m":true,"M":true}});
        ws.send(Message::text(bad.to_string())).await.unwrap();
        while let Some(message) = ws.next().await {
            if message.unwrap().is_close() {
                break;
            }
        }
    });
    let stream = spot::Stream::agg_trade(&Symbol::new("BTCUSDT").unwrap()).unwrap();
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .streams_url(&url)
        .unwrap();
    let (mut streams, driver) = spot::Streams::connect(config, &[stream]).await.unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(spot::StreamEvent::Established(_))
    ));
    // Skip any subscription bookkeeping; the first record loss is the bad trade.
    loop {
        match streams.recv().await {
            Some(spot::StreamEvent::RecordLoss { error, .. }) => {
                assert_named(&error, "aggTrade", "p", DECIMAL);
                break;
            }
            Some(_) => {}
            None => panic!("record loss required"),
        }
    }
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(spot::StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}
