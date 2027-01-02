// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Wallet keeps asset/network evidence and uses endpoint-specific SAPI scopes.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared fixture helpers")]
mod support;
use binance_client::{
    AccountKey, Asset, Credentials, Decimal, Error, Outcome, WeightPools, wallet,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use support::{FixedClock, HttpFixture, deadline};
fn config() -> wallet::Config {
    wallet::Config::with_pools(&binance_client::WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
}
struct ManualClock(AtomicU64);
impl ManualClock {
    fn set(&self, millis: u64) {
        self.0.store(millis, Ordering::SeqCst);
    }
}
impl binance_client::Clock for ManualClock {
    fn now_millis(&self) -> Result<u64, Error> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}
#[test]
fn asset_evidence_is_required_and_exact() {
    let row: wallet::rest_models::UserAssetResponseItem = serde_json::from_str(r#"{"asset":"BTC","free":"0.123456789123456789","locked":"0.1","freeze":"0","withdrawing":"0","ipoable":"0"}"#).unwrap();
    assert_eq!(row.asset.as_str(), Some("BTC"));
    assert_eq!(
        row.free,
        Decimal::from_str_exact("0.123456789123456789").unwrap()
    );
    assert!(
        serde_json::from_str::<wallet::rest_models::UserAssetResponseItem>(
            r#"{"free":"0","locked":"0"}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<wallet::rest_models::UserAssetResponseItem>(
            r#"{"asset":"BTC","free":"NaN","locked":"0"}"#
        )
        .is_err()
    );
}
#[tokio::test]
async fn withdrawal_history_retains_read_only_reconciliation_and_redacts_destination() {
    let mut fixture = HttpFixture::new(
        200,
        "",
        r#"[{"coin":"BTC","amount":"0.125","withdrawOrderId":"caller-history","address":"synthetic-destination","txId":"synthetic-transaction"}]"#,
        None,
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let request = wallet::rest_requests::WithdrawHistory::new()
        .withdraw_order_id(wallet::WithdrawalId::new("caller-history").unwrap())
        .build()
        .unwrap();
    let response = client.withdraw_history(&request, deadline()).await.unwrap();
    assert_eq!(response.data[0].coin.as_str(), "BTC");
    assert_eq!(response.data[0].amount, Decimal::new(125, 3));
    assert_eq!(
        response.data[0]
            .withdraw_order_id
            .as_ref()
            .unwrap()
            .as_str(),
        "caller-history"
    );
    let debug = format!("{:?}", response.data);
    assert!(!debug.contains("synthetic-destination"));
    assert!(!debug.contains("synthetic-transaction"));
    let request = fixture.requests.recv().await.unwrap();
    assert!(request.starts_with("GET /sapi/v1/capital/withdraw/history?"));
    assert!(request.contains("withdrawOrderId=caller-history"));
    fixture.finish().await;
}
#[tokio::test]
async fn a_withdrawal_waiting_for_a_top_up_is_named_and_can_be_filtered() {
    use wallet::enums::WithdrawStatus;
    let filter =
        wallet::rest_requests::WithdrawHistory::new().status(WithdrawStatus::PendingTopUp.value());
    let mut capital = HttpFixture::new(
        200,
        "",
        r#"[{"id":"w1","coin":"BTC","amount":"0.1","status":7},{"id":"w2","coin":"BTC","amount":"0.1","status":1}]"#,
        None,
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&capital.url).unwrap()).unwrap();
    let rows = client
        .withdraw_history(&filter, deadline())
        .await
        .unwrap()
        .data;
    assert_eq!(rows[0].status, Some(WithdrawStatus::PendingTopUp));
    assert_eq!(rows[1].status, Some(WithdrawStatus::Cancelled));
    let sent = capital.requests.recv().await.unwrap();
    assert!(sent.contains("status=7&"), "{sent}");
    capital.finish().await;

    let local = HttpFixture::new(
        200,
        "",
        r#"[{"id":"w1","trId":3,"coin":"BTC","amount":"0.1","withdrawalStatus":7},{"trId":4,"coin":"BTC","amount":"0.1"}]"#,
        None,
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&local.url).unwrap()).unwrap();
    let first = client
        .withdraw_history_v1(&wallet::rest_requests::WithdrawHistoryV1::new(), deadline())
        .await
        .unwrap()
        .data;
    let second = client
        .withdraw_history_v2(&wallet::rest_requests::WithdrawHistoryV2::new(), deadline())
        .await
        .unwrap()
        .data;
    // Binance states this status for withdrawals made over the API only.
    assert_eq!(
        first
            .iter()
            .map(|row| &row.withdrawal_status)
            .collect::<Vec<_>>(),
        [&Some(WithdrawStatus::PendingTopUp), &None]
    );
    assert_eq!(
        second
            .iter()
            .map(|row| &row.withdrawal_status)
            .collect::<Vec<_>>(),
        [&Some(WithdrawStatus::PendingTopUp), &None]
    );
    local.finish().await;
}
#[tokio::test]
async fn p2p_funds_are_a_signed_read_with_exact_amounts() {
    let mut venue = HttpFixture::new(
        200,
        "",
        r#"[{"asset":"USDT","free":"100.000000000000000001","locked":"0","freeze":"2","withdrawing":"3","btcValuation":"0.001"}]"#,
        None,
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&venue.url).unwrap()).unwrap();
    let request = wallet::rest_requests::P2pFundsWallet::new()
        .asset(Asset::new("USDT").unwrap())
        .need_btc_valuation(true);
    let reply = client.p2p_funds_wallet(&request, deadline()).await.unwrap();
    let [row] = reply.data.as_slice() else {
        panic!("one asset")
    };
    assert_eq!(row.asset.as_str(), Some("USDT"));
    assert_eq!(
        row.free,
        Decimal::from_str_exact("100.000000000000000001").unwrap()
    );
    assert_eq!(row.locked, Decimal::ZERO);
    assert_eq!(row.freeze, Some(Decimal::from(2)));
    assert_eq!(row.withdrawing, Some(Decimal::from(3)));
    assert_eq!(row.btc_valuation, Some(Decimal::new(1, 3)));
    let sent = venue.requests.recv().await.unwrap();
    assert!(sent.starts_with("GET /sapi/v1/asset/get-p2p-asset?"));
    for part in ["asset=USDT", "needBtcValuation=true", "signature="] {
        assert!(sent.contains(part), "missing {part}: {sent}");
    }
    venue.finish().await;
}
#[tokio::test]
async fn p2p_funds_without_a_wallet_are_empty_and_a_broken_balance_is_refused() {
    let request = wallet::rest_requests::P2pFundsWallet::new();
    let unopened = HttpFixture::new(200, "", "[]", None, false).await;
    let client = wallet::RestClient::new(config().rest_url(&unopened.url).unwrap()).unwrap();
    let reply = client.p2p_funds_wallet(&request, deadline()).await.unwrap();
    assert_eq!(reply.data, Vec::new());
    unopened.finish().await;
    for row in [
        r#"{"free":"1","locked":"0"}"#,
        r#"{"asset":"USDT","locked":"0"}"#,
        r#"{"asset":"USDT","free":"1"}"#,
        r#"{"asset":"USDT","free":"NaN","locked":"0"}"#,
    ] {
        let broken = HttpFixture::new(200, "", &format!("[{row}]"), None, false).await;
        let client = wallet::RestClient::new(config().rest_url(&broken.url).unwrap()).unwrap();
        let error = client
            .p2p_funds_wallet(&request, deadline())
            .await
            .unwrap_err();
        assert_eq!(error.outcome(), Some(Outcome::ReadFailed), "{row}");
        broken.finish().await;
    }
}
#[tokio::test]
async fn p2p_funds_spend_one_ip_weight_shared_by_every_account() {
    let venue = HttpFixture::new(
        200,
        "X-SAPI-USED-IP-WEIGHT-1M: 11999\r\n",
        "[]",
        None,
        false,
    )
    .await;
    let pools = WeightPools::new();
    let first = account_client(&venue, &pools, "account-one");
    let second = account_client(&venue, &pools, "account-two");
    let request = wallet::rest_requests::P2pFundsWallet::new();
    first.p2p_funds_wallet(&request, deadline()).await.unwrap();
    // 11,999 of 12,000 are spent, so exactly one more read of weight 1 fits.
    second.p2p_funds_wallet(&request, deadline()).await.unwrap();
    for client in [&first, &second] {
        let error = client
            .p2p_funds_wallet(&request, deadline())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Admission { .. }), "{error:?}");
        assert_eq!(error.outcome(), Some(Outcome::NotSent));
    }
    // The Funding wallet is another endpoint with a counter of its own.
    first
        .funding_wallet(&wallet::rest_requests::FundingWallet::new(), deadline())
        .await
        .unwrap();
    assert_eq!(venue.connections_accepted(), 3);
    venue.finish().await;
}
#[tokio::test]
async fn endpoint_weight_headers_survive_truncated_transfer_without_retry() {
    let fixture = HttpFixture::new(
        200,
        "X-SAPI-USED-UID-WEIGHT-1M: 180000\r\n",
        r#"{"id":"venue-id"}"#,
        Some(100),
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let request = wallet::rest_requests::UserUniversalTransfer::new()
        .type_value("MAIN_UMFUTURE")
        .asset(Asset::new("BTC").unwrap())
        .amount(Decimal::ONE)
        .build()
        .unwrap();
    let error = client
        .user_universal_transfer(&request, deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    let Error::Transport {
        meta: Some(meta),
        client_order_ids,
        ..
    } = error
    else {
        panic!("transport evidence")
    };
    assert_eq!(meta.rates.counters["x-sapi-used-uid-weight-1m"], 180_000);
    assert!(client_order_ids.is_empty());
    assert!(matches!(
        client
            .clone()
            .user_universal_transfer(&request, deadline())
            .await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}
#[tokio::test]
async fn withdraw_history_per_second_cap_is_derived_from_the_pinned_interval() {
    // Pinned evidence (schema x-requests-per-second, snapshot-checked): the
    // endpoint page annotates its UID weight 18000 as "(10 requests per
    // second)", corroborated by the 2023-09-04 Wallet change log, while
    // general info's independent 180,000/minute UID budget binds the same
    // call at 10/minute. Admission enforces both documented budgets: exactly
    // ten reads fit inside one documented second, the eleventh is refused
    // without a wire send, and admission resumes only after the boundaries.
    let clock = Arc::new(ManualClock(AtomicU64::new(60_000)));
    let fixture = HttpFixture::new(200, "", "[]", None, false).await;
    let client = wallet::RestClient::new(
        wallet::Config::with_pools(&binance_client::WeightPools::new())
            .unwrap()
            .clock(clock.clone())
            .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
            .rest_url(&fixture.url)
            .unwrap(),
    )
    .unwrap();
    let request = wallet::rest_requests::WithdrawHistory::new();
    for _ in 0..10 {
        client.withdraw_history(&request, deadline()).await.unwrap();
    }
    let error = client
        .withdraw_history(&request, deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::NotSent));
    assert!(matches!(error, Error::Admission { .. }));
    assert_eq!(fixture.connections_accepted(), 10);
    // One documented second alone is not enough: the endpoint's 18000 weight
    // against the documented 180,000/minute UID budget holds until the minute
    // boundary passes, then admission resumes.
    clock.set(61_500);
    assert_eq!(
        client
            .withdraw_history(&request, deadline())
            .await
            .unwrap_err()
            .outcome(),
        Some(Outcome::NotSent)
    );
    assert_eq!(fixture.connections_accepted(), 10);
    clock.set(120_500);
    client.withdraw_history(&request, deadline()).await.unwrap();
    assert_eq!(fixture.connections_accepted(), 11);
    fixture.finish().await;
}
/// One account's Wallet client, drawing on `pools` and speaking to `venue`.
fn account_client(venue: &HttpFixture, pools: &WeightPools, account: &str) -> wallet::RestClient {
    wallet::RestClient::new(
        wallet::Config::with_pools_for_account(pools, &AccountKey::new(account))
            .unwrap()
            .clock(Arc::new(FixedClock(1_700_000_001_000)))
            .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
            .rest_url(&venue.url)
            .unwrap(),
    )
    .unwrap()
}
// Binance's sources disagree on this endpoint's scope. docs/wallet-coverage.md,
// "Travel Rule V2 withdrawal history weight", states the contract these three tests hold.
#[tokio::test]
async fn travel_rule_v2_history_spends_one_ip_weight_shared_by_every_account() {
    let venue = HttpFixture::new(
        200,
        "X-SAPI-USED-IP-WEIGHT-1M: 11999\r\n",
        "[]",
        None,
        false,
    )
    .await;
    let pools = WeightPools::new();
    let first = account_client(&venue, &pools, "account-one");
    let second = account_client(&venue, &pools, "account-two");
    let request = wallet::rest_requests::WithdrawHistoryV2::new();
    first
        .withdraw_history_v2(&request, deadline())
        .await
        .unwrap();
    // 11,999 of 12,000 are spent, so exactly one more read of weight 1 fits.
    second
        .withdraw_history_v2(&request, deadline())
        .await
        .unwrap();
    for client in [&first, &second] {
        let error = client
            .withdraw_history_v2(&request, deadline())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Admission { .. }), "{error:?}");
        assert_eq!(error.outcome(), Some(Outcome::NotSent));
    }
    assert_eq!(venue.connections_accepted(), 2);
    // V1 and the capital history are other endpoints with counters of their own.
    first
        .withdraw_history_v1(&wallet::rest_requests::WithdrawHistoryV1::new(), deadline())
        .await
        .unwrap();
    first
        .withdraw_history(&wallet::rest_requests::WithdrawHistory::new(), deadline())
        .await
        .unwrap();
    assert_eq!(venue.connections_accepted(), 4);
    venue.finish().await;
}
#[tokio::test]
async fn travel_rule_v2_history_is_not_charged_to_the_account() {
    let venue = HttpFixture::new(
        200,
        "X-SAPI-USED-UID-WEIGHT-1M: 180000\r\n",
        "[]",
        None,
        false,
    )
    .await;
    let client = account_client(&venue, &WeightPools::new(), "account-one");
    let request = wallet::rest_requests::WithdrawHistoryV2::new();
    for _ in 0..2 {
        let reply = client
            .withdraw_history_v2(&request, deadline())
            .await
            .unwrap();
        // The header that would show Binance counting by account reaches the caller.
        assert_eq!(
            reply.meta.rates.counters["x-sapi-used-uid-weight-1m"],
            180_000
        );
    }
    assert_eq!(venue.connections_accepted(), 2);
    venue.finish().await;
}
#[tokio::test]
async fn travel_rule_v2_history_obeys_a_refusal_counted_by_account() {
    let venue = HttpFixture::new(
        429,
        "X-SAPI-USED-UID-WEIGHT-1M: 180001\r\nRetry-After: 7\r\n",
        r#"{"code":-1003}"#,
        None,
        false,
    )
    .await;
    let client = account_client(&venue, &WeightPools::new(), "account-one");
    let request = wallet::rest_requests::WithdrawHistoryV2::new();
    let error = client
        .withdraw_history_v2(&request, deadline())
        .await
        .unwrap_err();
    let Error::Venue(failure) = error else {
        panic!("venue refusal")
    };
    assert_eq!(failure.status, 429);
    assert_eq!(failure.rates.counters["x-sapi-used-uid-weight-1m"], 180_001);
    let held = client
        .withdraw_history_v2(&request, deadline())
        .await
        .unwrap_err();
    assert!(
        matches!(held, Error::Admission { retry_after } if retry_after == Duration::from_secs(7)),
        "{held:?}"
    );
    assert_eq!(venue.connections_accepted(), 1);
    venue.finish().await;
}
#[tokio::test]
async fn read_post_is_read_failed_and_different_endpoint_has_own_budget() {
    let mut fixture = HttpFixture::new(
        503,
        "X-SAPI-USED-IP-WEIGHT-1M: 12000\r\n",
        r#"{"code":-1000}"#,
        None,
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let read = wallet::rest_requests::UserAsset::new();
    assert_eq!(
        client
            .user_asset(&read, deadline())
            .await
            .unwrap_err()
            .outcome(),
        Some(Outcome::ReadFailed)
    );
    assert!(matches!(
        client.clone().user_asset(&read, deadline()).await,
        Err(Error::Admission { .. })
    ));
    assert_eq!(
        client
            .account_info(&wallet::rest_requests::AccountInfo::new(), deadline())
            .await
            .unwrap_err()
            .outcome(),
        Some(Outcome::ReadFailed)
    );
    assert_eq!(fixture.connections_accepted(), 2);
    assert!(
        fixture
            .requests
            .recv()
            .await
            .unwrap()
            .starts_with("POST /sapi/v3/asset/getUserAsset")
    );
    fixture.finish().await;
}

#[tokio::test]
async fn wallet_quote_asset_is_explicit_request_provenance() {
    assert!(
        wallet::rest_requests::QueryUserWalletBalance::new()
            .build()
            .is_err()
    );
    let fixture = HttpFixture::new(
        200,
        "",
        r#"[{"walletName":"Spot","activate":true,"balance":"1.125"}]"#,
        None,
        false,
    )
    .await;
    let client = wallet::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let response = client
        .query_user_wallet_balance(
            &wallet::rest_requests::QueryUserWalletBalance::new()
                .quote_asset(Asset::new("ETH").unwrap())
                .build()
                .unwrap(),
            deadline(),
        )
        .await
        .unwrap();
    assert_eq!(response.data.quote_asset.as_str(), "ETH");
    assert_eq!(response.data.wallets[0].balance, Decimal::new(1125, 3));
    fixture.finish().await;
}
#[test]
fn isolated_transfer_requires_the_native_symbol_and_dust_assets_are_comma_encoded() {
    let request = wallet::rest_requests::UserUniversalTransfer::new()
        .type_value("ISOLATEDMARGIN_MARGIN")
        .asset(Asset::new("BTC").unwrap())
        .amount(Decimal::ONE);
    assert!(request.clone().build().is_err());
    assert!(
        request
            .from_symbol(binance_client::Symbol::new("BTCUSDT").unwrap())
            .build()
            .is_ok()
    );
    let assets =
        wallet::DustAssets::new(vec![Asset::new("BTC").unwrap(), Asset::new("ETH").unwrap()])
            .unwrap();
    let request = wallet::rest_requests::DustTransfer::new()
        .asset(assets)
        .build()
        .unwrap();
    assert_eq!(serde_json::to_value(request).unwrap()["asset"], "BTC,ETH");
}

#[test]
fn asset_details_are_keyed_by_arbitrary_asset_and_integer_fees_are_decimal() {
    let details:wallet::rest_models::AssetDetailResponse=serde_json::from_str(r#"{"SYNTHETIC":{"minWithdrawAmount":"0.00000001","withdrawFee":2,"depositStatus":true,"withdrawStatus":false}}"#).unwrap();
    assert_eq!(
        details[&Asset::new("SYNTHETIC").unwrap()].withdraw_fee,
        Some(Decimal::new(2, 0))
    );
}

#[tokio::test]
async fn dust_receipt_retains_caller_selected_target_asset() {
    let fixture=HttpFixture::new(200,"",r#"{"totalTransfered":"0.1","totalServiceCharge":"0.01","transferResult":[{"tranId":5,"fromAsset":"BTC","amount":"0.001","transferedAmount":"0.1","serviceChargeAmount":"0.01","operateTime":1700000001000}]}"#,None,false).await;
    let client = wallet::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let request = wallet::rest_requests::DustConvert::new()
        .asset(Asset::new("BTC").unwrap())
        .target_asset(Asset::new("ETH").unwrap())
        .client_id(binance_client::RequestId::new("caller-dust").unwrap())
        .build()
        .unwrap();
    let response = client.dust_convert(&request, deadline()).await.unwrap();
    assert_eq!(response.data.target_asset.as_str(), "ETH");
    assert_eq!(
        response.data.receipt.transfer_result.as_ref().unwrap()[0]
            .from_asset
            .as_str(),
        Some("BTC")
    );
    fixture.finish().await;
}

#[test]
fn capital_and_dividend_history_ranges_match_documented_boundaries() {
    let ninety_days = 7_776_000_000;
    for (span, accepted) in [
        (ninety_days - 1, true),
        (ninety_days, false),
        (ninety_days + 1, false),
    ] {
        assert_eq!(
            wallet::rest_requests::DepositHistory::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
        assert_eq!(
            wallet::rest_requests::WithdrawHistory::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
    }
    let seven_days = 604_800_000;
    for (span, accepted) in [
        (seven_days - 1, true),
        (seven_days, false),
        (seven_days + 1, false),
    ] {
        assert_eq!(
            wallet::rest_requests::WithdrawHistory::new()
                .withdraw_order_id(wallet::WithdrawalId::new("caller-history").unwrap())
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
    }
    let dividend_limit = 15_552_000_000;
    for (span, accepted) in [
        (dividend_limit - 1, true),
        (dividend_limit, true),
        (dividend_limit + 1, false),
    ] {
        assert_eq!(
            wallet::rest_requests::AssetDividendRecord::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
    }
    assert!(
        wallet::rest_requests::WithdrawHistory::new()
            .id_list((0..46).map(|n| n.to_string()).collect::<Vec<_>>().join(","))
            .build()
            .is_err()
    );
}

#[test]
fn native_network_identity_is_validated_without_inferring_asset() {
    assert!(wallet::Network::new("").is_err());
    assert!(wallet::Network::new("bad\nnetwork").is_err());
    let request = wallet::rest_requests::DepositAddress::new()
        .network(wallet::Network::new("SYNTHETIC_NETWORK").unwrap());
    assert_eq!(
        serde_json::to_value(request).unwrap()["network"],
        "SYNTHETIC_NETWORK"
    );
}

#[test]
fn snapshot_and_travel_rule_queries_enforce_their_native_history_windows() {
    let snapshot = wallet::rest_requests::DailyAccountSnapshot::new()
        .type_value("SPOT")
        .start_time(0);
    let thirty_days = 2_592_000_000;
    for (span, accepted) in [
        (thirty_days - 1, true),
        (thirty_days, false),
        (thirty_days + 1, false),
    ] {
        assert_eq!(snapshot.clone().end_time(span).build().is_ok(), accepted);
    }
    let ninety_days = 7_776_000_000;
    for (span, accepted) in [
        (ninety_days - 1, true),
        (ninety_days, false),
        (ninety_days + 1, false),
    ] {
        assert_eq!(
            wallet::rest_requests::WithdrawHistoryV1::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
        assert_eq!(
            wallet::rest_requests::WithdrawHistoryV2::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
    }
}

#[test]
fn travel_rule_deposits_and_withdrawal_ids_keep_documented_history_bounds() {
    let ninety_days = 7_776_000_000;
    for (span, accepted) in [
        (ninety_days - 1, true),
        (ninety_days, false),
        (ninety_days + 1, false),
    ] {
        assert_eq!(
            wallet::rest_requests::DepositHistoryTravelRule::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
        assert_eq!(
            wallet::rest_requests::DepositHistoryV2::new()
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
    }
    let seven_days = 604_800_000;
    for (span, accepted) in [
        (seven_days - 1, true),
        (seven_days, false),
        (seven_days + 1, false),
    ] {
        assert_eq!(
            wallet::rest_requests::WithdrawHistoryV2::new()
                .withdraw_order_id(wallet::WithdrawalId::new("caller-withdrawal").unwrap())
                .start_time(0)
                .end_time(span)
                .build()
                .is_ok(),
            accepted
        );
    }
}

#[tokio::test]
async fn invalid_history_window_is_refused_before_dispatch() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let client = wallet::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap();
    let request = wallet::rest_requests::DailyAccountSnapshot::new()
        .type_value("SPOT")
        .start_time(0)
        .end_time(2_592_000_000);
    let error = client
        .daily_account_snapshot(&request, deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::NotSent));
    assert_eq!(fixture.connections_accepted(), 0);
    fixture.finish().await;
}

#[test]
fn travel_rule_v2_withdrawal_identity_lists_follow_the_documented_bound() {
    let ids = (1..=46)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        wallet::rest_requests::WithdrawHistoryV2::new()
            .tr_id(ids.clone())
            .build()
            .is_err()
    );
    assert!(
        wallet::rest_requests::WithdrawHistoryV2::new()
            .tx_id(binance_client::SensitiveString::new(ids))
            .build()
            .is_err()
    );
    assert!(
        wallet::rest_requests::WithdrawHistoryV2::new()
            .tr_id("1,,2")
            .build()
            .is_err()
    );
}
