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
    Asset, Budgets, ClientOrderId, Credentials, Decimal, Error, Outcome, RequestId, Symbol,
    WeightPools,
    advanced_trading::{
        algo, config::Config as AdvancedConfig, config::Product as AdvancedProduct,
        portfolio_margin, portfolio_margin_pro, stocks,
    },
    coinm, convert, margin, options, spot, sub_account, usdm,
    usdm::wire::BatchResult,
    wallet,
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
const MARGIN_PAGE: &str = include_str!("../schema/margin-error-codes.json");
const OPTIONS_PAGE: &str = include_str!("../schema/options-error-codes.json");
const WALLET_PAGE: &str = include_str!("../schema/wallet-error-codes.json");
const CONVERT_PAGE: &str = include_str!("../schema/convert-error-codes.json");
const SUB_ACCOUNT_PAGE: &str = include_str!("../schema/sub-account-error-codes.json");
const ALGO_PAGE: &str = include_str!("../schema/algo-error-codes.json");
const ALPHA_PAGE: &str = include_str!("../schema/alpha-error-codes.json");
const COPY_TRADING_PAGE: &str = include_str!("../schema/copy-trading-error-codes.json");
const PORTFOLIO_MARGIN_PAGE: &str = include_str!("../schema/portfolio-margin-error-codes.json");
const PORTFOLIO_MARGIN_PRO_PAGE: &str =
    include_str!("../schema/portfolio-margin-pro-error-codes.json");
const STOCKS_PAGE: &str = include_str!("../schema/stocks-error-codes.json");
/// Every product with an official error-code page.
const PAGES: [&str; 14] = [
    USDM_PAGE,
    COINM_PAGE,
    SPOT_PAGE,
    MARGIN_PAGE,
    OPTIONS_PAGE,
    WALLET_PAGE,
    CONVERT_PAGE,
    SUB_ACCOUNT_PAGE,
    ALGO_PAGE,
    ALPHA_PAGE,
    COPY_TRADING_PAGE,
    PORTFOLIO_MARGIN_PAGE,
    PORTFOLIO_MARGIN_PRO_PAGE,
    STOCKS_PAGE,
];

const MARGIN_INSUFFICIENT: &str = r#"{"code":-2019,"msg":"Margin is insufficient."}"#;
const MIN_NOTIONAL: &str = r#"{"code":-4164,"msg":"Order's notional must be no smaller than 5.0 (unless you choose reduce only)"}"#;
/// A code no page documents.
const UNLISTED: i64 = -999_999;

#[derive(Clone, Copy, Debug)]
enum Product {
    Usdm,
    Coinm,
    Spot,
    /// A borrow or repayment, the one Margin operation every refusal code can answer.
    Margin,
    Options,
    Wallet,
    Convert,
    SubAccount,
    Algo,
    /// A repayment, the one Portfolio Margin operation every refusal code can answer.
    PortfolioMargin,
    PortfolioMarginPro,
    Stocks,
}

fn clock() -> Arc<FixedClock> {
    Arc::new(FixedClock(1_700_000_001_000))
}

fn credentials() -> Credentials {
    Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap()
}

fn sapi_config(url: &str) -> wallet::Config {
    wallet::Config::with_pools(&WeightPools::new())
        .unwrap()
        .clock(clock())
        .credentials(credentials())
        .rest_url(url)
        .unwrap()
}

fn advanced_config<P: AdvancedProduct>(url: &str) -> AdvancedConfig<P> {
    AdvancedConfig::with_pools(&WeightPools::new())
        .unwrap()
        .clock(clock())
        .credentials(credentials())
        .rest_url(url)
        .unwrap()
}

fn margin_client(url: &str) -> margin::RestClient {
    margin::RestClient::new(sapi_config(url)).unwrap()
}

