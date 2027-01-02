// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Request builders take validated identities, one or a list, and send them in the
//! documented form: a JSON array on Spot and Futures, one comma-separated value on Margin,
//! Options and Portfolio Margin.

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
    Asset, ClientOrderId, Credentials, Decimal, Error, Outcome, Symbol, WeightPools,
    advanced_trading::portfolio_margin, coinm, margin, options, spot, usdm,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use support::{FixedClock, HttpFixture, deadline};

fn symbol(text: &str) -> Symbol {
    Symbol::new(text).unwrap()
}
fn symbols(texts: &[&str]) -> Vec<Symbol> {
    texts.iter().map(|text| symbol(text)).collect()
}
fn asset(text: &str) -> Asset {
    Asset::new(text).unwrap()
}
fn assets(texts: &[&str]) -> Vec<Asset> {
    texts.iter().map(|text| asset(text)).collect()
}
fn ids(count: usize) -> Vec<ClientOrderId> {
    (1..=count)
        .map(|n| ClientOrderId::new(format!("batch/{n}")).unwrap())
        .collect()
}
/// The identities a mutation keeps when its answer is lost.
fn lost(error: Error) -> BTreeMap<String, String> {
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    let Error::Transport {
        client_order_ids,
        meta: Some(meta),
        ..
    } = error
    else {
        panic!("ambiguous transport loss required, got {error:?}");
    };
    assert_eq!(meta.client_order_ids, client_order_ids);
    client_order_ids
}
/// One parameter as the built request encodes it.
fn sent(request: &impl serde::Serialize, key: &str) -> Value {
    serde_json::to_value(request).unwrap()[key].clone()
}
/// The request target or form body of one captured request, without its signature.
fn parameters(wire: &str) -> String {
    let text = wire.replace("\r\n\r\n", "&").replace('?', "&");
    text.split("&signature=").next().unwrap().to_owned()
}

#[test]
fn every_spot_symbol_list_takes_symbols_and_sends_one_json_array() {
    macro_rules! check {
        ($($module:ident :: $request:ident),+ $(,)?) => {$(
            let list = symbols(&["BTCUSDT", "这是测试币456"]);
            let request = spot::$module::$request::new().symbols(list).build().unwrap();
            assert_eq!(sent(&request, "symbols"), json!(["BTCUSDT", "这是测试币456"]));
            assert!(spot::$module::$request::new().symbols(Vec::new()).build().is_err());
        )+};
    }
    check!(
        rest_requests::ExchangeInfo,
        rest_requests::ExecutionRules,
        rest_requests::Ticker,
        rest_requests::Ticker24hr,
        rest_requests::TickerBookTicker,
        rest_requests::TickerPrice,
        rest_requests::TickerTradingDay,
        ws_requests::ExchangeInfo,
        ws_requests::ExecutionRules,
        ws_requests::Ticker,
        ws_requests::Ticker24hr,
        ws_requests::TickerBook,
        ws_requests::TickerPrice,
        ws_requests::TickerTradingDay,
    );
}

#[tokio::test]
async fn a_spot_symbol_list_is_one_encoded_array_on_the_wire() {
    let mut f = HttpFixture::new(200, "", "[]", None, false).await;
    let config = spot::Config::with_pools(spot::Environment::Demo, &WeightPools::new())
        .unwrap()
        .rest_url(&f.url)
        .unwrap();
    let request = spot::rest_requests::TickerPrice::new().symbols(symbols(&["BTCUSDT", "BNBUSDT"]));
    spot::RestClient::new(config)
        .unwrap()
        .ticker_price(&request, deadline())
        .await
        .unwrap();
    let wire = f.requests.recv().await.unwrap();
    assert!(
        wire.starts_with("GET /api/v3/ticker/price?symbols=%5B%22BTCUSDT%22%2C%22BNBUSDT%22%5D "),
        "{wire}"
    );
    f.finish().await;
}

/// The identities one request names, by parameter path.
fn identities(named: &[(&str, &str)]) -> BTreeMap<String, String> {
    named
        .iter()
        .map(|&(path, id)| (path.to_owned(), id.to_owned()))
        .collect()
}

