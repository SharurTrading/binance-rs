// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Assets that replies state, and the text "null" that some pages print for an absent value. An
//! odd asset never costs a statement of what the account holds or owes, a list or a history whose
//! request can name neither an asset nor a contract, or the answer to a repayment, a manual
//! liquidation or a dust conversion. Margin's available inventory refuses an odd name, because it
//! is a map by asset. So do the other replies, apart from those that the behaviour guide lists.
//! The printed text is no asset, no link and no state.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic contract assertions"
)]

use binance_client::{
    advanced_trading::{algo, alpha, copy_trading, portfolio_margin, portfolio_margin_pro, stocks},
    coinm, convert, margin, options, spot, sub_account, usdm, wallet,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[path = "support/statements.rs"]
mod statements;
use statements::{assert_kept, event, read_as, reply, reply_stating, statements};

macro_rules! replies_keep_an_odd_asset {
    ($($product:ident::$models:ident::$reply:ident, $operation:literal, [$($pointer:literal),+];)+) => {$(
        $(
            let sent = reply_stating(stringify!($product), $operation, $pointer);
            assert_kept(&sent, $pointer, &statements(), read_as::<$product::$models::$reply>);
        )+
    )+};
}

/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/account#account-information-v3>
/// and <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/account#account-information>
#[test]
fn a_futures_account_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        usdm::rest_models::AccountInformationV2Response, "accountInformationV2", ["/assets/0/asset"];
        usdm::rest_models::AccountInformationV3Response, "accountInformationV3", ["/assets/0/asset"];
        usdm::ws_models::AccountInformationResponse, "accountInformation", ["/assets/0/asset"];
        usdm::ws_models::AccountInformationV2Response, "accountInformationV2", ["/assets/0/asset"];
        usdm::rest_models::FuturesAccountBalanceV2Response, "futuresAccountBalanceV2", ["/0/asset"];
        usdm::rest_models::FuturesAccountBalanceV3Response, "futuresAccountBalanceV3", ["/0/asset"];
        usdm::ws_models::FuturesAccountBalanceResponse, "futuresAccountBalance", ["/0/asset"];
        usdm::ws_models::FuturesAccountBalanceV2Response, "futuresAccountBalanceV2", ["/0/asset"];
        usdm::rest_models::PositionInformationV3Response, "positionInformationV3", ["/0/marginAsset"];
        usdm::ws_models::PositionInformationV2Response, "positionInformationV3", ["/0/marginAsset"];
        coinm::rest_models::AccountInformationResponse, "accountInformation", ["/assets/0/asset"];
        coinm::ws_models::AccountInformationResponse, "accountInformation", ["/assets/0/asset"];
        coinm::rest_models::FuturesAccountBalanceResponse, "futuresAccountBalance", ["/0/asset"];
        coinm::ws_models::FuturesAccountBalanceResponse, "futuresAccountBalance", ["/0/asset"];
    }
}