fn portfolio_margin_client(url: &str) -> portfolio_margin::RestClient {
    portfolio_margin::RestClient::new(advanced_config(url)).unwrap()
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

/// The failure one mutation on `product` receives for a venue answer.
async fn placement(product: Product, status: u16, body: &str) -> Error {
    let fixture = HttpFixture::new(status, "", body, None, false).await;
    let url = fixture.url.as_str();
    let error = match product {
        Product::Usdm => usdm::RestClient::new(config().rest_url(url).unwrap())
            .unwrap()
            .new_order(&usdm_order("page-usdm"), deadline())
            .await
            .unwrap_err(),
        Product::Coinm => coinm::RestClient::new(coinm_config().rest_url(url).unwrap())
            .unwrap()
            .new_order(&coinm_order("page-coinm"), deadline())
            .await
            .unwrap_err(),
        Product::Spot => spot::RestClient::new(spot_config().rest_url(url).unwrap())
            .unwrap()
            .new_order(&spot_order(), deadline())
            .await
            .unwrap_err(),
        Product::Margin => margin_client(url)
            .margin_account_borrow_repay(
                &margin::rest_requests::MarginAccountBorrowRepay::new()
                    .asset(Asset::new("BTC").unwrap())
                    .is_isolated("FALSE")
                    .amount(Decimal::ONE)
                    .type_value("REPAY"),
                deadline(),
            )
            .await
            .unwrap_err(),
        Product::Options => options_placement(url).await,
        Product::Wallet => wallet::RestClient::new(sapi_config(url))
            .unwrap()
            .user_universal_transfer(
                &wallet::rest_requests::UserUniversalTransfer::new()
                    .type_value("MAIN_UMFUTURE")
                    .asset(Asset::new("BTC").unwrap())
                    .amount(Decimal::ONE),
                deadline(),
            )
            .await
            .unwrap_err(),
        Product::Convert => convert::RestClient::new(sapi_config(url))
            .unwrap()
            .cancel_limit_order(
                &convert::rest_requests::CancelLimitOrder::new().order_id(convert::OrderId::new(1)),
                deadline(),
            )
            .await
            .unwrap_err(),
        Product::SubAccount => sub_account_transfer(url).await,
        Product::Algo => algo::RestClient::new(advanced_config(url))
            .unwrap()
            .cancel_algo_order_spot_algo(
                &algo::rest_requests::CancelAlgoOrderSpotAlgo::new().algo_id(1),
                deadline(),
            )
            .await
            .unwrap_err(),
        Product::PortfolioMargin => portfolio_margin_client(url)
            .margin_account_repay(
                &portfolio_margin::rest_requests::MarginAccountRepay::new()
                    .asset(Asset::new("USDT").unwrap())
                    .amount(Decimal::ONE),
                deadline(),
            )
            .await
            .unwrap_err(),
        Product::PortfolioMarginPro => portfolio_margin_pro::RestClient::new(advanced_config(url))
            .unwrap()
            .bnb_transfer(
                &portfolio_margin_pro::rest_requests::BnbTransfer::new()
                    .amount(Decimal::ONE)
                    .transfer_side("TO_UM"),
                deadline(),
            )
            .await
            .unwrap_err(),
        Product::Stocks => stocks_placement(url).await,
    };
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    error
}

async fn options_placement(url: &str) -> Error {
    let config = options::Config::new(options::Environment::Demo)
        .unwrap()
        .budgets(Budgets::new(binance_client::BudgetLimits::options()).unwrap())
        .credentials(credentials())
        .rest_url(url)
        .unwrap();
    let order = options::rest_requests::NewOrder::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .quantity(Decimal::ONE)
        .price(Decimal::ONE)
        .client_order_id(options::ClientOrderId::new("page-options").unwrap());
    options::RestClient::new(config)
        .unwrap()
        .new_order(&order, deadline())
        .await
        .unwrap_err()
}

async fn sub_account_transfer(url: &str) -> Error {
    let transfer = sub_account::rest_requests::UniversalTransfer::new()
        .from_account_type(sub_account::enums::AccountType::UsdtFuture)
        .to_account_type(sub_account::enums::AccountType::Spot)
        .from_email(sub_account::AccountEmail::new("sub@test.com").unwrap())
        .client_tran_id(sub_account::ClientTransferId::new("page-transfer").unwrap())
        .asset(Asset::new("USDT").unwrap())
        .amount(Decimal::ONE);
    sub_account::RestClient::new(sapi_config(url))
        .unwrap()
        .universal_transfer(&transfer, deadline())
        .await
        .unwrap_err()
}

async fn stocks_placement(url: &str) -> Error {
    let order = stocks::rest_requests::PlaceEquityOrder::new()
        .symbol(Symbol::new("AAPL").unwrap())
        .client_order_id(stocks::ClientOrderId::new("0123456789abcdef0123456789abcdef").unwrap())
        .side("BUY")
        .order_type("MARKET")
        .notional(Decimal::ONE);
    stocks::RestClient::new(advanced_config(url))
        .unwrap()
        .place_equity_order(&order, deadline())
        .await
        .unwrap_err()
}

/// The venue failure one mutation receives for `body`, with the code it carried.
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

/// Codes the product's other official pages document, where the evidence lists any under `set`.
fn codes_of_other_pages(page: &Value, set: &str) -> Vec<i64> {
    page[set]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| entry["code"].as_i64().unwrap())
        .collect()
}

