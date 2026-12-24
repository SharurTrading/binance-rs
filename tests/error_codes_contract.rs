// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A venue refusal is classified from the error-code page pinned for its own product.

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

use binance_client::{
    ClientOrderId, Credentials, Decimal, Error, Outcome, RequestId, Symbol, WeightPools, coinm,
    spot, usdm, usdm::wire::BatchResult,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};
use support::{FixedClock, HttpFixture, config, deadline};
use tokio::net::{TcpListener, TcpStream};
use tokio_websockets::{Limits, Message, ServerBuilder, WebSocketStream};

const USDM_PAGE: &str = include_str!("../schema/usdm-error-codes.json");
const COINM_PAGE: &str = include_str!("../schema/coinm-error-codes.json");
const SPOT_PAGE: &str = include_str!("../schema/spot-error-codes.json");

const MARGIN_INSUFFICIENT: &str = r#"{"code":-2019,"msg":"Margin is insufficient."}"#;
const MIN_NOTIONAL: &str = r#"{"code":-4164,"msg":"Order's notional must be no smaller than 5.0 (unless you choose reduce only)"}"#;
/// A code none of the three pages documents.
const UNLISTED: i64 = -999_999;

#[derive(Clone, Copy, Debug)]
enum Product {
    Usdm,
    Coinm,
    Spot,
}

fn usdm_order(id: &str) -> usdm::rest_requests::NewOrder {
    usdm::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new(id).unwrap())
}

fn coinm_order(id: &str) -> coinm::rest_requests::NewOrder {
    coinm::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new(id).unwrap())
}

fn spot_order() -> spot::rest_requests::NewOrder {
    spot::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quote_order_qty(Decimal::ONE)
        .new_client_order_id(spot::ClientOrderId::new("page-spot").unwrap())
}

fn coinm_config() -> coinm::Config {
    coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn spot_config() -> spot::Config {
    spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn refusal(code: i64) -> String {
    json!({"code": code, "msg": "synthetic refusal"}).to_string()
}

/// The failure one order placement on `product` receives for a venue answer.
async fn placement(product: Product, status: u16, body: &str) -> Error {
    let fixture = HttpFixture::new(status, "", body, None, false).await;
    let error = match product {
        Product::Usdm => {
            let client = usdm::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
            client
                .new_order(&usdm_order("page-usdm"), deadline())
                .await
                .unwrap_err()
        }
        Product::Coinm => {
            let client =
                coinm::RestClient::new(coinm_config().rest_url(&fixture.url).unwrap()).unwrap();
            client
                .new_order(&coinm_order("page-coinm"), deadline())
                .await
                .unwrap_err()
        }
        Product::Spot => {
            let client =
                spot::RestClient::new(spot_config().rest_url(&fixture.url).unwrap()).unwrap();
            client
                .new_order(&spot_order(), deadline())
                .await
                .unwrap_err()
        }
    };
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    error
}

/// The venue failure one placement receives for `body`, with the code it carried.
async fn venue_failure(product: Product, status: u16, body: &str) -> (Option<i64>, Outcome) {
    let error = placement(product, status, body).await;
    let Error::Venue(failure) = error else {
        panic!("{product:?} at {status}: missing venue failure: {error:?}")
    };
    (failure.code, failure.outcome)
}

fn page(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn definitive_codes(page: &Value) -> Vec<i64> {
    serde_json::from_value(page["definitive"].clone()).unwrap()
}

fn never_definitive_codes(page: &Value) -> Vec<i64> {
    page["never_definitive"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["code"].as_i64().unwrap())
        .collect()
}

/// Statuses under which no answer is a refusal, whatever code it carries.
fn never_refusal_statuses(page: &Value) -> Vec<u16> {
    page["never_refusal_status"]
        .as_object()
        .unwrap()
        .keys()
        .map(|status| status.parse().unwrap())
        .collect()
}

async fn assert_classification_follows(page: &Value, product: Product) {
    let definitive = definitive_codes(page);
    let never = never_definitive_codes(page);
    let mut documented = definitive.clone();
    documented.extend(&never);
    let distinct: BTreeSet<i64> = documented.iter().copied().collect();
    assert_eq!(
        documented.len(),
        distinct.len(),
        "{product:?}: a code sits in both sets"
    );
    assert_eq!(
        distinct.len(),
        usize::try_from(page["page_code_count"].as_u64().unwrap()).unwrap(),
        "{product:?}: the two sets do not cover the page"
    );
    for code in &definitive {
        assert_eq!(
            venue_failure(product, 400, &refusal(*code)).await,
            (Some(*code), Outcome::Rejected),
            "{product:?} {code} at 400"
        );
        assert_eq!(
            venue_failure(product, 503, &refusal(*code)).await.1,
            Outcome::Unknown,
            "{product:?} {code} at 503"
        );
        for status in never_refusal_statuses(page) {
            assert_eq!(
                venue_failure(product, status, &refusal(*code)).await.1,
                Outcome::Unknown,
                "{product:?} {code} at {status}"
            );
        }
    }
    for code in &never {
        assert_eq!(
            venue_failure(product, 400, &refusal(*code)).await,
            (Some(*code), Outcome::Unknown),
            "{product:?} {code} at 400"
        );
    }
    assert_eq!(
        venue_failure(product, 400, &refusal(UNLISTED)).await,
        (Some(UNLISTED), Outcome::Unknown),
        "{product:?}: a code the page does not document"
    );
}

#[tokio::test]
async fn documented_margin_and_notional_refusals_are_rejected_on_usdm_over_rest() {
    for (code, body) in [(-2019, MARGIN_INSUFFICIENT), (-4164, MIN_NOTIONAL)] {
        assert_eq!(
            venue_failure(Product::Usdm, 400, body).await,
            (Some(code), Outcome::Rejected),
            "{body}"
        );
    }
}

#[tokio::test]
async fn usdm_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(USDM_PAGE), Product::Usdm).await;
}

#[tokio::test]
async fn coinm_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(COINM_PAGE), Product::Coinm).await;
}