/// The accounts of the other products state the same kind of rows:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account#get-account>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-cross-margin-account-details>
/// and <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-um-account-detail>
#[test]
fn every_other_account_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        spot::rest_models::GetAccountResponse, "getAccount", ["/balances/0/asset"];
        spot::ws_models::AccountStatusResponse, "accountStatus", ["/balances/0/asset"];
        margin::rest_models::QueryCrossMarginAccountDetailsResponse, "queryCrossMarginAccountDetails",
            ["/userAssets/0/asset"];
        options::rest_models::OptionMarginAccountInformationResponse, "optionMarginAccountInformation",
            ["/asset/0/asset"];
        options::rest_models::OptionPositionInformationResponse, "optionPositionInformation", ["/0/quoteAsset"];
        portfolio_margin::rest_models::AccountBalanceResponse, "accountBalance", ["/0/asset", "/asset"];
        portfolio_margin::rest_models::GetUmAccountDetailResponse, "getUmAccountDetail", ["/assets/0/asset"];
        portfolio_margin::rest_models::GetUmAccountDetailV2Response, "getUmAccountDetailV2", ["/assets/0/asset"];
        portfolio_margin::rest_models::GetCmAccountDetailResponse, "getCmAccountDetail", ["/assets/0/asset"];
        portfolio_margin_pro::rest_models::GetPortfolioMarginProAccountBalanceResponse,
            "getPortfolioMarginProAccountBalance", ["/0/asset"];
        portfolio_margin_pro::rest_models::GetPortfolioMarginProSpanAccountInfoResponse,
            "getPortfolioMarginProSpanAccountInfo", ["/riskUnitMMList/0/asset"];
        sub_account::rest_models::QuerySubAccountAssetsV4Response, "querySubAccountAssetsV4", ["/balances/0/asset"];
        sub_account::rest_models::QuerySubAccountFuturesAccountV2Response, "querySubAccountFuturesAccountV2",
            ["/futureAccountResp/assets/0/asset", "/deliveryAccountResp/assets/0/asset"];
        wallet::rest_models::AllCoinsInformationResponse, "allCoinsInformation",
            ["/0/coin", "/0/networkList/0/coin"];
        wallet::rest_models::DailyAccountSnapshotResponse, "dailyAccountSnapshot",
            ["/snapshotVos/0/data/balances/0/asset", "/snapshotVos/0/data/userAssets/0/asset",
             "/snapshotVos/0/data/assets/0/asset"];
        wallet::rest_models::FundingWalletResponse, "fundingWallet", ["/0/asset"];
        wallet::rest_models::P2pFundsWalletResponse, "p2pFundsWallet", ["/0/asset"];
        wallet::rest_models::QueryUserWalletBalanceResponse, "queryUserWalletBalance", ["/0/assetBalances/0/asset"];
        wallet::rest_models::UserAssetResponse, "userAsset", ["/0/asset"];
    }
    // Only the SBE schema states the list of assets that can only be reduced.
    let mut sent = reply("spot", "getAccount");
    sent["reduceOnlyAssets"] = json!(["BTC"]);
    let pointer = "/reduceOnlyAssets/0";
    assert_kept(
        &sent,
        pointer,
        &statements(),
        read_as::<spot::rest_models::GetAccountResponse>,
    );
    assert_kept(
        &sent,
        pointer,
        &statements(),
        read_as::<spot::ws_models::AccountStatusResponse>,
    );
}

/// These state what the account holds or owes, and their requests cannot choose the asset held or
/// owed. That of the dust that can be converted names only the asset to receive, `targetAsset`:
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-liquidation-loan>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#get-small-liability-exchange-coin-list>,
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/account#query-portfolio-margin-pro-bankruptcy-loan-amount>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-convertible-assets>
/// and <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-assets-that-can-be-converted-into-bnb>
#[test]
fn a_debt_or_a_dust_balance_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        margin::rest_models::QueryLiquidationLoanResponse, "queryLiquidationLoan", ["/asset"];
        margin::rest_models::GetSmallLiabilityExchangeCoinListResponse, "getSmallLiabilityExchangeCoinList",
            ["/0/asset", "/0/liabilityAsset"];
        portfolio_margin_pro::rest_models::QueryPortfolioMarginProBankruptcyLoanAmountResponse,
            "queryPortfolioMarginProBankruptcyLoanAmount", ["/asset"];
        wallet::rest_models::DustConvertibleAssetsResponse, "dustConvertibleAssets", ["/details/0/asset"];
        wallet::rest_models::GetAssetsThatCanBeConvertedIntoBnbResponse, "getAssetsThatCanBeConvertedIntoBnb",
            ["/details/0/asset"];
    }
}

/// This exchange information cannot be asked for one contract:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#exchange-information>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/market-data#exchange-information>,
/// and that of Options and Alpha.
#[test]
fn a_whole_listing_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        usdm::rest_models::ExchangeInformationResponse, "exchangeInformation",
            ["/assets/0/asset", "/symbols/0/baseAsset", "/symbols/0/quoteAsset", "/symbols/0/marginAsset"];
        coinm::rest_models::ExchangeInformationResponse, "exchangeInformation",
            ["/symbols/0/baseAsset", "/symbols/0/quoteAsset", "/symbols/0/marginAsset"];
        options::rest_models::ExchangeInformationResponse, "exchangeInformation",
            ["/optionContracts/0/baseAsset", "/optionContracts/0/quoteAsset", "/optionContracts/0/settleAsset",
             "/optionAssets/0/name", "/optionSymbols/0/quoteAsset"];
        alpha::rest_models::GetExchangeInfoResponse, "getExchangeInfo",
            ["/data/assets/0/asset", "/data/symbols/0/baseAsset", "/data/symbols/0/quoteAsset"];
    }
}