/// Refusals the product's other official pages document.
fn refusals_documented_elsewhere(page: &Value) -> Vec<i64> {
    codes_of_other_pages(page, "documented_elsewhere")
}

/// Codes the product's other official pages document without settling the outcome.
fn open_codes_documented_elsewhere(page: &Value) -> Vec<i64> {
    codes_of_other_pages(page, "never_definitive_elsewhere")
}

async fn assert_classification_follows(page: &Value, product: Product) {
    let mut definitive = definitive_codes(page);
    definitive.extend(refusals_documented_elsewhere(page));
    let mut never = never_definitive_codes(page);
    never.extend(open_codes_documented_elsewhere(page));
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
    let recording: Value = serde_json::from_str(include_str!(
        "fixtures/demo-coinm-post-only-refusal-2026-12-24.json"
    ))
    .unwrap();
    let answer = recording["events"][0]["raw"].as_str().unwrap();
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
async fn margin_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(MARGIN_PAGE), Product::Margin).await;
}

#[tokio::test]
async fn options_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(OPTIONS_PAGE), Product::Options).await;
}

#[tokio::test]
async fn wallet_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(WALLET_PAGE), Product::Wallet).await;
}

#[tokio::test]
async fn convert_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(CONVERT_PAGE), Product::Convert).await;
}

#[tokio::test]
async fn sub_account_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(SUB_ACCOUNT_PAGE), Product::SubAccount).await;
}

#[tokio::test]
async fn algo_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(ALGO_PAGE), Product::Algo).await;
}

#[tokio::test]
async fn portfolio_margin_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(PORTFOLIO_MARGIN_PAGE), Product::PortfolioMargin).await;
}

#[tokio::test]
async fn portfolio_margin_pro_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(
        &page(PORTFOLIO_MARGIN_PRO_PAGE),
        Product::PortfolioMarginPro,
    )
    .await;
}

#[tokio::test]
async fn stocks_classification_follows_its_pinned_error_code_page() {
    assert_classification_follows(&page(STOCKS_PAGE), Product::Stocks).await;
}