macro_rules! batch_cancels {
    ($wire:ident, $bounds:ident, $market:ident, $symbol:literal) => {
        #[tokio::test]
        async fn $wire() {
            let request =
                || $market::rest_requests::CancelMultipleOrders::new().symbol(symbol($symbol));
            let by_client = (
                request().orig_client_order_id_list(ids(2)),
                "&origClientOrderIdList=%5B%22batch%2F1%22%2C%22batch%2F2%22%5D&",
                identities(&[
                    ("origClientOrderIdList[0]", "batch/1"),
                    ("origClientOrderIdList[1]", "batch/2"),
                ]),
            );
            let by_order = (
                request().order_id_list(vec![11, i64::MAX]),
                "&orderIdList=%5B11%2C9223372036854775807%5D&",
                identities(&[
                    ("orderIdList[0]", "11"),
                    ("orderIdList[1]", "9223372036854775807"),
                ]),
            );
            let client = |f: &HttpFixture| {
                let config =
                    $market::Config::with_pools($market::Environment::Demo, &WeightPools::new())
                        .unwrap()
                        .rest_url(&f.url)
                        .unwrap()
                        .clock(Arc::new(FixedClock(1_700_000_001_000)))
                        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
                $market::RestClient::new(config).unwrap()
            };
            for (request, list, named) in [by_client, by_order] {
                let accepted = r#"[{"code":-2011,"msg":"Unknown order sent."},{"code":-2011,"msg":"Unknown order sent."}]"#;
                let mut f = HttpFixture::new(200, "", accepted, None, false).await;
                let reply = client(&f).cancel_multiple_orders(&request, deadline()).await.unwrap();
                assert_eq!(reply.meta.client_order_ids, named);
                assert_eq!(reply.data.len(), 2);
                let wire = f.requests.recv().await.unwrap();
                assert!(parameters(&wire).contains(list), "{wire}");
                f.finish().await;

                let refusal = r#"{"code":-1102,"msg":"Mandatory parameter was not sent."}"#;
                let f = HttpFixture::new(400, "", refusal, None, false).await;
                let error = client(&f).cancel_multiple_orders(&request, deadline()).await.unwrap_err();
                let Error::Venue(failure) = error else {
                    panic!("venue refusal required, got {error:?}");
                };
                assert_eq!(failure.client_order_ids, named);
                f.finish().await;

                let f = HttpFixture::new(200, "", "[", Some(100), false).await;
                let error = client(&f).cancel_multiple_orders(&request, deadline()).await.unwrap_err();
                assert_eq!(lost(error), named);
                f.finish().await;
            }
        }

        /// The catalog takes one list, never both, of at most ten orders.
        #[test]
        fn $bounds() {
            let request =
                || $market::rest_requests::CancelMultipleOrders::new().symbol(symbol($symbol));
            let by_order = |count: i64| request().order_id_list((1..=count).collect());
            let by_client = |count: usize| request().orig_client_order_id_list(ids(count));
            for accepted in [1, 10] {
                assert!(by_client(accepted).build().is_ok(), "{accepted}");
                assert!(by_order(i64::try_from(accepted).unwrap()).build().is_ok(), "{accepted}");
            }
            for refused in [0, 11] {
                assert!(by_client(refused).build().is_err(), "{refused}");
                assert!(by_order(i64::try_from(refused).unwrap()).build().is_err(), "{refused}");
            }
            assert!(request().build().is_err());
            assert!(by_order(1).orig_client_order_id_list(ids(1)).build().is_err());
        }
    };
}
batch_cancels!(
    usdm_batch_cancel_ids_reach_the_wire_the_reply_and_the_errors,
    usdm_batch_cancel_takes_one_list_of_one_to_ten_orders,
    usdm,
    "BTCUSDT"
);
batch_cancels!(
    coinm_batch_cancel_ids_reach_the_wire_the_reply_and_the_errors,
    coinm_batch_cancel_takes_one_list_of_one_to_ten_orders,
    coinm,
    "BTCUSD_PERP"
);

