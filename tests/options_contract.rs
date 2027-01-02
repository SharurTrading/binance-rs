// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Options native identity, financial data, and single-attempt execution contracts.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]
use binance_client::{Decimal, options};
use serde_json::json;

#[test]
fn option_order_requires_caller_identity_and_limit_price() {
    let order = options::rest_requests::NewOrder::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .quantity(Decimal::ONE);
    assert!(order.clone().price(Decimal::ONE).build().is_err());
    assert!(
        order
            .clone()
            .client_order_id(options::ClientOrderId::new("caller-1").unwrap())
            .build()
            .is_err()
    );
    assert!(
        order
            .price(Decimal::ONE)
            .client_order_id(options::ClientOrderId::new("caller-1").unwrap())
            .build()
            .is_ok()
    );
}

#[test]
fn option_financial_strings_are_exact_and_required() {
    let data = json!({"time": 1, "indexPrice": "0.0000000000000000000000000001"});
    let response: options::rest_models::IndexPriceResponse = serde_json::from_value(data).unwrap();
    assert_eq!(
        response.index_price,
        Decimal::from_str_exact("0.0000000000000000000000000001").unwrap()
    );
    assert!(
        serde_json::from_value::<options::rest_models::IndexPriceResponse>(
            json!({"time": 1, "indexPrice":"1e-29"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<options::rest_models::IndexPriceResponse>(json!({"time": 1}))
            .is_err()
    );
}

#[test]
fn option_streams_retain_contract_and_route() {
    let symbol = options::Symbol::new("BTC-261030-90000-C").unwrap();
    let stream = options::Stream::trade_streams(&symbol).unwrap();
    assert_eq!(stream.name(), "btc-261030-90000-c@optionTrade");
    assert_eq!(stream.route(), options::Route::Public);
    assert!(options::Stream::diff_book_depth_streams(&symbol, "200ms").is_err());
}

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;
use binance_client::{BudgetLimits, Budgets, Credentials, Error, Outcome};
fn config() -> options::Config {
    options::Config::new(options::Environment::Demo)
        .unwrap()
        .budgets(Budgets::new(BudgetLimits::options()).unwrap())
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}
fn order() -> options::rest_requests::NewOrder {
    options::rest_requests::NewOrder::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .quantity(Decimal::ONE)
        .price(Decimal::ONE)
        .client_order_id(options::ClientOrderId::new("caller-1").unwrap())
        .build()
        .unwrap()
}

#[tokio::test]
async fn option_mutation_lost_body_is_unknown_sent_once_and_keeps_caller_id() {
    let fixture =
        support::HttpFixture::new(200, "X-MBX-USED-WEIGHT-1M: 13\r\n", "{", Some(90), false).await;
    let client = options::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let error = client
        .new_order(&order(), support::deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    match error {
        Error::Transport {
            client_order_ids,
            meta: Some(meta),
            ..
        } => {
            assert_eq!(client_order_ids["clientOrderId"], "caller-1");
            assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 13);
        }
        error => panic!("unexpected error {error:?}"),
    }
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn option_unknown_codes_stay_unknown_and_documented_refusals_are_rejected() {
    for (code, outcome) in [
        (-1121, Outcome::Rejected),
        (-4078, Outcome::Unknown),
        (-99_999, Outcome::Unknown),
    ] {
        let fixture = support::HttpFixture::new(
            400,
            "",
            &json!({"code":code,"msg":"synthetic"}).to_string(),
            None,
            false,
        )
        .await;
        let client = options::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
        let error = client
            .new_order(&order(), support::deadline())
            .await
            .unwrap_err();
        assert_eq!(error.outcome(), Some(outcome));
        assert_eq!(fixture.connections_accepted(), 1);
        fixture.finish().await;
    }
}

#[test]
fn options_batch_preserves_success_refusal_and_malformed_member() {
    let data: options::rest_models::PlaceMultipleOrdersResponse = serde_json::from_value(json!([
        {"orderId":7,"symbol":"BTC-261030-90000-C","clientOrderId":"caller-1"},
        {"code":-2010,"msg":"synthetic"},
        {"orderId":9,"symbol":"BTC-261030-90000-C","clientOrderId":"caller-3","price":"1e-29"}
    ]))
    .unwrap();
    assert_eq!(data.len(), 3);
    assert!(matches!(&data[0],options::wire::BatchResult::Success(v) if v.order_id.value()==7));
    assert!(
        matches!(&data[1],options::wire::BatchResult::Failure(v) if v.outcome()==Outcome::Rejected)
    );
    assert!(matches!(&data[2], options::wire::BatchResult::Unknown(_)));
    let nested = options::rest_models::PlaceMultipleOrdersOrdersInputItem::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .quantity(Decimal::ONE)
        .price(Decimal::ONE)
        .client_order_id(options::ClientOrderId::new("same-id").unwrap())
        .build()
        .unwrap();
    let batch = |members| {
        options::rest_requests::PlaceMultipleOrders::new()
            .orders(members)
            .build()
    };
    assert!(batch(vec![nested.clone()]).is_ok());
    assert!(matches!(
        batch(vec![nested.clone(), nested.clone()]),
        Err(Error::Validation("duplicate Options batch identity"))
    ));
    assert!(matches!(
        batch(vec![nested.quantity(Decimal::ZERO)]),
        Err(Error::Validation("positive Options amount"))
    ));
}

#[test]
fn options_partial_balance_event_retains_native_assets_without_replacing_account() {
    let payload = options::event_payloads::user_payload(json!({"stream":"synthetic","data":{
        "e":"BALANCE_POSITION_UPDATE","E":1,"T":1,"m":"ORDER",
        "B":[{"a":"USDT","b":"2","bc":"0.0000000000000000000000000001"}],
        "P":[{"s":"BTC-261030-90000-C","c":"-1","p":"-2","a":"2"}]
    }}))
    .unwrap();
    match payload {
        options::event_payloads::UserPayload::BalancePositionUpdate(v) => {
            assert_eq!(v.upper_b.len(), 1);
            assert_eq!(v.upper_b[0].a.named().unwrap().as_str(), "USDT");
            assert_eq!(v.upper_p[0].c, Decimal::NEGATIVE_ONE);
            assert_eq!(
                v.upper_p[0].s.named().unwrap().as_str(),
                "BTC-261030-90000-C"
            );
        }
        _ => panic!("wrong event kind"),
    }
    assert!(options::event_payloads::user_payload(json!({"e":"BALANCE_POSITION_UPDATE","E":1,"B":[{"a":"USDT","b":"oops","bc":"0"}],"P":[]})).is_err());
}

#[test]
fn options_budget_authority_is_native_and_unsupported_intervals_are_refused() {
    let info = |interval| {
        serde_json::from_value::<options::rest_models::ExchangeInformationResponse>(json!({
        "serverTime":1,"optionContracts":[],"optionAssets":[],"optionSymbols":[],
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":73},
        {"rateLimitType":"ORDERS","interval":interval,"intervalNum":1,"limit":17}]
    })).unwrap()
    };
    let limits = options::budget_limits(&info("MINUTE")).unwrap();
    assert_eq!(limits.weight_per_minute, 73);
    assert_eq!(limits.orders_per_minute, 17);
    assert!(options::budget_limits(&info("HOUR")).is_err());
}

#[test]
fn options_depth_events_retain_native_ids_and_signed_exact_levels() {
    let value = json!({"e":"depthUpdate","E":1,"T":2,"s":"BTC-261030-90000-C",
        "U":10,"u":11,"pu":9,"b":[["-1.25000001","0"]],"a":[["0","-2.75"]]});
    let event: options::stream_models::DiffBookDepthStreamsEvent =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        (
            event.first_update_id,
            event.final_update_id,
            event.previous_final_update_id
        ),
        (10, 11, 9)
    );
    assert_eq!(event.b[0].price, Decimal::new(-125_000_001, 8));
    assert_eq!(event.b[0].quantity, Decimal::ZERO);
    assert_eq!(event.a[0].price, Decimal::ZERO);
    assert_eq!(event.a[0].quantity, Decimal::new(-275, 2));
    let mut missing = value;
    missing.as_object_mut().unwrap().remove("pu");
    assert!(
        serde_json::from_value::<options::stream_models::DiffBookDepthStreamsEvent>(missing)
            .is_err()
    );
}

#[test]
fn options_depth_snapshots_retain_finite_venue_evidence_and_refuse_bad_decimals() {
    let value = json!({"lastUpdateId":12,"T":2,"bids":[["-1.25","2.75000001"]],"asks":[]});
    let snapshot: options::rest_models::OrderBookResponse =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(snapshot.last_update_id, 12);
    assert_eq!(snapshot.bids[0].price, Decimal::new(-125, 2));
    assert_eq!(snapshot.bids[0].quantity, Decimal::new(275_000_001, 8));
    assert_eq!(snapshot.asks, []);
    let mut missing = value.clone();
    missing.as_object_mut().unwrap().remove("lastUpdateId");
    assert!(serde_json::from_value::<options::rest_models::OrderBookResponse>(missing).is_err());
    let mut malformed = value;
    malformed["bids"] = json!([["0.00000000000000000000000000001", "1"]]);
    assert!(serde_json::from_value::<options::rest_models::OrderBookResponse>(malformed).is_err());
    assert!(serde_json::from_value::<options::wire::PriceLevel>(json!(["1", "2", "3"])).is_err());
}

#[tokio::test]
async fn options_socket_preserves_new_input_after_a_malformed_record() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_websockets::{Limits, Message, ServerBuilder};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (continue_tx, continue_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let (request, mut peer) = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(tcp)
            .await
            .unwrap();
        assert!(request.uri().path().starts_with("/private/ws/"));
        peer.send(Message::ping(b"synthetic-ping".as_slice()))
            .await
            .unwrap();
        for event in [
            json!({"stream":"synthetic","data":{"e":"BALANCE_POSITION_UPDATE","E":1,"T":1,"m":"ORDER","B":[{"a":"USDT","b":"2","bc":"0"}],"P":[]}}),
            json!({"stream":"synthetic","data":{"e":"futureOptionsEvent","E":2,"acceptedEvidence":"retained"}}),
            json!({"stream":"synthetic","data":{"e":"BALANCE_POSITION_UPDATE","E":3,"B":[{"a":"USDT","b":"oops","bc":"0"}],"P":[]}}),
        ] {
            peer.send(Message::text(event.to_string())).await.unwrap();
        }
        continue_rx.await.unwrap();
        peer.send(Message::text(json!({"e":"BALANCE_POSITION_UPDATE","E":4,"T":4,"m":"ORDER","B":[{"a":"USDT","b":"3","bc":"1"}],"P":[]}).to_string())).await.unwrap();
        while let Some(message) = peer.next().await {
            if message.unwrap().is_close() {
                peer.flush().await.unwrap();
                break;
            }
        }
    });
    let (mut streams, driver) = options::Streams::user_data(
        config().streams_url(&url).unwrap(),
        &binance_client::SensitiveString::new("synthetic-key"),
    )
    .await
    .unwrap();
    let driver = tokio::spawn(driver.run());
    let generation = streams.generation();
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::Established(g)) if g==generation)
    );
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::Data { generation:g,payload:options::streams::StreamPayload::User(options::event_payloads::UserPayload::BalancePositionUpdate(_)) }) if g==generation)
    );
    assert!(matches!(
        streams.recv().await,
        Some(options::StreamEvent::Data {
            payload: options::streams::StreamPayload::User(
                options::event_payloads::UserPayload::Unknown(_)
            ),
            ..
        })
    ));
    // A user-data envelope's name is never surfaced: it can carry the listen key.
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::RecordLoss{generation:g,stream:None,..}) if g==generation)
    );
    continue_tx.send(()).unwrap();
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::Data { generation:g,payload:options::streams::StreamPayload::User(options::event_payloads::UserPayload::BalancePositionUpdate(value)) }) if g==generation && value.upper_e == 4)
    );
    streams.close().await.unwrap();
    assert!(matches!(streams.recv().await,Some(options::StreamEvent::Retired(g)) if g==generation));
    assert!(streams.recv().await.is_none());
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn options_market_record_loss_names_the_stream_its_envelope_carried() {
    use futures_util::{SinkExt, StreamExt};
    use options::streams::StreamPayload;
    use tokio_websockets::{Message, ServerBuilder};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let (request, mut peer) = ServerBuilder::new().accept(tcp).await.unwrap();
        assert_eq!(request.uri().path(), "/public/stream");
        let trade = |price: &str| {
            json!({"stream":"btc-261030-90000-c@optionTrade","data":{"e":"trade","E":1,"T":1,"s":"BTC-261030-90000-C","t":1,"p":price,"q":"1"}})
                .to_string()
        };
        for frame in [
            "{not-json".to_owned(),
            trade("bad"),
            json!({"data":{"e":"trade","E":1,"T":1,"s":"BTC-261030-90000-C","p":"1","q":"1"}})
                .to_string(),
            json!({"stream":"btc-261030-90000-c@optionTrade"}).to_string(),
            trade("10.5"),
        ] {
            peer.send(Message::text(frame)).await.unwrap();
        }
        while let Some(message) = peer.next().await {
            if message.unwrap().is_close() {
                peer.flush().await.unwrap();
                break;
            }
        }
    });
    let stream =
        options::Stream::trade_streams(&options::Symbol::new("BTC-261030-90000-C").unwrap())
            .unwrap();
    let (mut streams, driver) =
        options::Streams::connect(config().streams_url(&url).unwrap(), &[stream])
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    let generation = streams.generation();
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::Established(g)) if g==generation)
    );
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::RecordLoss{generation:g,stream:None,error:Error::Gap("malformed JSON event")}) if g==generation)
    );
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::RecordLoss{generation:g,stream:Some(name),error:Error::MalformedEvent{kind,..}}) if g==generation && name=="btc-261030-90000-c@optionTrade" && kind=="tradeStreams")
    );
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::RecordLoss{generation:g,stream:None,error:Error::Gap("unexpected combined stream envelope")}) if g==generation)
    );
    // An envelope that names a stream but carries no `data` lost that stream's record.
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::RecordLoss{generation:g,stream:Some(name),error:Error::Gap("unexpected combined stream envelope")}) if g==generation && name=="btc-261030-90000-c@optionTrade")
    );
    assert!(
        matches!(streams.recv().await,Some(options::StreamEvent::Data{generation:g,payload:StreamPayload::Market{stream,payload:options::event_payloads::MarketPayload::TradeStreams(trade)}}) if g==generation && stream=="btc-261030-90000-c@optionTrade" && trade.p==Decimal::new(105, 1))
    );
    streams.close().await.unwrap();
    assert!(matches!(streams.recv().await,Some(options::StreamEvent::Retired(g)) if g==generation));
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn options_clients_share_admission_and_expired_orders_never_send() {
    let fixture = support::HttpFixture::new(200, "", r#"{"serverTime":1}"#, None, false).await;
    let budgets = Budgets::new(BudgetLimits::options().weight_per_minute(1)).unwrap();
    let configured = config().budgets(budgets).rest_url(&fixture.url).unwrap();
    let first = options::RestClient::new(configured.clone()).unwrap();
    let second = options::RestClient::new(configured).unwrap();
    first
        .check_server_time(
            &options::rest_requests::CheckServerTime::new(),
            support::deadline(),
        )
        .await
        .unwrap();
    assert!(matches!(
        second
            .check_server_time(
                &options::rest_requests::CheckServerTime::new(),
                support::deadline()
            )
            .await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(fixture.connections_accepted(), 1);
    let error = second
        .new_order(&order(), tokio::time::Instant::now())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::NotSent));
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}

#[test]
fn options_order_update_preserves_commission_asset_and_caller_identity() {
    let payload =
        options::event_payloads::user_payload(json!({"e":"ORDER_TRADE_UPDATE","E":1,"T":1,"o":{
            "s":"BTC-261030-90000-C","c":"caller-1","S":"SELL","q":"1","p":"2","ap":"2",
            "x":"TRADE","X":"FILLED","i":7,"l":"1","z":"1","L":"2","N":"BNB","n":"-0.01",
            "T":1,"b":"0","a":"0","rp":"0"
        }}))
        .unwrap();
    match payload {
        options::event_payloads::UserPayload::OrderTradeUpdate(v) => {
            assert_eq!(v.o.c.named().unwrap().as_str(), "caller-1");
            let commission_asset = v.o.upper_n.as_ref().unwrap().named().unwrap();
            assert_eq!(commission_asset.as_str(), "BNB");
            assert_eq!(v.o.n, Decimal::new(-1, 2));
        }
        _ => panic!("wrong event kind"),
    }
}

#[test]
fn option_block_leg_builder_refuses_missing_and_invalid_native_fields() {
    use options::rest_models::NewBlockTradeOrderLegsInputItem;
    assert!(NewBlockTradeOrderLegsInputItem::new().build().is_err());
    let leg = NewBlockTradeOrderLegsInputItem::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .quantity(Decimal::ONE)
        .price(Decimal::ONE);
    assert!(
        leg.clone()
            .side("LONG")
            .type_value("LIMIT")
            .build()
            .is_err()
    );
    assert!(
        leg.clone()
            .side("BUY")
            .type_value("MARKET")
            .build()
            .is_err()
    );
    let leg = leg.side("BUY").type_value("LIMIT");
    assert!(leg.clone().build().is_ok());
    let block = |legs| {
        options::rest_requests::NewBlockTradeOrder::new()
            .liquidity("TAKER")
            .legs(legs)
            .build()
    };
    assert!(block(vec![leg.clone()]).is_ok());
    for (legs, message) in [
        (
            vec![leg.clone(), leg.clone()],
            "documented single Options block leg",
        ),
        (
            vec![leg.clone().quantity(Decimal::ZERO)],
            "positive financial magnitude",
        ),
        (vec![leg.type_value("MARKET")], "request enum"),
        (
            vec![NewBlockTradeOrderLegsInputItem::new()],
            "required request parameter",
        ),
    ] {
        let error = block(legs).err();
        assert!(
            matches!(error, Some(Error::Validation(found)) if found == message),
            "{message}: {error:?}"
        );
    }
}

#[tokio::test]
async fn options_history_authority_is_rechecked_before_dispatch() {
    use std::sync::Arc;
    let fixture = support::HttpFixture::new(200, "", "[]", None, false).await;
    let configured = config()
        .clock(Arc::new(support::FixedClock(1_791_590_400_000)))
        .rest_url(&fixture.url)
        .unwrap();
    let client = options::RestClient::new(configured).unwrap();
    let request = options::rest_requests::AccountTradeList::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .start_time(1);
    let result = client
        .account_trade_list(&request, support::deadline())
        .await;
    assert!(matches!(result, Err(Error::Validation(_))));
    assert_eq!(fixture.connections_accepted(), 0);
    fixture.finish().await;
}

#[test]
fn options_stream_underlying_identity_is_distinct_and_case_normalized() {
    let underlying = binance_client::Symbol::new("BTCUSDT").unwrap();
    assert_eq!(
        options::Stream::option_mark_price(&underlying)
            .unwrap()
            .name(),
        "btcusdt@optionMarkPrice"
    );
    let open_interest = options::Stream::open_interest(&underlying, "221125").unwrap();
    assert_eq!(open_interest.name(), "btcusdt@optionOpenInterest@221125");
    assert_eq!(open_interest.route(), options::Route::Market);
    assert!(options::Stream::open_interest(&underlying, "").is_err());
}

/// The form in which production answers `GET /eapi/v1/exchangeInfo`, read on 2027-01-02. The page
/// puts `nakedSell` on the symbol, and the reply on the contract.
#[test]
fn options_exchange_information_reads_a_symbol_without_naked_sell() {
    let reply = json!({
        "timezone":"UTC","serverTime":1,
        "optionContracts":[{"baseAsset":"ETH","quoteAsset":"USDT","underlying":"ETHUSDT","settleAsset":"USDT","nakedSell":false}],
        "optionAssets":[{"name":"USDT"}],
        "optionSymbols":[{"expiryDate":2,"filters":[{"filterType":"PRICE_FILTER","minPrice":"0.2000","maxPrice":"30.0000","tickSize":"0.2000"},{"filterType":"LOT_SIZE","minQty":"0.01","maxQty":"2500","stepSize":"0.01"}],"symbol":"ETH-270326-5500-C","side":"CALL","strikePrice":"5500.0000","underlying":"ETHUSDT","unit":1,"liquidationFeeRate":"0.001900","minQty":"0.01","maxQty":"2500","initialMargin":"0.15000000","maintenanceMargin":"0.07500000","minInitialMargin":"0.10000000","minMaintenanceMargin":"0.05000000","priceScale":4,"quantityScale":2,"quoteAsset":"USDT","status":"TRADING","contractType":"CRYPTO_OPTIONS","underlyingType":"CRYPTO"}],
        "rateLimits":[{"rateLimitType":"REQUEST_WEIGHT","interval":"MINUTE","intervalNum":1,"limit":400},{"rateLimitType":"ORDERS","interval":"MINUTE","intervalNum":1,"limit":100},{"rateLimitType":"ORDERS","interval":"SECOND","intervalNum":10,"limit":30}]
    });
    let mut info: options::rest_models::ExchangeInformationResponse =
        serde_json::from_value(reply.clone()).unwrap();
    // What the venue left out is not taken for a refusal to sell.
    assert_eq!(info.option_symbols[0].naked_sell, None);
    assert_eq!(info.option_contracts[0].naked_sell, Some(false));
    let limits = options::budget_limits(&info).unwrap();
    assert_eq!(limits.weight_per_minute, 400);
    assert_eq!(limits.orders_per_minute, 100);
    assert_eq!(limits.orders_per_ten_seconds, 30);
    let mut as_the_page_shows = reply;
    as_the_page_shows["optionSymbols"][0]["nakedSell"] = json!(true);
    info = serde_json::from_value(as_the_page_shows).unwrap();
    assert_eq!(info.option_symbols[0].naked_sell, Some(true));
}

/// The test environment left `riskFreeInterest` out of some rows of `GET /eapi/v1/mark` on
/// 2027-01-02. One contract without it must not cost the caller every other mark price.
#[test]
fn options_mark_prices_survive_a_contract_without_a_risk_free_rate() {
    let rows: options::rest_models::OptionMarkPriceResponse = serde_json::from_value(json!([
        {"symbol":"BTC-270326-100000-C","markPrice":"1222.855","bidIV":"-1.0","askIV":"-1.0","markIV":"1.1","delta":"0.1225251","theta":"-30.30818703","gamma":"0.00000817","vega":"45.85296846","highPriceLimit":"1834.283","lowPriceLimit":"611.427","riskFreeInterest":"0.0"},
        {"symbol":"BTC-260731-62500-P","markPrice":"0","bidIV":"0","askIV":"0","markIV":"0","delta":"0","theta":"0","gamma":"0","vega":"0","highPriceLimit":"0","lowPriceLimit":"0"}
    ]))
    .unwrap();
    assert_eq!(rows[0].mark_price, Decimal::new(1_222_855, 3));
    // A stated zero and an absent rate stay apart.
    assert_eq!(rows[0].risk_free_interest, Some(Decimal::new(0, 1)));
    assert_eq!(rows[1].risk_free_interest, None);
}

/// The form in which production sends `<underlying>@optionOpenInterest@<expirationDate>`, read on
/// 2027-01-02, with an amount as long as the longest one seen.
#[test]
fn options_open_interest_keeps_every_digit_the_venue_sends() {
    let rows: Vec<options::stream_models::OpenInterestEventItem> = serde_json::from_str(
        r#"[{"e":"openInterest","E":1,"s":"BTC-270326-96000-P","o":"0.96","h":"45419.3083534848"},{"e":"openInterest","E":1,"s":"BTC-270326-58000-C","o":"39.550000000000004","h":"1871180.88060450418924711813952"}]"#,
    )
    .unwrap();
    assert_eq!(rows[1].o, Decimal::new(39_550_000_000_000_004, 15));
    assert_eq!(rows[1].h.as_str(), "1871180.88060450418924711813952");
    // Thirty digits are more than a Decimal holds, and the client does not round them away.
    assert_eq!(rows[1].h.to_decimal(), None);
    assert_eq!(
        rows[0].h.to_decimal(),
        Some(Decimal::new(454_193_083_534_848, 10))
    );
    assert_eq!(
        serde_json::to_value(&rows[1]).unwrap()["h"],
        "1871180.88060450418924711813952"
    );
}

#[test]
fn options_open_interest_reads_the_same_amount_from_rest() {
    let reply: options::rest_models::OpenInterestResponse = serde_json::from_value(json!([
        {"symbol":"BTC-270326-58000-C","sumOpenInterest":"39.55","sumOpenInterestUsd":"1871180.88060450418924711813952","timestamp":"1"}
    ]))
    .unwrap();
    assert_eq!(
        reply[0].sum_open_interest_usd.as_str(),
        "1871180.88060450418924711813952"
    );
}

/// A `WideDecimal` is only wider than a `Decimal`: it reads every form in which any other Options
/// amount may come, here the open interest in contracts beside it.
#[test]
fn a_wide_decimal_reads_every_form_of_a_decimal_and_refuses_what_is_no_number() {
    use options::rest_models::OpenInterestResponse;
    let reply = |contracts: &str, usd: &str| {
        serde_json::from_str::<OpenInterestResponse>(&format!(
            r#"[{{"symbol":"BTC-270326-58000-C","sumOpenInterest":{contracts},"sumOpenInterestUsd":{usd},"timestamp":"1"}}]"#
        ))
    };
    for number in [
        "0", "-1.5", "0.10", "+1", "1.", ".5", "0E-9", "1E+3", "1.2E-7", "1e5",
    ] {
        let text = format!("\"{number}\"");
        let row = &reply(&text, &text).unwrap()[0];
        assert_eq!(row.sum_open_interest_usd.as_str(), number);
        let read = row.sum_open_interest_usd.to_decimal();
        assert_eq!(read, Some(row.sum_open_interest), "{number}");
    }
    // A JSON number keeps its digits too, and its exponent in one spelling.
    for (number, kept) in [
        ("0", "0"),
        ("-12.50", "-12.50"),
        ("1E3", "1e+3"),
        ("1.2e-7", "1.2e-7"),
    ] {
        let row = &reply(number, number).unwrap()[0];
        assert_eq!(row.sum_open_interest_usd.as_str(), kept);
        let read = row.sum_open_interest_usd.to_decimal();
        assert_eq!(read, Some(row.sum_open_interest), "{number}");
    }
    for wide in [
        "\"123456789012345678901234567890.1\"",
        "123456789012345678901234567890.1",
        "\"1E-40\"",
    ] {
        assert!(reply(wide, "0").is_err(), "{wide}");
        let row = &reply("0", wide).unwrap()[0];
        assert_eq!(row.sum_open_interest_usd.as_str(), wide.trim_matches('"'));
        assert_eq!(row.sum_open_interest_usd.to_decimal(), None, "{wide}");
    }
    for other in [
        json!(""),
        json!("-"),
        json!("."),
        json!("1.2.3"),
        json!("--1"),
        json!("1e"),
        json!("e5"),
        json!("1e5.0"),
        json!("1e+-5"),
        json!("NaN"),
        json!(" 1"),
        json!("\u{661}"),
        json!(true),
        json!([1]),
        json!(null),
    ] {
        let other = other.to_string();
        assert!(reply(&other, "0").is_err(), "{other}");
        assert!(reply("0", &other).is_err(), "{other}");
    }
}

#[test]
fn options_new_contract_units_are_financial_and_metadata_identity_is_required() {
    let value = json!({"e":"optionSymbol","E":1,"s":"BTC-261225-50000-C",
        "ps":"BTCUSDT","qa":"USDT","sp":"50000","u":1});
    let record: options::stream_models::NewSymbolInfoEvent =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(record.u, Decimal::ONE);
    assert_eq!(record.qa.as_str(), "USDT");
    assert_eq!(record.ps.as_str(), "BTCUSDT");
    let mut absent = value.clone();
    absent.as_object_mut().unwrap().remove("qa");
    assert!(serde_json::from_value::<options::stream_models::NewSymbolInfoEvent>(absent).is_err());
    let mut malformed = value;
    malformed["u"] = json!("0.00000000000000000000000000001");
    assert!(
        serde_json::from_value::<options::stream_models::NewSymbolInfoEvent>(malformed).is_err()
    );
}

#[test]
fn options_native_order_ids_keep_numeric_and_string_wire_forms_without_float() {
    let numeric: options::OrderId = serde_json::from_value(json!(7)).unwrap();
    let text: options::OrderId = serde_json::from_value(json!("4611875134427365000")).unwrap();
    assert_eq!(numeric.value(), 7);
    assert_eq!(text.value(), 4_611_875_134_427_365_000);
    assert_eq!(serde_json::to_value(numeric).unwrap(), json!(7));
    assert!(
        options::rest_requests::CancelMultipleOptionOrders::new()
            .symbol(options::Symbol::new("BTC-261225-50000-C").unwrap())
            .order_ids(vec![text.clone()])
            .build()
            .is_ok()
    );
    assert_eq!(
        serde_json::to_value(text).unwrap(),
        json!("4611875134427365000")
    );
    for value in [0, -1, i64::MIN] {
        let native = options::OrderId::new(value);
        assert_eq!(native.value(), value);
        assert!(
            options::rest_requests::QuerySingleOrder::new()
                .symbol(options::Symbol::new("BTC-261225-50000-C").unwrap())
                .order_id(native)
                .build()
                .is_ok()
        );
        let text = value.to_string();
        let native = options::OrderId::from_text(text.clone()).unwrap();
        assert_eq!(native.value(), value);
        assert_eq!(serde_json::to_value(native).unwrap(), json!(text));
    }
    assert!(serde_json::from_value::<options::OrderId>(json!("9223372036854775808")).is_err());
    assert!(serde_json::from_value::<options::OrderId>(json!("1e3")).is_err());
    assert!(options::BlockOrderMatchingKey::new("").is_err());
}

#[test]
fn options_batch_cancel_requires_one_native_identity_list() {
    let request = options::rest_requests::CancelMultipleOptionOrders::new()
        .symbol(options::Symbol::new("BTC-261225-50000-C").unwrap());
    let numeric = options::OrderId::new(7);
    let caller = options::ClientOrderId::new("owned-order-7").unwrap();
    assert!(request.clone().build().is_err());
    assert!(
        request
            .clone()
            .order_ids(vec![numeric.clone()])
            .build()
            .is_ok()
    );
    assert!(
        request
            .clone()
            .client_order_ids(vec![caller.clone()])
            .build()
            .is_ok()
    );
    assert!(request.clone().order_ids(Vec::new()).build().is_err());
    assert!(
        request
            .clone()
            .client_order_ids(Vec::new())
            .build()
            .is_err()
    );
    assert!(
        request
            .order_ids(vec![numeric])
            .client_order_ids(vec![caller])
            .build()
            .is_err()
    );
}

#[test]
fn options_filters_dispatch_known_types_and_keep_unknown_future_semantics() {
    use options::rest_models::ExchangeInformationResponseOptionSymbolsItemFiltersItem as Filter;
    let filter: Filter = serde_json::from_value(
        json!({"filterType":"FUTURE_OPTION_FILTER","unmodelled":"preserved"}),
    )
    .unwrap();
    assert!(matches!(filter, Filter::Unknown(_)));
    assert!(
        serde_json::from_value::<Filter>(json!({"filterType":"PRICE_FILTER","minPrice":"invalid"}))
            .is_err()
    );
    assert!(serde_json::from_value::<Filter>(json!({"minPrice":"1","maxPrice":"2","tickSize":"1","minQty":"1","maxQty":"2","stepSize":"1"})).is_err());
}

#[test]
fn options_bill_names_the_contract_only_when_the_venue_does() {
    let bills: options::rest_models::AccountFundingFlowResponse = serde_json::from_value(json!([
        {"id":1,"asset":"USDT","amount":"-0.552","type":"FEE","symbol":"BTC-261030-90000-C","createDate":1_676_621_042_489_i64},
        {"id":2,"asset":"USDT","amount":"3","type":"TRANSFER","createDate":1_676_621_042_490_i64}
    ]))
    .unwrap();
    assert_eq!(
        bills[0].symbol.as_ref().unwrap().as_str(),
        "BTC-261030-90000-C"
    );
    assert_eq!(bills[1].symbol, None);
}

#[test]
fn private_stream_envelopes_preserve_future_evidence_and_reject_missing_kinds() {
    let body = json!({"e":"FUTURE_EVENT","account":{"assets":["USDT","BTC"]},"extra":null});
    let payload = options::event_payloads::user_payload(json!({
        "stream":"private-evidence",
        "data":body
    }))
    .unwrap();
    match payload {
        options::event_payloads::UserPayload::Unknown(message) => {
            assert_eq!(message.as_value(), &body);
        }
        other => panic!("unexpected event {other:?}"),
    }
    assert!(matches!(
        options::event_payloads::user_payload(json!({"stream":"private-evidence"})),
        Err(binance_client::Error::Gap(
            "Options private stream envelope"
        ))
    ));
    for data in [json!(null), json!([]), json!({"e":17})] {
        assert!(matches!(
            options::event_payloads::user_payload(json!({"stream":"private-evidence","data":data})),
            Err(binance_client::Error::Gap("Options user event kind"))
        ));
    }
}