/// The answer COIN-M Demo gave a post-only order on 2026-12-24. Its page leaves the code out.
#[tokio::test]
async fn a_post_only_order_that_would_take_is_refused_on_coinm() {
    let answer = r#"{"code":-5022,"msg":"Due to the order could not be executed as maker, the Post Only order will be rejected. The order will not be recorded in the order history"}"#;
    assert_eq!(
        venue_failure(Product::Coinm, 400, answer).await,
        (Some(-5022), Outcome::Rejected)
    );
}

#[tokio::test]
async fn spot_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(SPOT_PAGE), Product::Spot).await;
    // The page names -1010 only in the heading of its matching-engine error
    // section, with no disposition, so a heading alone must never make the
    // code a refusal.
    assert_eq!(
        venue_failure(Product::Spot, 400, &refusal(-1010)).await,
        (Some(-1010), Outcome::Unknown),
        "Spot -1010 at 400"
    );
}

#[tokio::test]
async fn a_documented_refusal_stays_within_its_own_product() {
    // The minimum notional is -4164 on the USD-M page and -4178 on the COIN-M page.
    for (product, documented, undocumented) in [
        (Product::Usdm, -4164, -4178),
        (Product::Coinm, -4178, -4164),
    ] {
        assert_eq!(
            venue_failure(product, 400, &refusal(documented)).await.1,
            Outcome::Rejected,
            "{product:?} {documented}"
        );
        assert_eq!(
            venue_failure(product, 400, &refusal(undocumented)).await.1,
            Outcome::Unknown,
            "{product:?} {undocumented} is not on this product's page"
        );
    }
}

#[tokio::test]
async fn spot_partial_cancel_replace_code_is_a_futures_refusal_only() {
    // Spot documents -2021 as a cancel-replace that partially succeeded.
    let fixture = HttpFixture::new(
        409,
        "",
        r#"{"code":-2021,"msg":"Order cancel-replace partially failed"}"#,
        None,
        false,
    )
    .await;
    let client = spot::RestClient::new(spot_config().rest_url(&fixture.url).unwrap()).unwrap();
    let error = client
        .order_cancel_replace(&cancel_replace(), deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown), "{error:?}");
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    assert_eq!(
        venue_failure(Product::Spot, 400, &refusal(-2021)).await.1,
        Outcome::Unknown
    );
    for product in [Product::Usdm, Product::Coinm] {
        assert_eq!(
            venue_failure(product, 400, &refusal(-2021)).await.1,
            Outcome::Rejected,
            "{product:?} -2021"
        );
    }
}

fn cancel_replace() -> spot::rest_requests::OrderCancelReplace {
    spot::rest_requests::OrderCancelReplace::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .time_in_force("GTC")
        .quantity(Decimal::ONE)
        .price(Decimal::from(10))
        .cancel_replace_mode("ALLOW_FAILURE")
        .cancel_orig_client_order_id(spot::ClientOrderId::new("old").unwrap())
        .cancel_new_client_order_id(spot::ClientOrderId::new("cancel").unwrap())
        .new_client_order_id(spot::ClientOrderId::new("new").unwrap())
}