/// A cancel can name its order or its order list by the venue's own number alone. Each catalog
/// takes either `orderListId` or the list's client order ID:
/// [Spot](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#delete-order-list),
/// [Margin](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-cancel-oco) and
/// [Portfolio Margin](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#cancel-margin-account-oco-orders).
#[tokio::test]
async fn a_lost_cancel_by_the_venues_own_number_still_names_what_it_cancels() {
    macro_rules! lost_cancel {
        ($client:path, $config:expr, $method:ident, $request:expr, $named:expr) => {{
            let f = HttpFixture::new(200, "", "{", Some(100), false).await;
            let config = $config
                .rest_url(&f.url)
                .unwrap()
                .clock(Arc::new(FixedClock(1_700_000_001_000)))
                .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
            let client = <$client>::new(config).unwrap();
            let error = client.$method(&$request, deadline()).await.unwrap_err();
            assert_eq!(lost(error), identities(&$named), stringify!($method));
            f.finish().await;
        }};
    }
    let pools = WeightPools::new();
    let list = [("orderListId", "27"), ("newClientOrderId", "cancel")];
    // The id of the cancel itself is optional, and the client makes none up.
    lost_cancel!(
        spot::RestClient,
        spot::Config::with_pools(spot::Environment::Demo, &pools).unwrap(),
        delete_order_list,
        spot::rest_requests::DeleteOrderList::new()
            .symbol(symbol("BTCUSDT"))
            .order_list_id(27),
        [("orderListId", "27")]
    );
    lost_cancel!(
        spot::RestClient,
        spot::Config::with_pools(spot::Environment::Demo, &pools).unwrap(),
        delete_order_list,
        spot::rest_requests::DeleteOrderList::new()
            .symbol(symbol("BTCUSDT"))
            .order_list_id(27)
            .new_client_order_id(spot::ClientOrderId::new("cancel").unwrap()),
        list
    );
    lost_cancel!(
        spot::RestClient,
        spot::Config::with_pools(spot::Environment::Demo, &pools).unwrap(),
        order_cancel_replace,
        spot::rest_requests::OrderCancelReplace::new()
            .symbol(symbol("BTCUSDT"))
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::ONE)
            .cancel_replace_mode("STOP_ON_FAILURE")
            .cancel_order_id(9)
            .cancel_new_client_order_id(spot::ClientOrderId::new("cancel").unwrap())
            .new_client_order_id(spot::ClientOrderId::new("new").unwrap()),
        [
            ("cancelOrderId", "9"),
            ("cancelNewClientOrderId", "cancel"),
            ("newClientOrderId", "new"),
        ]
    );
    lost_cancel!(
        margin::RestClient,
        margin::Config::with_pools(&pools).unwrap(),
        margin_account_cancel_oco,
        margin::rest_requests::MarginAccountCancelOco::new()
            .symbol(symbol("BTCUSDT"))
            .order_list_id(serde_json::from_value(json!(27)).unwrap())
            .new_client_order_id(margin::ClientOrderId::new("cancel").unwrap()),
        list
    );
    lost_cancel!(
        portfolio_margin::RestClient,
        portfolio_margin::Config::with_pools(&pools).unwrap(),
        cancel_margin_account_oco_orders,
        portfolio_margin::rest_requests::CancelMarginAccountOcoOrders::new()
            .symbol(symbol("BTCUSDT"))
            .order_list_id(27)
            .new_client_order_id(ClientOrderId::new("cancel").unwrap()),
        list
    );
}

#[test]
fn comma_separated_parameters_take_lists_and_join_them() {
    macro_rules! check {
        ($key:literal, $wire:literal, |$list:ident| $request:expr, $members:expr, $with_comma:expr) => {
            let build = |$list| $request.build();
            assert_eq!(sent(&build($members).unwrap(), $key), $wire);
            // A joined comma would name two identities the caller did not.
            assert!(matches!(
                build($with_comma),
                Err(Error::Validation(
                    "comma inside a comma-separated parameter member"
                ))
            ));
            assert!(matches!(
                build(Vec::new()),
                Err(Error::Validation("empty comma-separated parameter"))
            ));
        };
    }
    check!(
        "symbols",
        "BTCUSDT,ETHUSDT",
        |list| margin::rest_requests::QueryIsolatedMarginAccountInfo::new().symbols(list),
        symbols(&["BTCUSDT", "ETHUSDT"]),
        symbols(&["BTCUSDT,ETHUSDT"])
    );
    check!(
        "assets",
        "BTC,ETH",
        |list| margin::rest_requests::GetFutureHourlyInterestRate::new()
            .is_isolated("FALSE")
            .assets(list),
        assets(&["BTC", "ETH"]),
        assets(&["BTC,ETH"])
    );
    check!(
        "assetNames",
        "BTC,ETH",
        |list| margin::rest_requests::SmallLiabilityExchange::new().asset_names(list),
        assets(&["BTC", "ETH"]),
        assets(&["BTC,ETH"])
    );
    check!(
        "underlyings",
        "BTCUSDT,ETHUSDT",
        |list| options::rest_requests::AutoCancelAllOpenOrders::new().underlyings(list),
        symbols(&["BTCUSDT", "ETHUSDT"]),
        symbols(&["BTCUSDT,ETHUSDT"])
    );
    check!(
        "specifyRepayAssets",
        "USDT,BTC",
        |list| portfolio_margin::rest_requests::MarginAccountRepayDebt::new()
            .asset(asset("USDT"))
            .specify_repay_assets(list),
        assets(&["USDT", "BTC"]),
        assets(&["USDT,BTC"])
    );
}

