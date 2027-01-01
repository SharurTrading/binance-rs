// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! HTTP `408` settles no mutation, whatever code the body carries, in every product.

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
    Asset, Budgets, ClientOrderId, Credentials, Decimal, Error, Outcome, Symbol, VenueFailure,
    WeightPools,
    advanced_trading::{
        algo, alpha, config::Config as AdvancedConfig, config::Product, copy_trading,
        portfolio_margin, portfolio_margin_pro, stocks,
    },
    coinm, convert, margin, options, spot, sub_account, usdm, wallet,
};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

const NOW: u64 = 1_700_000_001_000;
/// An invalid symbol, which every product's error-code page lists as a refusal.
const LISTED: i64 = -1121;

fn credentials() -> Credentials {
    Credentials::hmac("synthetic-key", "synthetic-secret").unwrap()
}

fn clock() -> Arc<FixedClock> {
    Arc::new(FixedClock(NOW))
}

fn advanced<P: Product>(url: &str) -> AdvancedConfig<P> {
    AdvancedConfig::with_pools(&WeightPools::new())
        .unwrap()
        .clock(clock())
        .credentials(credentials())
        .rest_url(url)
        .unwrap()
}

fn listed() -> Value {
    json!({"code": LISTED, "msg": "synthetic"})
}

/// The venue failure one call receives when its only answer is `status` with `body`.
async fn answered(status: u16, body: &Value, call: &impl AsyncFn(&str) -> Error) -> VenueFailure {
    let fixture = HttpFixture::new(status, "", &body.to_string(), None, false).await;
    let error = call(&fixture.url).await;
    assert_eq!(fixture.connections_accepted(), 1, "sent once at {status}");
    fixture.finish().await;
    let Error::Venue(failure) = error else {
        panic!("missing venue failure at {status}: {error:?}")
    };
    assert_eq!(failure.status, status);
    *failure
}

/// A mutation refused by a listed code at `400` is unknown with the same code at `408`.
async fn assert_mutation_is_unknown(page: &str, call: impl AsyncFn(&str) -> Error) {
    let page: Value = serde_json::from_str(page).unwrap();
    assert!(
        page["never_refusal_status"]["408"].is_string(),
        "the pinned evidence does not say what the product documents about 408"
    );
    let refused = answered(400, &listed(), &call).await;
    assert_eq!(refused.outcome, Outcome::Rejected, "the code is not listed");
    let timed_out = answered(408, &listed(), &call).await;
    assert_eq!(timed_out.outcome, Outcome::Unknown);
    assert_eq!(timed_out.code, Some(LISTED));
}

async fn assert_read_is_read_failed(call: impl AsyncFn(&str) -> Error) {
    let failure = answered(408, &listed(), &call).await;
    assert_eq!(failure.outcome, Outcome::ReadFailed);
    assert_eq!(failure.code, Some(LISTED));
}