/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/market-data#get-delist-schedule>
/// and the other lists of that page.
#[test]
fn a_margin_list_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        margin::rest_models::GetAllMarginAssetsResponse, "getAllMarginAssets", ["/0/assetName"];
        margin::rest_models::CrossMarginCollateralRatioResponse, "crossMarginCollateralRatio", ["/0/assetNames/0"];
        margin::rest_models::GetDelistScheduleResponse, "getDelistSchedule", ["/0/crossMarginAssets/0"];
        margin::rest_models::GetListScheduleResponse, "getListSchedule", ["/0/crossMarginAssets/0"];
        margin::rest_models::GetMarginRestrictedAssetsResponse, "getMarginRestrictedAssets",
            ["/openLongRestrictedAsset/0", "/maxCollateralExceededAsset/0"];
        margin::rest_models::GetMarginAssetRiskBasedLiquidationRatioResponse,
            "getMarginAssetRiskBasedLiquidationRatio", ["/0/asset"];
    }
}

/// The requests of these lists can name neither an asset nor a contract:
/// <https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/market-data#query-order-quantity-precision-per-asset>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#query-limit-open-orders>,
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-copy-trading/api/rest-api/future-copy-trading#get-futures-lead-trading-symbol-whitelist>,
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/market-data#portfolio-margin-collateral-rate>,
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/market-data#tokenized-assets>,
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/trade#current-open-orders>
/// and <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-spot-asset-tags>
#[test]
fn every_other_list_without_a_filter_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        convert::rest_models::QueryOrderQuantityPrecisionPerAssetResponse,
            "queryOrderQuantityPrecisionPerAsset", ["/0/asset"];
        convert::rest_models::QueryLimitOpenOrdersResponse, "queryLimitOpenOrders",
            ["/list/0/fromAsset", "/list/0/toAsset"];
        copy_trading::rest_models::GetFuturesLeadTradingSymbolWhitelistResponse,
            "getFuturesLeadTradingSymbolWhitelist", ["/data/0/baseAsset", "/data/0/quoteAsset"];
        portfolio_margin_pro::rest_models::GetPortfolioMarginAssetLeverageResponse,
            "getPortfolioMarginAssetLeverage", ["/0/asset"];
        portfolio_margin_pro::rest_models::PortfolioMarginCollateralRateResponse,
            "portfolioMarginCollateralRate", ["/0/asset"];
        portfolio_margin_pro::rest_models::PortfolioMarginProTieredCollateralRateResponse,
            "portfolioMarginProTieredCollateralRate", ["/0/asset"];
        portfolio_margin_pro::rest_models::GetPortfolioMarginTieredCollateralRatesResponse,
            "getPortfolioMarginTieredCollateralRates", ["/0/asset"];
        stocks::rest_models::TokenizedAssetsResponse, "tokenizedAssets", ["/0/assetCode"];
        stocks::rest_models::CurrentOpenOrdersResponse, "currentOpenOrders", ["/0/quote"];
        wallet::rest_models::GetSpotAssetTagsResponse, "getSpotAssetTags", ["/0/assetCode"];
    }
}

