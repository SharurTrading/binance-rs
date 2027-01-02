// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Native advanced streams preserve generations, protocol routes and exact values.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::{
    Credentials, Decimal, SensitiveString, WeightPools,
    advanced_trading::{
        self,
        config::{Config, Product},
        streams::StreamEvent,
    },
};
use futures_util::{SinkExt, StreamExt};
use support::deadline;
use tokio::net::TcpListener;
use tokio_websockets::{Message, ServerBuilder};

fn config<P: Product>() -> Config<P> {
    Config::with_pools(&WeightPools::new())
        .unwrap()
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
}

macro_rules! user_stream {
    ($test:ident,$product:ident,$base:literal,$path:literal,$frame:literal,$variant:ident) => {
        #[tokio::test]
        async fn $test() {
            use advanced_trading::$product;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (send_later, receive_later) = tokio::sync::oneshot::channel();
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut peek = [0; 1024];
                let len = tcp.peek(&mut peek).await.unwrap();
                assert!(
                    std::str::from_utf8(&peek[..len])
                        .unwrap()
                        .starts_with(concat!("GET ", $path, " "))
                );
                let (_, mut ws) = ServerBuilder::new().accept(tcp).await.unwrap();
                ws.send(Message::text($frame)).await.unwrap();
                let mut malformed: serde_json::Value = serde_json::from_str($frame).unwrap();
                malformed["E"] = serde_json::json!("invalid timestamp");
                ws.send(Message::text(malformed.to_string())).await.unwrap();
                ws.send(Message::text($frame)).await.unwrap();
                ws.send(Message::text(
                    r#"{"e":"futureNativeEvent","E":1700000001001,"future":"native"}"#,
                ))
                .await
                .unwrap();
                receive_later.await.unwrap();
                ws.send(Message::text($frame)).await.unwrap();
                while let Some(m) = ws.next().await {
                    if m.unwrap().is_close() {
                        break;
                    }
                }
            });
            let (mut stream, driver) = $product::Streams::user_data(
                config()
                    .streams_url(&format!("ws://{addr}{}", $base))
                    .unwrap(),
                SensitiveString::new("synthetic-listen-key"),
            )
            .await
            .unwrap();
            let driver = tokio::spawn(driver.run());
            assert!(matches!(
                stream.recv().await,
                Some(StreamEvent::Established(_))
            ));
            assert!(matches!(
                stream.recv().await,
                Some(StreamEvent::Data {
                    payload: $product::event_payloads::Payload::$variant(_),
                    ..
                })
            ));
            assert!(matches!(stream.recv().await, Some(StreamEvent::RecordLoss { stream: None, error: binance_client::Error::MalformedEvent { kind: _, field, expected: _ }, .. }) if field == "E"));
            assert!(matches!(stream.recv().await, Some(StreamEvent::Data { payload: $product::event_payloads::Payload::$variant(_), .. })));
            assert!(matches!(
                stream.recv().await,
                Some(StreamEvent::Data {
                    payload: $product::event_payloads::Payload::Unknown(_),
                    ..
                })
            ));
            if <$product::Protocol as advanced_trading::streams::StreamingProduct>::MAX_GENERATION_AGE.is_none() {
                tokio::time::pause();
                tokio::time::advance(std::time::Duration::from_hours(25)).await;
            }
            send_later.send(()).unwrap();
            assert!(matches!(stream.recv().await, Some(StreamEvent::Data { payload: $product::event_payloads::Payload::$variant(_), .. })));
            stream.close().await.unwrap();
            loop {
                match stream.recv().await.expect("retirement evidence") {
                    StreamEvent::Retired(_) => break,
                    StreamEvent::Gap { error, .. } => panic!("unexpected gap: {error:?}"),
                    _ => {},
                }
            }
            driver.await.unwrap().unwrap();
            server.await.unwrap();
        }
    };
}
user_stream!(
    portfolio_margin_native_execution_route,
    portfolio_margin,
    "/pm",
    "/pm/ws/synthetic-listen-key",
    r#"{"e":"ACCOUNT_UPDATE","fs":"CM","E":1700000001000,"T":1700000000999,"a":{"m":"ORDER","B":[{"a":"BTC","wb":"0.123456789123456789","cw":"0.1","bc":"0"}],"P":[]}}"#,
    AccountUpdate
);
user_stream!(
    portfolio_margin_pro_native_execution_route,
    portfolio_margin_pro,
    "/pm-classic",
    "/pm-classic/ws/synthetic-listen-key",
    r#"{"e":"PM_PRO_ACCOUNT_UPDATE","E":1700000001000,"T":1700000000999,"u":"1.99999999","eq":"30.23416728","ae":"30.23416728","im":"20.6783833","mm":"15.11708371","avb":"3.98972738","vmw":"3.98972738"}"#,
    PmProAccountUpdate
);
user_stream!(
    stocks_native_order_report_route,
    stocks,
    "/equity",
    "/equity/ws/synthetic-listen-key@orderReport",
    r#"{"e":"orderReport","E":1700000001000,"T":1700000000999,"s":"AAPL","i":"synthetic-order","c":"0123456789abcdef0123456789abcdef","S":"BUY","o":"LIMIT","X":"PARTIALLY_FILLED","q":"USD","b":"EQ_AAPL","p":185.5,"Q":10,"fq":5,"FN":927.5,"tc":1856.2,"Z":50}"#,
    OrderReportStream
);