#[test]
fn every_page_code_is_in_exactly_one_set_with_the_venues_words_for_an_open_one() {
    for text in PAGES {
        let page = page(text);
        let source = page["source"].as_str().unwrap();
        assert!(source.starts_with("https://developers.binance.com/en/docs/products/"));
        let hash = page["sha256"].as_str().unwrap();
        assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(page["checked"].is_string(), "{source}");
        let mut documented = definitive_codes(&page);
        documented.extend(never_definitive_codes(&page));
        let distinct: BTreeSet<i64> = documented.iter().copied().collect();
        assert_eq!(
            documented.len(),
            distinct.len(),
            "{source}: a code is listed twice"
        );
        assert_eq!(
            distinct.len(),
            usize::try_from(page["page_code_count"].as_u64().unwrap()).unwrap(),
            "{source}: the two sets do not cover the page"
        );
        let mut elsewhere = refusals_documented_elsewhere(&page);
        elsewhere.extend(open_codes_documented_elsewhere(&page));
        for code in &elsewhere {
            assert!(!distinct.contains(code), "{source}: {code} is on the page");
        }
        let listed = elsewhere.len();
        assert_eq!(
            elsewhere.into_iter().collect::<BTreeSet<i64>>().len(),
            listed,
            "{source}: a code of another page is listed twice"
        );
        for entry in page["never_definitive"].as_array().unwrap() {
            assert!(!entry["reason"].as_str().unwrap().is_empty(), "{entry}");
            // A page names -1010 among the matching-engine codes and gives it no message.
            assert!(
                entry["code"] == -1010
                    || entry["message"].as_array().is_some_and(|m| !m.is_empty()),
                "{source}: {entry}"
            );
        }
    }
}

/// The fields that settle an answer another way than the two page sets alone do.
const EXCEPTIONS: [&str; 10] = [
    "http_503_failures",
    "definitive_http_503",
    "documented_elsewhere",
    "never_definitive_elsewhere",
    "observed",
    "repayment",
    "definitive_submission_statuses",
    "partial_cancellation",
    "cancel_replace_legs",
    "batch_members",
];

#[test]
fn the_stated_rule_names_every_exception_the_evidence_holds() {
    for text in PAGES {
        let page = page(text);
        let rule = page["rule"].as_str().unwrap();
        for exception in EXCEPTIONS {
            assert_eq!(
                page.get(exception).is_some(),
                rule.contains(exception),
                "{}: {exception}",
                page["source"]
            );
        }
    }
}

/// The codes one product takes from official pages other than its error-code page.
struct OtherPages {
    evidence: &'static str,
    refusals: &'static [i64],
    open: &'static [i64],
    /// Where the product's own pages start, below the documentation root.
    own: &'static [&'static str],
}

const OTHER_PAGES: [OtherPages; 3] = [
    OtherPages {
        evidence: MARGIN_PAGE,
        refusals: &[-1209, -3086, -3116, -3118],
        open: &[],
        own: &["products/margin-trading/"],
    },
    OtherPages {
        evidence: WALLET_PAGE,
        refusals: &[-30106, -31002],
        open: &[-9000],
        own: &["products/wallet/", "catalog/core-trading-wallet/"],
    },
    OtherPages {
        evidence: SUB_ACCOUNT_PAGE,
        refusals: &[],
        open: &[-9000],
        own: &["catalog/vip-and-institutional-sub-account/"],
    },
];

#[test]
fn a_code_taken_from_another_page_pins_that_page() {
    for product in &OTHER_PAGES {
        let page = page(product.evidence);
        assert_eq!(refusals_documented_elsewhere(&page), product.refusals);
        assert_eq!(open_codes_documented_elsewhere(&page), product.open);
        let entries = ["documented_elsewhere", "never_definitive_elsewhere"]
            .into_iter()
            .filter_map(|set| page[set].as_array())
            .flatten();
        let reasons = page["definitive_reasons"].as_array().unwrap();
        let sourced = reasons.iter().filter(|entry| entry.get("source").is_some());
        for entry in entries.chain(sourced) {
            let source = entry["source"].as_str().unwrap();
            let path = source
                .strip_prefix("https://developers.binance.com/en/docs/")
                .unwrap();
            assert!(
                product.own.iter().any(|own| path.starts_with(own)) && !path.contains(' '),
                "{entry}"
            );
            let hash = entry["sha256"].as_str().unwrap();
            assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
            for field in ["checked", "page_last_modified", "reason"] {
                assert!(
                    entry[field].as_str().is_some_and(|text| !text.is_empty()),
                    "{field}: {entry}"
                );
            }
        }
    }
}