/// A page of these histories can be narrowed by time, page or account, and not by asset. The
/// request of Wallet's transfer history names a contract only for an isolated margin account. One
/// repayment with an odd asset must not hide whether another, still `PENDING`, was settled:
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-liquidation-loan-repay-history>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#get-small-liability-exchange-history>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#get-convert-trade-history>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dustlog>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-universal-transfer-history>
/// and the same kinds of reads of the other products.
#[test]
fn a_history_without_a_filter_arrives_with_any_asset() {
    replies_keep_an_odd_asset! {
        algo::rest_models::QuerySubOrdersFutureAlgoResponse, "querySubOrdersFutureAlgo", ["/subOrders/0/feeAsset"];
        algo::rest_models::QuerySubOrdersSpotAlgoResponse, "querySubOrdersSpotAlgo", ["/subOrders/0/feeAsset"];
        convert::rest_models::GetConvertTradeHistoryResponse, "getConvertTradeHistory",
            ["/list/0/fromAsset", "/list/0/toAsset"];
        margin::rest_models::GetSmallLiabilityExchangeHistoryResponse, "getSmallLiabilityExchangeHistory",
            ["/rows/0/asset", "/rows/0/targetAsset"];
        margin::rest_models::QueryLiquidationLoanRepayHistoryResponse, "queryLiquidationLoanRepayHistory",
            ["/rows/0/asset"];
        portfolio_margin::rest_models::QueryUserNegativeBalanceAutoExchangeRecordResponse,
            "queryUserNegativeBalanceAutoExchangeRecord", ["/rows/0/details/0/asset"];
        portfolio_margin_pro::rest_models::QueryPortfolioMarginProBankruptcyLoanRepayHistoryResponse,
            "queryPortfolioMarginProBankruptcyLoanRepayHistory", ["/rows/0/asset"];
        stocks::rest_models::TokenizedConvertHistoryResponse, "tokenizedConvertHistory",
            ["/rows/0/tokenizedAsset", "/rows/0/underlyingAsset"];
        stocks::rest_models::CorporateActionRecordsResponse, "corporateActionRecords", ["/items/0/assetCode"];
        stocks::rest_models::BstocksCorporateActionRecordsResponse, "bstocksCorporateActionRecords",
            ["/items/0/assetCode"];
        sub_account::rest_models::QueryUniversalTransferHistoryResponse, "queryUniversalTransferHistory",
            ["/result/0/asset"];
        wallet::rest_models::DustlogResponse, "dustlog",
            ["/userAssetDribblets/0/userAssetDribbletDetails/0/fromAsset",
             "/userAssetDribblets/0/userAssetDribbletDetails/0/targetAsset"];
        wallet::rest_models::QueryUserUniversalTransferHistoryResponse, "queryUserUniversalTransferHistory",
            ["/rows/0/asset"];
    }
}

/// The venue has answered the request by then, and refusing the reply would hide its receipt, so
/// one odd asset must not make the outcome unknown. A liquidation loan repayment can still be
/// `PENDING`, and `success` states the result of a Portfolio Margin repayment:
/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#margin-account-repay-debt>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#liquidation-loan-repay>
/// and <https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-transfer>
#[test]
fn a_repayment_or_conversion_is_answered_with_any_asset() {
    replies_keep_an_odd_asset! {
        portfolio_margin::rest_models::MarginAccountRepayDebtResponse, "marginAccountRepayDebt",
            ["/asset", "/specifyRepayAssets/0"];
        margin::rest_models::LiquidationLoanRepayResponse, "liquidationLoanRepay", ["/asset"];
        margin::rest_models::MarginManualLiquidationResponse, "marginManualLiquidation",
            ["/asset", "/liabilityAsset"];
        wallet::rest_models::DustTransferResponse, "dustTransfer", ["/transferResult/0/fromAsset"];
        wallet::rest_models::DustConvertResponse, "dustConvert", ["/transferResult/0/fromAsset"];
    }
}

/// Binance lists assets whose names are not ASCII, and its pages show one among the restricted
/// assets. Only a statement that the type refuses is unreadable.
#[test]
fn an_asset_is_named_exactly_as_listed() {
    let mut sent = reply("margin", "getMarginRestrictedAssets");
    let last = sent["openLongRestrictedAsset"].as_array().unwrap().len() - 1;
    assert_eq!(
        sent["openLongRestrictedAsset"][last],
        "\u{5e01}\u{5b89}\u{4eba}\u{751f}"
    );
    sent["openLongRestrictedAsset"][0] = json!("");
    let listed: margin::rest_models::GetMarginRestrictedAssetsResponse =
        serde_json::from_value(sent.clone()).unwrap();
    for (index, stated) in listed.open_long_restricted_asset.iter().enumerate() {
        let sent = (index > 0).then(|| sent["openLongRestrictedAsset"][index].as_str().unwrap());
        assert_eq!(stated.named().map(binance_client::Asset::as_str), sent);
    }
}