#[tokio::test]
async fn alpha_subscription_retains_full_depth_continuity_without_building_a_book() {
    use advanced_trading::alpha;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(tcp).await.unwrap();
        let request: serde_json::Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().as_text().unwrap()).unwrap();
        assert_eq!(request["method"], "SUBSCRIBE");
        assert_eq!(
            request["params"],
            serde_json::json!(["alpha_173usdt@fulldepth@500ms"])
        );
        ws.send(Message::text(
            serde_json::json!({"result":null,"id":request["id"]}).to_string(),
        ))
        .await
        .unwrap();
        ws.send(Message::text(r#"{"stream":"alpha_173usdt@fulldepth@500ms","data":{"e":"depthUpdate","E":1700000001000,"T":1700000000999,"s":"ALPHA_173USDT","U":7,"u":9,"pu":6,"b":[["0.123456789123456789","0"]],"a":[["0.2","3"]]}}"#)).await.unwrap();
        let list: serde_json::Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().as_text().unwrap()).unwrap();
        assert_eq!(list["method"], "LIST_SUBSCRIPTION");
        ws.send(Message::text(
            serde_json::json!({"result":["alpha_173usdt@fulldepth@500ms"],"id":list["id"]})
                .to_string(),
        ))
        .await
        .unwrap();
        while let Some(m) = ws.next().await {
            if m.unwrap().is_close() {
                break;
            }
        }
    });
    let (mut streams, driver) = alpha::Streams::connect(
        config()
            .streams_url(&format!("ws://{addr}/w3w/wsa/stream"))
            .unwrap(),
    )
    .await
    .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(StreamEvent::Established(_))
    ));
    let name = alpha::Stream::full_depth_stream(
        &binance_client::Symbol::new("ALPHA_173USDT").unwrap(),
        "500ms",
    )
    .unwrap();
    streams.subscribe(&[name], deadline()).await.unwrap();
    let Some(StreamEvent::Data {
        payload: alpha::event_payloads::Payload::FullDepthStream(data),
        ..
    }) = streams.recv().await
    else {
        panic!("typed native depth")
    };
    assert_eq!(data.upper_u, 7);
    assert_eq!(data.u, 9);
    assert_eq!(data.pu, 6);
    let levels = data.b;
    assert_eq!(
        levels[0].price,
        Decimal::from_str_exact("0.123456789123456789").unwrap()
    );
    assert_eq!(levels[0].quantity, Decimal::ZERO);
    assert_eq!(
        serde_json::to_value(levels[0]).unwrap(),
        serde_json::json!(["0.123456789123456789", "0"])
    );
    assert_eq!(
        streams.list_subscriptions(deadline()).await.unwrap(),
        vec!["alpha_173usdt@fulldepth@500ms"]
    );
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn alpha_record_loss_names_the_redacted_stream_its_envelope_carried() {
    use advanced_trading::alpha;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let (_, mut ws) = ServerBuilder::new().accept(tcp).await.unwrap();
        let request: serde_json::Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().as_text().unwrap()).unwrap();
        let answer = serde_json::json!({"result":null,"id":request["id"]});
        for frame in [
            answer.to_string(),
            r#"{"stream":"alpha_173usdt@fulldepth@500ms","data":{"e":"depthUpdate","E":1,"T":1,"s":"ALPHA_173USDT","U":10,"u":12,"pu":9,"b":[["bad","1"]],"a":[]}}"#.to_owned(),
            r#"{"stream":"alpha_173usdt@fulldepth@500ms"}"#.to_owned(),
            r#"{"stream":7,"data":{}}"#.to_owned(),
            "{not-json".to_owned(),
        ] {
            ws.send(Message::text(frame)).await.unwrap();
        }
        while let Some(m) = ws.next().await {
            if m.unwrap().is_close() {
                break;
            }
        }
    });
    let (mut streams, driver) = alpha::Streams::connect(
        config()
            .streams_url(&format!("ws://{addr}/w3w/wsa/stream"))
            .unwrap(),
    )
    .await
    .unwrap();
    let driver = tokio::spawn(driver.run());
    assert!(matches!(
        streams.recv().await,
        Some(StreamEvent::Established(_))
    ));
    let symbol = binance_client::Symbol::new("ALPHA_173USDT").unwrap();
    let name = alpha::Stream::full_depth_stream(&symbol, "500ms").unwrap();
    streams.subscribe(&[name], deadline()).await.unwrap();
    // A lost depth record names its stream, still redacted as `Data` names are.
    let Some(StreamEvent::RecordLoss {
        stream: Some(lost),
        error:
            binance_client::Error::MalformedEvent {
                kind,
                field,
                expected: _,
            },
        ..
    }) = streams.recv().await
    else {
        panic!("depth record loss naming its stream")
    };
    assert_eq!(kind, "fullDepthStream");
    assert!(field.starts_with('b'), "{field}");
    assert_eq!(lost.as_str(), "alpha_173usdt@fulldepth@500ms");
    assert!(!format!("{lost:?}").contains("alpha_173usdt"));
    // An envelope that names a stream but carries no `data` lost that stream's record.
    let Some(StreamEvent::RecordLoss {
        stream: Some(named),
        error: binance_client::Error::Gap("malformed native combined-stream envelope"),
        ..
    }) = streams.recv().await
    else {
        panic!("envelope without data naming its stream")
    };
    assert_eq!(named.as_str(), "alpha_173usdt@fulldepth@500ms");
    assert!(!format!("{named:?}").contains("alpha_173usdt"));
    // A non-string name, or a frame that is not JSON, names nothing.
    assert!(matches!(
        streams.recv().await,
        Some(StreamEvent::RecordLoss {
            stream: None,
            error: binance_client::Error::Gap("malformed native combined-stream envelope"),
            ..
        })
    ));
    assert!(matches!(
        streams.recv().await,
        Some(StreamEvent::RecordLoss {
            stream: None,
            error: binance_client::Error::Gap("malformed JSON event"),
            ..
        })
    ));
    streams.close().await.unwrap();
    while !matches!(streams.recv().await, Some(StreamEvent::Retired(_))) {}
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[test]
fn malformed_known_execution_money_fails_and_future_events_remain_explicit() {
    use advanced_trading::{portfolio_margin as pm, portfolio_margin_pro as pro, stocks};
    let good = serde_json::json!({"e":"ACCOUNT_UPDATE","fs":"CM","E":1_700_000_001_000_i64,"T":1_700_000_000_999_i64,"a":{"m":"ORDER","B":[{"a":"BTC","wb":"0.123456789123456789","cw":"0.1","bc":"0"}],"P":[]}});
    let pm::event_payloads::Payload::AccountUpdate(event) =
        pm::event_payloads::decode(None, good.clone()).unwrap()
    else {
        panic!("native update")
    };
    assert_eq!(event.fs, "CM");
    assert_eq!(
        event.a.upper_b.unwrap()[0].wb,
        Decimal::from_str_exact("0.123456789123456789").unwrap()
    );
    let mut bad = good;
    bad["a"]["B"][0]["wb"] = serde_json::json!("NaN");
    assert!(pm::event_payloads::decode(None, bad).is_err());
    assert!(
        pro::event_payloads::decode(
            None,
            serde_json::json!({"e":"PM_PRO_ACCOUNT_UPDATE","E":1,"eq":"bad"})
        )
        .is_err()
    );
    assert!(
        stocks::event_payloads::decode(
            Some("orderReportStream"),
            serde_json::json!({"e":"orderReport","E":1,"s":"AAPL","p":"bad"})
        )
        .is_err()
    );
}