#[tokio::test]
async fn a_batch_member_classifies_from_the_codes_both_futures_pages_document() {
    // A batch member's failure carries no product, so a code one page documents
    // alone (-4164 on USD-M, -4178 on COIN-M) leaves it unknown; -2019 is on both.
    let body = format!(
        "[{MARGIN_INSUFFICIENT},{},{},{}]",
        json!({"code": -4164, "msg": "synthetic"}),
        json!({"code": -4178, "msg": "synthetic"}),
        json!({"code": -1000, "msg": "synthetic"})
    );
    let usdm_fixture = HttpFixture::new(200, "", &body, None, false).await;
    let usdm_client = usdm::RestClient::new(config().rest_url(&usdm_fixture.url).unwrap()).unwrap();
    let usdm_reply = usdm_client
        .place_multiple_orders(
            &usdm::rest_requests::PlaceMultipleOrders::new()
                .batch_orders((0..4).map(usdm_batch_member).collect()),
            deadline(),
        )
        .await
        .unwrap();
    assert_member_outcomes(&usdm_reply.data);
    assert_eq!(usdm_fixture.connections_accepted(), 1);
    usdm_fixture.finish().await;

    let coinm_fixture = HttpFixture::new(200, "", &body, None, false).await;
    let coinm_client =
        coinm::RestClient::new(coinm_config().rest_url(&coinm_fixture.url).unwrap()).unwrap();
    let coinm_reply = coinm_client
        .place_multiple_orders(
            &coinm::rest_requests::PlaceMultipleOrders::new()
                .batch_orders((0..4).map(coinm_batch_member).collect()),
            deadline(),
        )
        .await
        .unwrap();
    assert_member_outcomes(&coinm_reply.data);
    assert_eq!(coinm_fixture.connections_accepted(), 1);
    coinm_fixture.finish().await;
}

/// The four served members, in order: `-2019`, `-4164`, `-4178`, `-1000`.
fn assert_member_outcomes<T>(members: &[BatchResult<T>]) {
    assert_eq!(members.len(), 4);
    for (member, expected) in members.iter().zip([
        Outcome::Rejected,
        Outcome::Unknown,
        Outcome::Unknown,
        Outcome::Unknown,
    ]) {
        let BatchResult::Failure(failure) = member else {
            panic!("every served member of the batch is a failure")
        };
        assert_eq!(failure.outcome(), expected, "{failure:?}");
    }
}

fn usdm_batch_member(i: usize) -> usdm::rest_models::PlaceMultipleOrdersBatchOrdersInputItem {
    usdm::rest_models::PlaceMultipleOrdersBatchOrdersInputItem::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new(format!("page-batch-{i}")).unwrap())
}

fn coinm_batch_member(i: usize) -> coinm::rest_models::PlaceMultipleOrdersBatchOrdersInputItem {
    coinm::rest_models::PlaceMultipleOrdersBatchOrdersInputItem::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new(format!("page-batch-{i}")).unwrap())
}

async fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}

async fn accept(listener: TcpListener) -> WebSocketStream<TcpStream> {
    let (stream, _) = listener.accept().await.unwrap();
    ServerBuilder::new()
        .limits(Limits::unlimited())
        .accept(stream)
        .await
        .unwrap()
        .1
}

async fn next_json(ws: &mut WebSocketStream<TcpStream>) -> Value {
    let message = ws.next().await.unwrap().unwrap();
    assert!(message.is_text());
    serde_json::from_slice(message.as_payload()).unwrap()
}

async fn finish_server(mut ws: WebSocketStream<TcpStream>) {
    while let Some(message) = ws.next().await {
        if message.unwrap().is_close() {
            ws.flush().await.unwrap();
            break;
        }
    }
}

#[tokio::test]
async fn documented_margin_and_notional_refusals_are_rejected_on_usdm_over_websocket() {
    let (listener, url) = listener().await;
    let server = tokio::spawn(async move {
        let mut ws = accept(listener).await;
        for error in [
            json!({"code": -2019, "msg": "Margin is insufficient."}),
            json!({
                "code": -4164,
                "msg": "Order's notional must be no smaller than 5.0 (unless you choose reduce only)"
            }),
        ] {
            let frame = next_json(&mut ws).await;
            ws.send(Message::text(
                json!({"id": frame["id"], "status": 400, "error": error}).to_string(),
            ))
            .await
            .unwrap();
        }
        finish_server(ws).await;
    });
    let (client, mut events, driver) =
        usdm::WsClient::connect(config().websocket_url(&url).unwrap())
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    events.recv().await.unwrap();
    for (id, code) in [("page-margin", -2019), ("page-notional", -4164)] {
        let error = client
            .new_order(
                &usdm::ws_requests::NewOrder::new()
                    .symbol(Symbol::new("BTCUSDT").unwrap())
                    .side("BUY")
                    .type_value("MARKET")
                    .quantity(Decimal::ONE)
                    .new_client_order_id(ClientOrderId::new(id).unwrap()),
                RequestId::new(id).unwrap(),
                deadline(),
            )
            .await
            .unwrap_err();
        let Error::Venue(failure) = error else {
            panic!("missing venue failure")
        };
        assert_eq!(failure.code, Some(code));
        assert_eq!(failure.status, 400);
        assert_eq!(failure.outcome, Outcome::Rejected, "{code}");
    }
    client.close().await.unwrap();
    assert!(matches!(
        events.recv().await,
        Some(usdm::ApiEvent::Retired(_))
    ));
    assert!(events.recv().await.is_none());
    driver.await.unwrap().unwrap();
    server.await.unwrap();
}