/// The answer about one order refuses an asset that is no identity, and so does a page of history
/// or of market data whose request can name an asset or a contract.
#[test]
fn every_other_reply_refuses_an_asset_without_an_identity() {
    fn refuses<T: DeserializeOwned>(sent: &Value, pointer: &str) {
        for (statement, read) in [
            (json!("USDT"), true),
            (json!("\u{5e01}\u{5b89}\u{4eba}\u{751f}"), true),
            (json!(""), false),
            (json!("line\nbreak"), false),
            (json!(7), false),
        ] {
            let mut changed = sent.clone();
            *changed.pointer_mut(pointer).unwrap() = statement.clone();
            let decoded = serde_json::from_value::<T>(changed);
            assert_eq!(decoded.is_ok(), read, "{pointer} {statement}");
        }
    }
    macro_rules! refuse {
        ($($product:ident::$models:ident::$reply:ident, $operation:literal, [$($pointer:literal),+];)+) => {$(
            let sent = reply(stringify!($product), $operation);
            $(refuses::<$product::$models::$reply>(&sent, $pointer);)+
        )+};
    }
    refuse! {
        usdm::rest_models::GetIncomeHistoryResponse, "getIncomeHistory", ["/0/asset"];
        usdm::rest_models::ListAllConvertPairsResponse, "listAllConvertPairs", ["/0/fromAsset", "/0/toAsset"];
        usdm::rest_models::OrderStatusResponse, "orderStatus", ["/fromAsset", "/toAsset"];
        usdm::rest_models::CompositeIndexSymbolInformationResponse, "compositeIndexSymbolInformation",
            ["/0/baseAssetList/0/baseAsset", "/0/baseAssetList/0/quoteAsset"];
        usdm::rest_models::QueryInsuranceFundBalanceSnapshotResponse, "queryInsuranceFundBalanceSnapshot",
            ["/assets/0/asset"];
        usdm::rest_models::ClassicPortfolioMarginAccountInformationResponse,
            "classicPortfolioMarginAccountInformation", ["/asset"];
        usdm::rest_models::AccountTradeListResponse, "accountTradeList", ["/0/commissionAsset", "/0/marginAsset"];
        usdm::rest_models::GetPositionMarginChangeHistoryResponse, "getPositionMarginChangeHistory", ["/0/asset"];
        spot::rest_models::MyAllocationsResponse, "myAllocations", ["/0/commissionAsset"];
        spot::ws_models::MyAllocationsResponse, "myAllocations", ["/0/commissionAsset"];
    }
    // This list is a map by asset, and a name without an identity is no key.
    for (name, read) in [("USDT", true), ("", false), ("line\nbreak", false)] {
        let sent = json!({"assets": {"BTC": "1", name: "2"}, "updateTime": 1});
        let inventory = serde_json::from_value::<
            margin::rest_models::QueryMarginAvailableInventoryResponse,
        >(sent);
        assert_eq!(inventory.is_ok(), read, "{name:?}");
    }
    let mut replaced = reply("spot", "orderCancelReplace");
    replaced["newOrderResponse"]["fills"] = json!([
        {"price": "1", "qty": "1", "commission": "0", "commissionAsset": "BNB", "tradeId": 1}
    ]);
    // The refused leg of a cancel-replace stays in the reply as sent.
    refuses::<spot::rest_models::OrderCancelReplaceResponseNewOrderResponseValue>(
        &replaced["newOrderResponse"],
        "/fills/0/commissionAsset",
    );
    replaced["newOrderResponse"]["fills"][0]["commissionAsset"] = json!("");
    macro_rules! keeps_the_leg {
        ($($models:ident)+) => {$(
            let reply: spot::$models::OrderCancelReplaceResponse =
                serde_json::from_value(replaced.clone()).unwrap();
            assert!(matches!(reply.cancel_response, spot::wire::BatchResult::Success(_)));
            assert_eq!(reply.new_order_result, "SUCCESS");
            let Some(spot::wire::BatchResult::Unknown(leg)) = reply.new_order_response else {
                panic!("the leg must be kept");
            };
            assert_eq!(*leg.as_value(), replaced["newOrderResponse"]);
        )+};
    }
    keeps_the_leg!(rest_models ws_models);
}

/// The example of the page prints the commission asset of a report without a commission as text:
/// <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/ws-streams/~schemas#executionreport>
/// and <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/ws-streams/~schemas#executionreport>
#[test]
fn a_commission_asset_printed_as_null_is_absent() {
    let margin_report = read_as::<margin::stream_models::ExecutionReportEvent>;
    let portfolio_report = read_as::<portfolio_margin::stream_models::ExecutionReportEvent>;
    for (product, read) in [
        ("margin", margin_report as fn(Value) -> Value),
        ("portfolio_margin", portfolio_report),
    ] {
        let sent = event(product, "executionReport");
        let stated = |asset: Value| {
            let mut sent = sent.clone();
            sent["N"] = asset;
            read(sent)["N"].clone()
        };
        for absent in [json!("null"), Value::Null] {
            assert_eq!(stated(absent), Value::Null, "{product}");
        }
        // Only the printed text is absent. An asset of a similar name is still that asset, and
        // what is no asset is still kept as sent.
        for kept in ["BNB", "NULL", "Null", "nullx", ""] {
            assert_eq!(stated(json!(kept)), json!(kept), "{product}");
        }
        assert_eq!(stated(json!(7)), json!(7), "{product}");
    }
    // The page of this event prints an asset, so the text is not read as absent there.
    let mut futures = event("portfolio_margin", "orderTradeUpdate");
    futures["o"]["N"] = json!("null");
    let read = read_as::<portfolio_margin::stream_models::OrderTradeUpdateEvent>(futures);
    assert_eq!(read["o"]["N"], "null");
}