#[test]
fn every_native_event_accepts_its_documented_categories_without_financial_coercion() {
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/advanced-native-events.json")).unwrap();
    for case in fixtures["cases"].as_array().unwrap() {
        let frame = case["frame"].clone();
        let kind = case["kind"].as_str();
        let result=match case["product"].as_str().unwrap(){
            "portfolio_margin"=>advanced_trading::portfolio_margin::event_payloads::decode(kind,frame).map(|v|!matches!(v,advanced_trading::portfolio_margin::event_payloads::Payload::Unknown(_))),
            "portfolio_margin_pro"=>advanced_trading::portfolio_margin_pro::event_payloads::decode(kind,frame).map(|v|!matches!(v,advanced_trading::portfolio_margin_pro::event_payloads::Payload::Unknown(_))),
            "alpha"=>advanced_trading::alpha::event_payloads::decode(kind,frame).map(|v|!matches!(v,advanced_trading::alpha::event_payloads::Payload::Unknown(_))),
            "stocks"=>advanced_trading::stocks::event_payloads::decode(kind,frame).map(|v|!matches!(v,advanced_trading::stocks::event_payloads::Payload::Unknown(_))),
            _=>panic!("fixture product"),
        };
        assert!(
            result.unwrap_or_else(|e| panic!("{} native typing: {e:?}", case["name"])),
            "{} must be typed",
            case["name"]
        );
    }
}