#[test]
fn margin_lists_keep_their_documented_limits_and_refuse_repeats() {
    let numbered = |count: usize| (1..=count).map(|n| format!("A{n}")).collect::<Vec<_>>();
    let accounts = |count: usize| {
        let list = numbered(count).into_iter().map(|n| symbol(&n)).collect();
        margin::rest_requests::QueryIsolatedMarginAccountInfo::new()
            .symbols(list)
            .build()
    };
    let rates = |count: usize| {
        let list = numbered(count).into_iter().map(|n| asset(&n)).collect();
        margin::rest_requests::GetFutureHourlyInterestRate::new()
            .is_isolated("TRUE")
            .assets(list)
            .build()
    };
    assert!(accounts(5).is_ok());
    assert!(accounts(6).is_err());
    assert!(rates(20).is_ok());
    assert!(rates(21).is_err());
    for refused in [&["BTC", "BTC"], &["BTC", " ETH"]] {
        let request = margin::rest_requests::SmallLiabilityExchange::new();
        assert!(
            request.asset_names(assets(refused)).build().is_err(),
            "{refused:?}"
        );
    }
}

/// The venue reads this rate for assets and takes no symbol with either account type.
#[test]
fn an_isolated_hourly_rate_is_read_without_a_symbol() {
    for scope in ["TRUE", "FALSE"] {
        let request = margin::rest_requests::GetFutureHourlyInterestRate::new()
            .is_isolated(scope)
            .assets(assets(&["BTC"]));
        assert!(request.build().is_ok(), "{scope}");
    }
}

#[tokio::test]
async fn a_margin_list_is_one_comma_separated_value_on_the_wire() {
    let mut f = HttpFixture::new(200, "", "[]", None, false).await;
    let config = margin::Config::with_pools(&WeightPools::new())
        .unwrap()
        .rest_url(&f.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap());
    let request = margin::rest_requests::GetFutureHourlyInterestRate::new()
        .is_isolated("FALSE")
        .assets(assets(&["BTC", "ETH"]));
    margin::RestClient::new(config)
        .unwrap()
        .get_future_hourly_interest_rate(&request, deadline())
        .await
        .unwrap();
    let wire = f.requests.recv().await.unwrap();
    assert!(parameters(&wire).contains("assets=BTC%2CETH&"), "{wire}");
    f.finish().await;
}

#[test]
fn futures_asset_parameters_take_a_validated_asset() {
    let positions = coinm::rest_requests::PositionInformation::new()
        .margin_asset(asset("BTC"))
        .build()
        .unwrap();
    assert_eq!(sent(&positions, "marginAsset"), "BTC");
    let pairs = usdm::rest_requests::ListAllConvertPairs::new()
        .from_asset(asset("USDT"))
        .to_asset(asset("BNFCR"))
        .build()
        .unwrap();
    assert_eq!(sent(&pairs, "fromAsset"), "USDT");
    assert_eq!(sent(&pairs, "toAsset"), "BNFCR");
    let quote = usdm::rest_requests::SendQuoteRequest::new()
        .from_asset(asset("USDT"))
        .to_asset(asset("BNFCR"))
        .from_amount(Decimal::ONE)
        .build()
        .unwrap();
    assert_eq!(sent(&quote, "fromAsset"), "USDT");
    assert_eq!(sent(&quote, "toAsset"), "BNFCR");
    let account = usdm::rest_requests::ClassicPortfolioMarginAccountInformation::new()
        .asset(asset("USDC"))
        .build()
        .unwrap();
    assert_eq!(sent(&account, "asset"), "USDC");
}