#[test]
fn only_the_listed_products_take_codes_from_other_pages() {
    for text in PAGES {
        let page = page(text);
        let takes = page.get("documented_elsewhere").is_some()
            || page.get("never_definitive_elsewhere").is_some();
        let listed = OTHER_PAGES.iter().any(|product| product.evidence == text);
        assert_eq!(takes, listed, "{}", page["source"]);
    }
}

/// A `503` message its evidence pins is a refusal at that status alone, whatever its code.
async fn assert_503_refusals_follow(page: &Value, product: Product) {
    let variants = &page["definitive_http_503"];
    let messages: Vec<String> = serde_json::from_value(variants["messages"].clone()).unwrap();
    let codes: Vec<i64> = serde_json::from_value(variants["codes"].clone()).unwrap_or_default();
    assert_eq!(messages.len(), 2);
    let bodies = messages
        .iter()
        .flat_map(|message| {
            [UNLISTED, -1001].map(|code| json!({"code": code, "msg": message}).to_string())
        })
        .chain(codes.iter().map(|code| refusal(*code)));
    for body in bodies {
        for (status, outcome) in [
            (503, Outcome::Rejected),
            (400, Outcome::Unknown),
            (500, Outcome::Unknown),
            (502, Outcome::Unknown),
        ] {
            assert_eq!(
                venue_failure(product, status, &body).await.1,
                outcome,
                "{product:?} {body} at {status}"
            );
        }
    }
    // The pages document the first as execution unknown. The others are not their wording.
    for message in [
        "Unknown error, please check your request or try again later.",
        "Service Unavailable",
        "Internal error; unable to process your request.",
    ] {
        let body = json!({"code": -1001, "msg": message}).to_string();
        assert_eq!(
            venue_failure(product, 503, &body).await.1,
            Outcome::Unknown,
            "{product:?} {body}"
        );
    }
}

#[tokio::test]
async fn portfolio_margin_refuses_at_503_on_the_variants_its_evidence_pins() {
    let page = page(PORTFOLIO_MARGIN_PAGE);
    assert_eq!(page["definitive_http_503"]["codes"], json!([-1008]));
    assert_503_refusals_follow(&page, Product::PortfolioMargin).await;
}

#[tokio::test]
async fn options_refuses_at_503_on_the_messages_its_evidence_pins() {
    assert_503_refusals_follow(&page(OPTIONS_PAGE), Product::Options).await;
}

/// The outcome `call` reports when its only answer is `code` at `400`.
async fn refused_with(code: i64, call: &impl AsyncFn(&str) -> Error) -> Outcome {
    let fixture = HttpFixture::new(400, "", &refusal(code), None, false).await;
    let error = call(&fixture.url).await;
    let Error::Venue(failure) = error else {
        panic!("{code}: missing venue failure: {error:?}")
    };
    assert_eq!(fixture.connections_accepted(), 1, "{code}");
    fixture.finish().await;
    assert_eq!(failure.code, Some(code));
    failure.outcome
}

/// A repayment code can answer an order or a cancel for the repayment that follows it, so
/// it settles neither, while an order's own refusal still does.
async fn assert_repayment_codes_settle_only_a_repayment(
    page: &Value,
    call: impl AsyncFn(&str) -> Error,
) {
    let codes: Vec<i64> = serde_json::from_value(page["repayment"]["codes"].clone()).unwrap();
    assert_ne!(codes, [] as [i64; 0]);
    for code in codes {
        assert_eq!(refused_with(code, &call).await, Outcome::Unknown, "{code}");
    }
    assert_eq!(refused_with(-2011, &call).await, Outcome::Rejected);
}