#[test]
fn missing_assets_position_mode_and_full_depth_continuity_are_gaps() {
    use advanced_trading::{alpha, portfolio_margin as pm};
    for frame in [
        serde_json::json!({"e":"ACCOUNT_UPDATE","fs":"CM","E":1,"T":1,"a":{"m":"ORDER","B":[{"wb":"1","cw":"1","bc":"0"}]}}),
        serde_json::json!({"e":"ACCOUNT_UPDATE","fs":"CM","E":1,"T":1,"a":{"m":"ORDER","P":[{"s":"BTCUSD_PERP","pa":"1","ep":"1","cr":"0","up":"0"}]}}),
    ] {
        assert!(pm::event_payloads::decode(None, frame).is_err());
    }
    let full = serde_json::json!({"e":"depthUpdate","E":1,"s":"ALPHA_1USDT","U":7,"u":9,"pu":6,"b":[["1","0"]],"a":[["2","1"]]});
    assert!(alpha::event_payloads::decode(Some("fullDepthStream"), full.clone()).is_ok());
    for field in ["U", "u", "pu", "b", "a"] {
        let mut missing = full.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            alpha::event_payloads::decode(Some("fullDepthStream"), missing).is_err(),
            "missing {field}"
        );
    }
}

#[test]
fn portfolio_open_order_loss_is_one_exact_account_total() {
    use advanced_trading::portfolio_margin::event_payloads::{Payload, decode};
    let frame = serde_json::json!({"e":"openOrderLoss","E":1_678_710_578_788_i64,"o":"-310.123456789123456789"});
    let Payload::OpenOrderLoss(event) = decode(None, frame.clone()).unwrap() else {
        panic!("native open-order loss")
    };
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value, frame);
    // The per-asset payload Binance retired on 2026-11-23 states no account total.
    for stale in [
        serde_json::json!({"e":"openOrderLoss","E":1,"O":[{"a":"BUSD","o":"-0.1232313"}]}),
        serde_json::json!({"e":"openOrderLoss","E":1,"o":""}),
        serde_json::json!({"e":"openOrderLoss","E":1}),
    ] {
        let Err(binance_client::Error::MalformedEvent { kind, .. }) = decode(None, stale) else {
            panic!("malformed open-order loss")
        };
        assert_eq!(kind, "openOrderLoss");
    }
}