#[tokio::test]
async fn usdm_answers_408_with_unknown() {
    let client =
        |url: &str| usdm::RestClient::new(support::config().rest_url(url).unwrap()).unwrap();
    let order = usdm::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new("timeout-usdm").unwrap());
    assert_mutation_is_unknown(
        include_str!("../schema/usdm-error-codes.json"),
        async |url| client(url).new_order(&order, deadline()).await.unwrap_err(),
    )
    .await;
    let read = usdm::rest_requests::ExchangeInformation::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .exchange_information(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn coinm_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
            .unwrap()
            .clock(clock())
            .credentials(credentials());
        coinm::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let order = coinm::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quantity(Decimal::ONE)
        .new_client_order_id(ClientOrderId::new("timeout-coinm").unwrap());
    assert_mutation_is_unknown(
        include_str!("../schema/coinm-error-codes.json"),
        async |url| client(url).new_order(&order, deadline()).await.unwrap_err(),
    )
    .await;
    let read = coinm::rest_requests::ExchangeInformation::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .exchange_information(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn spot_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
            .unwrap()
            .clock(clock())
            .credentials(credentials());
        spot::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let order = spot::rest_requests::NewOrder::new()
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .side("BUY")
        .type_value("MARKET")
        .quote_order_qty(Decimal::ONE)
        .new_client_order_id(spot::ClientOrderId::new("timeout-spot").unwrap());
    assert_mutation_is_unknown(
        include_str!("../schema/spot-error-codes.json"),
        async |url| client(url).new_order(&order, deadline()).await.unwrap_err(),
    )
    .await;
    let read = spot::rest_requests::ExchangeInfo::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .exchange_info(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn margin_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = margin::Config::with_pools(&WeightPools::new())
            .unwrap()
            .budgets(Budgets::new(binance_client::BudgetLimits::spot()).unwrap())
            .clock(clock())
            .credentials(credentials());
        margin::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let borrow = margin::rest_requests::MarginAccountBorrowRepay::new()
        .asset(Asset::new("BTC").unwrap())
        .is_isolated("FALSE")
        .amount(Decimal::ONE)
        .type_value("BORROW");
    assert_mutation_is_unknown(
        include_str!("../schema/margin-error-codes.json"),
        async |url| {
            client(url)
                .margin_account_borrow_repay(&borrow, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = margin::rest_requests::QueryCurrentMarginOrderCountUsage::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .query_current_margin_order_count_usage(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn options_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = options::Config::new(options::Environment::Demo)
            .unwrap()
            .budgets(Budgets::new(binance_client::BudgetLimits::options()).unwrap())
            .credentials(credentials());
        options::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let order = options::rest_requests::NewOrder::new()
        .symbol(options::Symbol::new("BTC-261030-90000-C").unwrap())
        .side("BUY")
        .type_value("LIMIT")
        .quantity(Decimal::ONE)
        .price(Decimal::ONE)
        .client_order_id(options::ClientOrderId::new("timeout-options").unwrap());
    assert_mutation_is_unknown(
        include_str!("../schema/options-error-codes.json"),
        async |url| client(url).new_order(&order, deadline()).await.unwrap_err(),
    )
    .await;
    let read = options::rest_requests::ExchangeInformation::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .exchange_information(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn wallet_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = wallet::Config::with_pools(&WeightPools::new())
            .unwrap()
            .clock(clock())
            .credentials(credentials());
        wallet::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let transfer = wallet::rest_requests::UserUniversalTransfer::new()
        .type_value("MAIN_UMFUTURE")
        .asset(Asset::new("BTC").unwrap())
        .amount(Decimal::ONE);
    assert_mutation_is_unknown(
        include_str!("../schema/wallet-error-codes.json"),
        async |url| {
            client(url)
                .user_universal_transfer(&transfer, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = wallet::rest_requests::AccountInfo::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .account_info(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn convert_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = convert::Config::with_pools(&WeightPools::new())
            .unwrap()
            .clock(clock())
            .credentials(credentials());
        convert::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let cancel = convert::rest_requests::CancelLimitOrder::new().order_id(convert::OrderId::new(1));
    assert_mutation_is_unknown(
        include_str!("../schema/convert-error-codes.json"),
        async |url| {
            client(url)
                .cancel_limit_order(&cancel, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = convert::rest_requests::QueryOrderQuantityPrecisionPerAsset::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .query_order_quantity_precision_per_asset(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn sub_account_answers_408_with_unknown() {
    let client = |url: &str| {
        let config = sub_account::Config::with_pools(&WeightPools::new())
            .unwrap()
            .clock(clock())
            .credentials(credentials());
        sub_account::RestClient::new(config.rest_url(url).unwrap()).unwrap()
    };
    let transfer = sub_account::rest_requests::UniversalTransfer::new()
        .from_account_type(sub_account::enums::AccountType::UsdtFuture)
        .to_account_type(sub_account::enums::AccountType::Spot)
        .from_email(sub_account::AccountEmail::new("sub@test.com").unwrap())
        .client_tran_id(sub_account::ClientTransferId::new("timeout-transfer").unwrap())
        .asset(Asset::new("USDT").unwrap())
        .amount(Decimal::ONE);
    assert_mutation_is_unknown(
        include_str!("../schema/sub-account-error-codes.json"),
        async |url| {
            client(url)
                .universal_transfer(&transfer, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = sub_account::rest_requests::QuerySubAccountList::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .query_sub_account_list(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn algo_answers_408_with_unknown() {
    let client = |url: &str| algo::RestClient::new(advanced(url)).unwrap();
    let cancel = algo::rest_requests::CancelAlgoOrderSpotAlgo::new().algo_id(1);
    assert_mutation_is_unknown(
        include_str!("../schema/algo-error-codes.json"),
        async |url| {
            client(url)
                .cancel_algo_order_spot_algo(&cancel, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = algo::rest_requests::QueryCurrentAlgoOpenOrdersSpotAlgo::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .query_current_algo_open_orders_spot_algo(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn portfolio_margin_answers_408_with_unknown() {
    let client = |url: &str| portfolio_margin::RestClient::new(advanced(url)).unwrap();
    let cancel = portfolio_margin::rest_requests::CancelAllCmOpenConditionalOrders::new()
        .symbol(Symbol::new("BTCUSD_PERP").unwrap());
    assert_mutation_is_unknown(
        include_str!("../schema/portfolio-margin-error-codes.json"),
        async |url| {
            client(url)
                .cancel_all_cm_open_conditional_orders(&cancel, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = portfolio_margin::rest_requests::AccountInformation::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .account_information(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

#[tokio::test]
async fn portfolio_margin_pro_answers_408_with_unknown() {
    let client = |url: &str| portfolio_margin_pro::RestClient::new(advanced(url)).unwrap();
    let transfer = portfolio_margin_pro::rest_requests::BnbTransfer::new()
        .amount(Decimal::ONE)
        .transfer_side("TO_UM");
    assert_mutation_is_unknown(
        include_str!("../schema/portfolio-margin-pro-error-codes.json"),
        async |url| {
            client(url)
                .bnb_transfer(&transfer, deadline())
                .await
                .unwrap_err()
        },
    )
    .await;
    let read = portfolio_margin_pro::rest_requests::GetDeltaModeStatus::new();
    assert_read_is_read_failed(async |url| {
        client(url)
            .get_delta_mode_status(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

fn stocks_client(url: &str) -> stocks::RestClient {
    stocks::RestClient::new(advanced(url)).unwrap()
}

async fn place_stock(url: &str) -> Error {
    let order = stocks::rest_requests::PlaceEquityOrder::new()
        .symbol(Symbol::new("AAPL").unwrap())
        .client_order_id(stocks::ClientOrderId::new("0123456789abcdef0123456789abcdef").unwrap())
        .side("BUY")
        .order_type("MARKET")
        .notional(Decimal::ONE);
    stocks_client(url)
        .place_equity_order(&order, deadline())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn stocks_answers_408_with_unknown() {
    assert_mutation_is_unknown(
        include_str!("../schema/stocks-error-codes.json"),
        place_stock,
    )
    .await;
    let read = stocks::rest_requests::ExchangeInfo::new();
    assert_read_is_read_failed(async |url| {
        stocks_client(url)
            .exchange_info(&read, deadline())
            .await
            .unwrap_err()
    })
    .await;
}

/// Stocks also settles an order from its own submission status and a partial
/// cancellation code, and neither is a verdict when the venue timed out or failed.
#[tokio::test]
async fn stocks_submission_status_and_partial_cancellation_are_unknown_without_a_verdict() {
    let failed = json!({"status": "F"});
    assert_eq!(
        answered(400, &failed, &place_stock).await.outcome,
        Outcome::Rejected
    );
    let partly_cancelled = json!({"code": 486_447, "msg": "synthetic"});
    let request = stocks::rest_requests::CancelAllEquityOrders::new();
    let cancel_all = async |url: &str| {
        stocks_client(url)
            .cancel_all_equity_orders(&request, deadline())
            .await
            .unwrap_err()
    };
    assert_eq!(
        answered(400, &partly_cancelled, &cancel_all).await.outcome,
        Outcome::Partial
    );
    for status in [408, 500, 503] {
        let placement = answered(status, &failed, &place_stock).await;
        assert_eq!(placement.outcome, Outcome::Unknown, "{status}");
        let cancellation = answered(status, &partly_cancelled, &cancel_all).await;
        assert_eq!(cancellation.outcome, Outcome::Unknown, "{status}");
        assert_eq!(cancellation.code, Some(486_447), "{status}");
        assert_eq!(cancellation.partial, None, "{status}");
    }
}

/// Alpha and Copy Trading have no mutation to leave unknown.
#[tokio::test]
async fn read_only_products_answer_408_with_read_failed() {
    let tokens = alpha::rest_requests::TokenList::new();
    assert_read_is_read_failed(async |url| {
        alpha::RestClient::new(advanced(url))
            .unwrap()
            .token_list(&tokens, deadline())
            .await
            .unwrap_err()
    })
    .await;
    let status = copy_trading::rest_requests::GetFuturesLeadTraderStatus::new();
    assert_read_is_read_failed(async |url| {
        copy_trading::RestClient::new(advanced(url))
            .unwrap()
            .get_futures_lead_trader_status(&status, deadline())
            .await
            .unwrap_err()
    })
    .await;
}