/// The answer to a request for a download link, with one statement added.
fn link(field: &str, statement: Value) -> Value {
    let mut sent = json!({
        "downloadId": "545923594199212032", "status": "completed",
        "url": "https://example.invalid/history", "notified": true,
        "expirationTimestamp": 1_645_009_771_000_i64,
    });
    sent[field] = statement;
    sent
}

/// The pages declare text and print "null" as its only example, and the COIN-M page describes
/// "Whether the record is expired.", so a boolean may arrive as well:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/account#get-futures-order-history-download-link-by-id>
#[test]
fn a_download_link_arrives_with_any_documented_state_of_expiry() {
    macro_rules! states {
        ($($product:ident::$reply:ident)+) => {$(
            let read = |statement| {
                serde_json::from_value::<$product::rest_models::$reply>(link("isExpired", statement))
                    .map(|link| (link.is_expired, link.url.unwrap().as_str().to_owned()))
            };
            for (statement, state) in [
                (json!("null"), None),
                (Value::Null, None),
                (json!(true), Some("true")),
                (json!(false), Some("false")),
                (json!("true"), Some("true")),
                (json!("Expired"), Some("Expired")),
            ] {
                let (stated, url) = read(statement.clone()).unwrap();
                assert_eq!(stated.as_deref(), state, "{} {statement}", stringify!($reply));
                assert_eq!(url, "https://example.invalid/history");
            }
            for malformed in [json!(1), json!([true]), json!({"expired": true})] {
                assert!(read(malformed).is_err(), stringify!($reply));
            }
        )+};
    }
    states! {
        usdm::GetFuturesOrderHistoryDownloadLinkByIdResponse
        usdm::GetFuturesTradeDownloadLinkByIdResponse
        usdm::GetFuturesTransactionHistoryDownloadLinkByIdResponse
        coinm::GetFuturesOrderHistoryDownloadLinkByIdResponse
        coinm::GetFuturesTradeDownloadLinkByIdResponse
        coinm::GetFuturesTransactionHistoryDownloadLinkByIdResponse
        portfolio_margin::GetUmFuturesOrderDownloadLinkByIdResponse
        portfolio_margin::GetUmFuturesTradeDownloadLinkByIdResponse
        portfolio_margin::GetUmFuturesTransactionDownloadLinkByIdResponse
        portfolio_margin::GetCmFuturesOrderDownloadLinkByIdResponse
        portfolio_margin::GetCmFuturesTradeDownloadLinkByIdResponse
        portfolio_margin::GetCmFuturesTransactionDownloadLinkByIdResponse
    }
}

/// <https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-um-futures-order-download-link-by-id>
#[test]
fn a_portfolio_margin_link_printed_as_null_is_absent() {
    macro_rules! links {
        ($($reply:ident)+) => {$(
            let read = |statement| {
                serde_json::from_value::<portfolio_margin::rest_models::$reply>(link("s3Link", statement))
                    .map(|link| link.s3_link.map(|link| link.as_str().to_owned()))
            };
            let address = "https://example.invalid/s3";
            assert_eq!(read(json!("null")).unwrap(), None);
            assert_eq!(read(Value::Null).unwrap(), None);
            assert_eq!(read(json!(address)).unwrap().as_deref(), Some(address));
            assert!(read(json!(7)).is_err());
        )+};
    }
    links! {
        GetUmFuturesOrderDownloadLinkByIdResponse
        GetUmFuturesTradeDownloadLinkByIdResponse
        GetUmFuturesTransactionDownloadLinkByIdResponse
        GetCmFuturesOrderDownloadLinkByIdResponse
        GetCmFuturesTradeDownloadLinkByIdResponse
        GetCmFuturesTransactionDownloadLinkByIdResponse
    }
}