/// The user-data page and the stream catalog name this event differently, so both decode.
#[test]
fn portfolio_risk_level_change_decodes_under_both_documented_names() {
    use advanced_trading::portfolio_margin::event_payloads::{Payload, decode};
    for name in ["riskLevelChange", "RISK_LEVEL_CHANGE"] {
        let mut frame = serde_json::json!({"e":name,"E":1,"u":"1.99999999","s":"MARGIN_CALL","eq":"30.23416728","ae":"30.23416728","m":"15.11708371"});
        let Payload::RiskLevelChange(event) = decode(None, frame.clone()).unwrap() else {
            panic!("{name}: not the risk event")
        };
        assert_eq!((event.e.as_str(), event.s.as_str()), (name, "MARGIN_CALL"));
        // A loss names the kind that was sent, not its other spelling.
        frame["u"] = serde_json::json!("high");
        let Err(binance_client::Error::MalformedEvent { kind, .. }) = decode(None, frame) else {
            panic!("{name}: a malformed level must fail")
        };
        assert_eq!(kind, name);
    }
}

#[test]
fn portfolio_algo_updates_name_their_coin_margined_orders() {
    use advanced_trading::portfolio_margin::event_payloads::{Payload, decode};
    let frame = serde_json::json!({"e":"ALGO_UPDATE","T":1,"E":2,"fs":"CM","ao":{"caid":"caller-cm-algo","aid":7,"at":"CONDITIONAL","o":"STOP_MARKET","s":"BTCUSD_PERP","S":"SELL","q":"3","X":"NEW","tp":"90000.1","p":"0"}});
    let Payload::AlgoOrderUpdate(event) = decode(None, frame).unwrap() else {
        panic!("native algo update")
    };
    assert_eq!(event.fs, "CM");
    let client_algo_id = event.ao.caid.as_ref().unwrap().named().unwrap();
    assert_eq!(client_algo_id.as_str(), "caller-cm-algo");
    assert_eq!(event.ao.s.named().unwrap().as_str(), "BTCUSD_PERP");
    assert_eq!(event.ao.q, Decimal::from(3));
}

#[test]
fn portfolio_algo_updates_state_why_an_order_failed_and_what_it_became() {
    use advanced_trading::portfolio_margin::event_payloads::{Payload, decode};
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    let read = |frame: &serde_json::Value| {
        let Payload::AlgoOrderUpdate(event) = decode(None, frame.clone()).unwrap() else {
            panic!("native algo update")
        };
        event
    };
    let mut markets = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        if case["operation"] != "algoOrderUpdate" {
            continue;
        }
        let documented = read(&case["response"]);
        assert_eq!(documented.ao.rm.as_deref(), Some("Reduce Only reject"));
        assert_eq!(documented.ao.ap, Some(Decimal::ZERO));
        assert_eq!(documented.ao.aq, Some(Decimal::ZERO));
        markets.push(documented.fs);

        // Average price and quantity of the resulting order, with a value each so that
        // neither can stand in for the other.
        let mut filled = case["response"].clone();
        filled["ao"]["ap"] = "41973.10000001".into();
        filled["ao"]["aq"] = "0.01000000".into();
        let filled = read(&filled);
        assert_eq!(filled.ao.ap, Some("41973.10000001".parse().unwrap()));
        assert_eq!(filled.ao.aq, Some("0.01000000".parse().unwrap()));
    }
    assert_eq!(markets, ["UM", "CM"]);
}
