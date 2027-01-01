// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Local product signing, failure, and shared quota contracts.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(
    dead_code,
    reason = "fixture helpers are shared across integration suites"
)]
mod support;
use binance_client::WeightPools;
use binance_client::{
    BudgetLimits, Budgets, ClientOrderId, Credentials, Decimal, Error, Outcome, Symbol, coinm,
    spot, usdm,
};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

fn spot_config() -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}
fn spot_order() -> spot::rest_requests::NewOrder {
    spot::rest_requests::NewOrder::new()
        .symbol(Symbol::new("这是测试币456").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quote_order_qty(Decimal::new(123_456_789, 8))
        .new_client_order_id(spot::ClientOrderId::new("caller &/订单").unwrap())
        .recv_window(Decimal::new(6_000_346, 3))
}

#[tokio::test]
async fn spot_signs_percent_encoded_unicode_and_exact_quote_spend() {
    let mut f = HttpFixture::new(
        200,
        "",
        r#"{"orderId":9,"clientOrderId":"caller &/订单"}"#,
        None,
        false,
    )
    .await;
    let client = spot::RestClient::new(spot_config().rest_url(&f.url).unwrap()).unwrap();
    let result = client.new_order(&spot_order(), deadline()).await.unwrap();
    assert_eq!(result.data.client_order_id.as_str(), "caller &/订单");
    let wire = f.requests.recv().await.unwrap();
    assert!(wire.starts_with("POST /api/v3/order HTTP/1.1"));
    let (payload, signature) = wire
        .split("\r\n\r\n")
        .nth(1)
        .unwrap()
        .rsplit_once("&signature=")
        .unwrap();
    assert!(payload.contains("quoteOrderQty=1.23456789"));
    assert!(payload.contains("recvWindow=6000.346"));
    assert!(payload.contains("newClientOrderId=caller+%26%2F%E8%AE%A2%E5%8D%95"));
    assert!(!payload.contains("quantity="));
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, b"synthetic-secret");
    let expected = aws_lc_rs::hmac::sign(&key, payload.as_bytes())
        .as_ref()
        .iter()
        .fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            write!(s, "{b:02x}").unwrap();
            s
        });
    assert_eq!(signature, expected);
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn spot_5xx_cannot_borrow_futures_definitive_rejection() {
    let f = HttpFixture::new(503, "", r#"{"msg":"Service Unavailable."}"#, None, false).await;
    let c = spot::RestClient::new(spot_config().rest_url(&f.url).unwrap()).unwrap();
    let error = c.new_order(&spot_order(), deadline()).await.unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    let Error::Venue(evidence) = error else {
        panic!("missing venue evidence")
    };
    assert_eq!(
        evidence.client_order_ids["newClientOrderId"],
        "caller &/订单"
    );
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn spot_truncated_mutation_preserves_rate_evidence_without_retry() {
    let f = HttpFixture::new(
        200,
        "X-MBX-USED-WEIGHT-1M: 99\r\nRetry-After: 2\r\n",
        "{",
        Some(100),
        false,
    )
    .await;
    let c = spot::RestClient::new(spot_config().rest_url(&f.url).unwrap()).unwrap();
    let error = c.new_order(&spot_order(), deadline()).await.unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    let Error::Transport {
        meta: Some(meta),
        client_order_ids,
        ..
    } = error
    else {
        panic!("missing metadata")
    };
    assert_eq!(client_order_ids["newClientOrderId"], "caller &/订单");
    assert_eq!(meta.rates.counters["x-mbx-used-weight-1m"], 99);
    assert!(matches!(
        c.new_order(&spot_order(), deadline()).await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn futures_products_share_one_explicit_ip_owner() {
    let f = HttpFixture::new(200, "", r#"{"serverTime":1700000001000}"#, None, false).await;
    let budgets = Budgets::new(BudgetLimits::coinm().weight_per_minute(2)).unwrap();
    let um = usdm::RestClient::new(
        support::config()
            .rest_url(&f.url)
            .unwrap()
            .budgets(budgets.clone()),
    )
    .unwrap();
    let cm = coinm::RestClient::new(
        coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&f.url)
            .unwrap()
            .clock(Arc::new(FixedClock(1_700_000_001_000)))
            .budgets(budgets),
    )
    .unwrap();
    um.check_server_time(&usdm::rest_requests::CheckServerTime::new(), deadline())
        .await
        .unwrap();
    cm.check_server_time(&coinm::rest_requests::CheckServerTime::new(), deadline())
        .await
        .unwrap();
    assert!(matches!(
        cm.clone()
            .check_server_time(&coinm::rest_requests::CheckServerTime::new(), deadline())
            .await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(f.connections_accepted(), 2);
    f.finish().await;
}

#[tokio::test]
async fn spot_public_metadata_requires_no_credentials_and_is_expired_before_send() {
    let mut f = HttpFixture::new(200, "", r#"{"serverTime":1}"#, None, false).await;
    let c = spot::RestClient::new(
        spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
            .unwrap()
            .rest_url(&f.url)
            .unwrap(),
    )
    .unwrap();
    c.time(&spot::rest_requests::Time::new(), deadline())
        .await
        .unwrap();
    assert!(
        f.requests
            .recv()
            .await
            .unwrap()
            .starts_with("GET /api/v3/time?")
    );
    assert!(matches!(
        c.time(
            &spot::rest_requests::Time::new(),
            tokio::time::Instant::now()
        )
        .await,
        Err(Error::Expired(_))
    ));
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn spot_success_refunds_weight_but_rejection_and_venue_counters_do_not() {
    for (status, body, headers, accepts_second) in [
        (
            200,
            r#"{"orderId":9,"clientOrderId":"caller &/订单"}"#,
            "",
            true,
        ),
        (400, r#"{"code":-2010,"msg":"rejected"}"#, "", false),
        (
            200,
            r#"{"orderId":9,"clientOrderId":"caller &/订单"}"#,
            "X-MBX-USED-WEIGHT-1M: 1\r\n",
            false,
        ),
    ] {
        let f = HttpFixture::new(status, headers, body, None, false).await;
        let budgets = Budgets::new(BudgetLimits::spot().weight_per_minute(1)).unwrap();
        let c = spot::RestClient::new(spot_config().rest_url(&f.url).unwrap().budgets(budgets))
            .unwrap();
        let _ = c.new_order(&spot_order(), deadline()).await;
        let second = c.new_order(&spot_order(), deadline()).await;
        assert_eq!(second.is_ok(), accepts_second);
        if !accepts_second {
            assert!(matches!(second, Err(Error::Admission { .. })));
        }
        assert_eq!(f.connections_accepted(), if accepts_second { 2 } else { 1 });
        f.finish().await;
    }
}

#[tokio::test]
async fn coinm_algo_history_validates_and_sends_a_signed_symbol_scoped_read() {
    use coinm::rest_requests::QueryAllAlgoOrders;

    let mut f = HttpFixture::new(
        200,
        "",
        r#"[{"algoId":42,"algoStatus":"CANCELED","triggerPrice":"750.000","icebergQuantity":"null"}]"#,
        None,
        false,
    )
    .await;
    let config = coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .rest_url(&f.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
    let client = coinm::RestClient::new(config).unwrap();
    let symbol = Symbol::new("BTCUSD_PERP").unwrap();
    let missing_symbol = QueryAllAlgoOrders::new();
    let excessive_limit = QueryAllAlgoOrders::new().symbol(symbol.clone()).limit(1001);
    for invalid in [missing_symbol, excessive_limit] {
        assert!(matches!(invalid.weight(), Err(Error::Validation(_))));
        assert!(matches!(
            client.query_all_algo_orders(&invalid, deadline()).await,
            Err(Error::Validation(_))
        ));
    }
    assert_eq!(f.connections_accepted(), 0);

    let request = QueryAllAlgoOrders::new()
        .symbol(symbol)
        .algo_id(42)
        .start_time(1_699_999_998_000)
        .end_time(1_700_000_000_000)
        .limit(1000)
        .recv_window(5000)
        .build()
        .unwrap();
    assert_eq!(request.weight().unwrap(), 5);
    let response = client
        .query_all_algo_orders(&request, deadline())
        .await
        .unwrap();
    let row = &response.data[0];
    assert_eq!(row.algo_id, 42);
    assert_eq!(row.algo_status, Some(coinm::enums::AlgoStatus::Canceled));
    assert_eq!(row.trigger_price, Some(Decimal::from(750)));
    assert_eq!(row.iceberg_quantity, None);

    let wire = f.requests.recv().await.unwrap();
    let query = wire
        .lines()
        .next()
        .unwrap()
        .strip_prefix("GET /dapi/v1/allAlgoOrders?")
        .unwrap()
        .strip_suffix(" HTTP/1.1")
        .unwrap();
    let (payload, signature) = query.rsplit_once("&signature=").unwrap();
    let params: std::collections::BTreeMap<_, _> =
        url::form_urlencoded::parse(payload.as_bytes()).collect();
    assert_eq!(params["symbol"], "BTCUSD_PERP");
    assert_eq!(params["algoId"], "42");
    assert_eq!(params["startTime"], "1699999998000");
    assert_eq!(params["endTime"], "1700000000000");
    assert_eq!(params["limit"], "1000");
    assert_eq!(params["recvWindow"], "5000");
    assert_eq!(params["timestamp"], "1700000001000");
    assert_eq!(signature.len(), 64);
    assert!(
        wire.lines()
            .any(|line| line.eq_ignore_ascii_case("x-mbx-apikey: synthetic-api-key"))
    );
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn coinm_algo_query_needs_an_identity_and_sends_one_signed_read() {
    use coinm::rest_requests::QueryAlgoOrder;

    // A triggered order: only then does the page say `actualType` and `actualQty` arrive.
    let mut f = HttpFixture::new(
        200,
        "",
        r#"{"algoId":42,"clientAlgoId":"synthetic-algo","algoStatus":"FINISHED","actualOrderId":"77","actualType":"LIMIT","actualQty":"0.01","tpOrderType":""}"#,
        None,
        false,
    )
    .await;
    let config = coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .rest_url(&f.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
    let client = coinm::RestClient::new(config).unwrap();
    let unnamed = QueryAlgoOrder::new();
    assert!(matches!(unnamed.weight(), Err(Error::Validation(_))));
    assert!(matches!(
        client.query_algo_order(&unnamed, deadline()).await,
        Err(Error::Validation(_))
    ));
    assert_eq!(f.connections_accepted(), 0);

    let request = QueryAlgoOrder::new()
        .client_algo_id(ClientOrderId::new("synthetic-algo").unwrap())
        .build()
        .unwrap();
    assert_eq!(request.weight().unwrap(), 1);
    let order = client
        .query_algo_order(&request, deadline())
        .await
        .unwrap()
        .data;
    assert_eq!(order.algo_id, 42);
    assert_eq!(order.algo_status, Some(coinm::enums::AlgoStatus::Finished));
    assert_eq!(order.actual_order_id.as_deref(), Some("77"));
    assert_eq!(order.actual_type, Some(coinm::enums::OrderType::Limit));
    assert_eq!(order.actual_qty, Some(Decimal::new(1, 2)));

    let wire = f.requests.recv().await.unwrap();
    let query = wire
        .strip_prefix("GET /dapi/v1/algoOrder?")
        .and_then(|rest| rest.split_once(" HTTP/1.1"))
        .unwrap()
        .0;
    let (payload, signature) = query.rsplit_once("&signature=").unwrap();
    let params: std::collections::BTreeMap<_, _> =
        url::form_urlencoded::parse(payload.as_bytes()).collect();
    assert_eq!(params["clientAlgoId"], "synthetic-algo");
    assert_eq!(params["timestamp"], "1700000001000");
    assert_eq!(signature.len(), 64);
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn coinm_successful_price_match_mode_decodes_without_replaying_mutation() {
    let f = HttpFixture::new(
        200,
        "X-MBX-ORDER-COUNT-1M: 1\r\n",
        r#"{"orderId":7,"clientOrderId":"synthetic-order","status":"NEW","priceMatch":"NONE","executedQty":"0"}"#,
        None,
        false,
    )
    .await;
    let config = coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .rest_url(&f.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
    let client = coinm::RestClient::new(config).unwrap();
    let response = client
        .new_order(
            &coinm::rest_requests::NewOrder::new()
                .symbol(Symbol::new("BTCUSD_PERP").unwrap())
                .side("BUY")
                .type_value("LIMIT")
                .time_in_force("GTX")
                .quantity(Decimal::ONE)
                .price(Decimal::from(100))
                .new_client_order_id(
                    binance_client::ClientOrderId::new("synthetic-order").unwrap(),
                ),
            deadline(),
        )
        .await
        .unwrap();
    assert_eq!(response.data.client_order_id.as_str(), "synthetic-order");
    assert_eq!(
        response
            .data
            .price_match
            .as_ref()
            .map(binance_client::coinm::enums::PriceMatch::as_str),
        Some("NONE")
    );
    assert_eq!(response.meta.rates.counters["x-mbx-order-count-1m"], 1);
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}

#[tokio::test]
async fn validation_only_order_decodes_zeroed_demo_placeholders_without_fabricating_evidence() {
    let f = HttpFixture::new(
        200,
        "X-MBX-ORDER-COUNT-10S: 1\r\nX-MBX-ORDER-COUNT-1M: 1\r\n",
        r#"{"orderId":0,"clientOrderId":"","symbol":"","price":"","origQty":"","executedQty":"","stopPrice":""}"#,
        None,
        false,
    )
    .await;
    let client = usdm::RestClient::new(support::config().rest_url(&f.url).unwrap()).unwrap();
    let response = client
        .test_order(
            &usdm::rest_requests::TestOrder::new()
                .symbol(Symbol::new("BTCUSDT").unwrap())
                .side("BUY")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .new_client_order_id(
                    binance_client::ClientOrderId::new("synthetic-validation").unwrap(),
                ),
            deadline(),
        )
        .await
        .expect("the zeroed acknowledgment decodes as validated evidence");
    assert_eq!(response.data.order_id, Some(0));
    // Nothing the venue did not echo becomes a fabricated value.
    assert_eq!(response.data.price, None);
    assert_eq!(response.data.executed_qty, None);
    assert_eq!(response.data.stop_price, None);
    assert_eq!(response.data.symbol.as_deref(), Some(""));
    assert_eq!(response.meta.status, 200);
    assert_eq!(response.meta.rates.counters["x-mbx-order-count-10s"], 1);
    assert_eq!(
        response.meta.client_order_ids["newClientOrderId"],
        "synthetic-validation"
    );
    assert_eq!(f.connections_accepted(), 1);
    f.finish().await;
}