#[tokio::test]
async fn a_repayment_code_leaves_a_margin_order_or_cancel_unknown() {
    let page = page(MARGIN_PAGE);
    let symbol = || Symbol::new("BTCUSDT").unwrap();
    let id = |id: &str| margin::ClientOrderId::new(id).unwrap();
    let cancel = margin::rest_requests::MarginAccountCancelOrder::new()
        .symbol(symbol())
        .orig_client_order_id(id("cancelled"))
        .new_client_order_id(id("cancel"));
    assert_repayment_codes_settle_only_a_repayment(&page, async |url| {
        margin_client(url)
            .margin_account_cancel_order(&cancel, deadline())
            .await
            .unwrap_err()
    })
    .await;
    let cancel_all =
        margin::rest_requests::MarginAccountCancelAllOpenOrdersOnASymbol::new().symbol(symbol());
    assert_repayment_codes_settle_only_a_repayment(&page, async |url| {
        margin_client(url)
            .margin_account_cancel_all_open_orders_on_a_symbol(&cancel_all, deadline())
            .await
            .unwrap_err()
    })
    .await;
    let order = margin::rest_requests::MarginAccountNewOrder::new()
        .symbol(symbol())
        .side("SELL")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .side_effect_type("AUTO_REPAY")
        .new_client_order_id(id("repaying"));
    let limits = serde_json::from_value(json!([
        {"rateLimitType": "ORDERS", "interval": "SECOND", "intervalNum": 10, "limit": 10, "count": 0}
    ]))
    .unwrap();
    assert_repayment_codes_settle_only_a_repayment(&page, async |url| {
        let client = margin_client(url);
        client.observe_order_limits(&limits).unwrap();
        client
            .margin_account_new_order(&order, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn a_repayment_code_leaves_a_portfolio_margin_order_or_cancel_unknown() {
    let page = page(PORTFOLIO_MARGIN_PAGE);
    let symbol = || Symbol::new("BTCUSDT").unwrap();
    let id = |id: &str| ClientOrderId::new(id).unwrap();
    let cancel = portfolio_margin::rest_requests::CancelMarginAccountOrder::new()
        .symbol(symbol())
        .orig_client_order_id(id("cancelled"))
        .new_client_order_id(id("cancel"));
    assert_repayment_codes_settle_only_a_repayment(&page, async |url| {
        portfolio_margin_client(url)
            .cancel_margin_account_order(&cancel, deadline())
            .await
            .unwrap_err()
    })
    .await;
    let order = portfolio_margin::rest_requests::NewMarginOrder::new()
        .symbol(symbol())
        .side("SELL")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .side_effect_type("AUTO_REPAY")
        .new_client_order_id(id("repaying"));
    assert_repayment_codes_settle_only_a_repayment(&page, async |url| {
        portfolio_margin_client(url)
            .new_margin_order(&order, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

/// The generated bindings take the repayment operations from the REST facts.
#[test]
fn the_repayment_operations_are_the_ones_the_rest_facts_mark() {
    for (evidence, facts) in [
        (MARGIN_PAGE, include_str!("../schema/margin-rest.json")),
        (
            PORTFOLIO_MARGIN_PAGE,
            include_str!("../schema/portfolio-margin-rest.json"),
        ),
    ] {
        let evidence = page(evidence);
        let pinned: BTreeSet<&str> = evidence["repayment"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        let facts = page(facts);
        let marked: BTreeSet<&str> = facts["operations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|op| op["x-repayment"] == true)
            .map(|op| op["operationId"].as_str().unwrap())
            .collect();
        assert_eq!(marked, pinned);
    }
}

/// The generated bindings take the operations that can report a partial outcome from the
/// request facts.
#[test]
fn the_partial_operations_are_the_ones_the_request_facts_mark() {
    for (evidence, field, facts) in [
        (
            STOCKS_PAGE,
            "partial_cancellation",
            include_str!("../schema/stocks-rest.json"),
        ),
        (
            SPOT_PAGE,
            "cancel_replace_legs",
            include_str!("../schema/spot-rest.json"),
        ),
        (
            SPOT_PAGE,
            "cancel_replace_legs",
            include_str!("../schema/spot-ws.json"),
        ),
    ] {
        let facts = page(facts);
        let marked: Vec<&Value> = facts["operations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|op| op["x-partial-result"] == true)
            .map(|op| &op["operationId"])
            .collect();
        let pinned = page(evidence);
        let pinned: Vec<&Value> = pinned[field]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .collect();
        assert_eq!(marked, pinned, "{field}");
    }
}

#[tokio::test]
async fn a_stocks_partial_cancellation_code_is_partial_for_a_cancel_all_only() {
    let page = page(STOCKS_PAGE);
    let partial: Vec<i64> =
        serde_json::from_value(page["partial_cancellation"]["codes"].clone()).unwrap();
    assert_ne!(partial, [] as [i64; 0]);
    let request = stocks::rest_requests::CancelAllEquityOrders::new();
    let cancel_all = async |url: &str| {
        stocks::RestClient::new(advanced_config(url))
            .unwrap()
            .cancel_all_equity_orders(&request, deadline())
            .await
            .unwrap_err()
    };
    for code in never_definitive_codes(&page) {
        let expected = if partial.contains(&code) {
            Outcome::Partial
        } else {
            Outcome::Unknown
        };
        assert_eq!(refused_with(code, &cancel_all).await, expected, "{code}");
    }
    for code in partial {
        assert_eq!(
            venue_failure(Product::Stocks, 400, &refusal(code)).await.1,
            Outcome::Unknown,
            "{code} on an order"
        );
    }
}

/// The outcome a Spot cancel-replace reports for an outer `code` and its two legs.
async fn cancel_replaced(status: u16, code: i64, legs: &Value) -> Outcome {
    let body = json!({"code": code, "msg": "synthetic", "data": legs}).to_string();
    let fixture = HttpFixture::new(status, "", &body, None, false).await;
    let client = spot::RestClient::new(spot_config().rest_url(&fixture.url).unwrap()).unwrap();
    let error = client
        .order_cancel_replace(&cancel_replace(), deadline())
        .await
        .unwrap_err();
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
    let Error::Venue(failure) = error else {
        panic!("{code} at {status}: missing venue failure: {error:?}")
    };
    assert_eq!(failure.code, Some(code));
    failure.outcome
}

#[tokio::test]
async fn a_spot_cancel_replace_is_settled_by_its_legs_and_not_by_its_own_code() {
    let page = page(SPOT_PAGE);
    let statuses: Vec<u16> =
        serde_json::from_value(page["cancel_replace_legs"]["statuses"].clone()).unwrap();
    let replaced = |new_order_code: i64| {
        json!({
            "cancelResult": "SUCCESS",
            "cancelResponse": {"orderId": 11, "clientOrderId": "cancel"},
            "newOrderResult": "FAILURE",
            "newOrderResponse": {"code": new_order_code},
        })
    };
    let refused = json!({
        "cancelResult": "FAILURE",
        "cancelResponse": {"code": -2011},
        "newOrderResult": "NOT_ATTEMPTED",
        "newOrderResponse": null,
    });
    for status in [400, 403, 408, 409, 418, 429, 503] {
        let settled = |outcome| {
            if statuses.contains(&status) {
                outcome
            } else {
                Outcome::Unknown
            }
        };
        // The page lists -2021 as never definitive and -2022 as a refusal.
        for code in [-2021, -2022] {
            for (legs, outcome) in [
                (replaced(-2010), Outcome::Partial),
                (refused.clone(), Outcome::Rejected),
                (replaced(UNLISTED), Outcome::Unknown),
            ] {
                assert_eq!(
                    cancel_replaced(status, code, &legs).await,
                    settled(outcome),
                    "{code} at {status}: {legs}"
                );
            }
        }
    }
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
