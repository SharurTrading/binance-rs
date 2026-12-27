// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Sub-account transfers keep native accounts, exact amounts and a settling identity.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::{
    Asset, Budgets, Credentials, Decimal, Error, Outcome, Symbol, WeightPools,
    sub_account::{
        self, AccountEmail, ClientTransferId,
        enums::AccountType::{
            self, Alpha, CoinFuture, IsolatedMargin, Margin, Spot, Unknown, UsdtFuture,
        },
        rest_requests::{
            QuerySubAccountAssetsV4, QuerySubAccountFuturesAccountV2, QuerySubAccountList,
            QueryUniversalTransferHistory, UniversalTransfer,
        },
    },
};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

const PATH: &str = "/sapi/v1/sub-account/universalTransfer";

fn config() -> sub_account::Config {
    sub_account::Config::with_pools(&WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap())
}

fn client(fixture: &HttpFixture) -> sub_account::RestClient {
    sub_account::RestClient::new(config().rest_url(&fixture.url).unwrap()).unwrap()
}

fn email(value: &str) -> AccountEmail {
    AccountEmail::new(value).unwrap()
}

fn transfer_id() -> ClientTransferId {
    ClientTransferId::new("0199f3c2-transfer").unwrap()
}

fn base(from: AccountType, to: AccountType) -> UniversalTransfer {
    UniversalTransfer::new()
        .from_account_type(from)
        .to_account_type(to)
        .client_tran_id(transfer_id())
        .asset(Asset::new("USDT").unwrap())
        .amount(Decimal::new(123_456_789, 8))
}

/// Sub-account futures to the master's Spot account.
fn transfer() -> UniversalTransfer {
    base(UsdtFuture, Spot)
        .from_email(email("sub@test.com"))
        .build()
        .unwrap()
}

/// The history read that settles [`transfer`].
fn settling() -> QueryUniversalTransferHistory {
    QueryUniversalTransferHistory::new()
        .client_tran_id(transfer_id())
        .from_email(email("sub@test.com"))
        .build()
        .unwrap()
}

#[tokio::test]
async fn sub_account_list_reports_only_what_binance_lists() {
    let mut fixture = HttpFixture::new(
        200,
        "",
        r#"{"subAccounts":[{"subUserId":123456,"email":"sub@test.com","remark":"swing","isFreeze":false,"createTime":1544433328000,"isManagedSubAccount":true,"isAssetManagementSubAccount":false},{"email":"frozen@test.com","isFreeze":true}]}"#,
        None,
        false,
    )
    .await;
    let request = QuerySubAccountList::new()
        .is_freeze(false)
        .page(2)
        .limit(200)
        .build()
        .unwrap();
    let list = client(&fixture)
        .query_sub_account_list(&request, deadline())
        .await
        .unwrap()
        .data
        .sub_accounts;
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].email.as_str(), "sub@test.com");
    assert_eq!(list[0].sub_user_id, Some(123_456));
    assert_eq!(list[0].is_managed_sub_account, Some(true));
    assert!(!list[0].is_freeze);
    assert_eq!(list[1].email.as_str(), "frozen@test.com");
    assert!(list[1].is_freeze);
    assert_eq!(list[1].is_managed_sub_account, None);
    assert!(!format!("{list:?}").contains("sub@test.com"));

    let sent = fixture.requests.recv().await.unwrap();
    assert!(sent.starts_with("GET /sapi/v1/sub-account/list?"));
    for native in ["isFreeze=false", "page=2", "limit=200", "signature="] {
        assert!(sent.contains(native), "missing {native}");
    }
    fixture.finish().await;
}

#[test]
fn list_and_history_pages_stay_inside_the_documented_limits() {
    assert!(QuerySubAccountList::new().limit(201).build().is_err());
    assert!(QuerySubAccountList::new().page(0).build().is_err());
    let history = QueryUniversalTransferHistory::new;
    assert!(history().limit(500).build().is_ok());
    assert!(history().limit(501).build().is_err());
}

#[tokio::test]
async fn signed_transfer_sends_native_accounts_exact_amount_and_caller_id_once() {
    let mut fixture = HttpFixture::new(
        200,
        "",
        r#"{"tranId":9007199254740993,"clientTranId":"0199f3c2-transfer"}"#,
        None,
        false,
    )
    .await;
    let request = base(Spot, IsolatedMargin)
        .to_email(email("sub@test.com"))
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .build()
        .unwrap();
    let receipt = client(&fixture)
        .universal_transfer(&request, deadline())
        .await
        .unwrap()
        .data;
    assert_eq!(receipt.tran_id, 9_007_199_254_740_993);
    assert_eq!(receipt.client_tran_id.as_deref(), Some("0199f3c2-transfer"));

    let sent = fixture.requests.recv().await.unwrap();
    assert!(sent.starts_with(&format!("POST {PATH}")));
    for native in [
        "toEmail=sub%40test.com",
        "fromAccountType=SPOT",
        "toAccountType=ISOLATED_MARGIN",
        "clientTranId=0199f3c2-transfer",
        "symbol=BTCUSDT",
        "asset=USDT",
        "amount=1.23456789",
        "signature=",
    ] {
        assert!(sent.contains(native), "missing {native}");
    }
    assert!(!sent.contains("fromEmail="));
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}

#[test]
fn transfer_routes_follow_the_documented_list() {
    // (from, to, fromEmail sent, toEmail sent, accepted)
    for (from, to, from_email, to_email, accepted) in [
        (Spot, Spot, false, false, false),
        (Spot, Spot, false, true, true),
        (Spot, Spot, true, true, true),
        (Spot, UsdtFuture, false, false, true),
        (Spot, CoinFuture, false, true, true),
        (CoinFuture, Spot, true, false, true),
        (UsdtFuture, UsdtFuture, true, true, false),
        (UsdtFuture, CoinFuture, true, true, false),
        (Spot, Margin, false, false, false),
        (Spot, Margin, false, true, true),
        (Margin, Spot, false, true, false),
        (Margin, Spot, true, false, true),
        (Margin, Margin, true, false, false),
        (Margin, Margin, true, true, true),
        (Alpha, Alpha, false, false, false),
        (Alpha, Alpha, false, true, true),
        (Alpha, Spot, true, true, false),
        (Spot, Unknown("OPTION".to_owned()), false, true, false),
    ] {
        let mut request = base(from.clone(), to.clone());
        if from_email {
            request = request.from_email(email("a@test.com"));
        }
        if to_email {
            request = request.to_email(email("b@test.com"));
        }
        assert_eq!(
            request.build().is_ok(),
            accepted,
            "{from:?} to {to:?}, from named {from_email}, to named {to_email}"
        );
    }
}

#[test]
fn isolated_margin_pair_is_sent_exactly_when_an_isolated_account_is_named() {
    let pair = || Symbol::new("BTCUSDT").unwrap();
    let out = |from| base(from, Spot).from_email(email("sub@test.com"));
    assert!(out(IsolatedMargin).symbol(pair()).build().is_ok());
    assert!(out(IsolatedMargin).build().is_err());
    assert!(out(Margin).symbol(pair()).build().is_err());
}

#[test]
fn transfer_needs_a_positive_amount_and_the_callers_own_id() {
    let request = || base(Spot, UsdtFuture);
    assert!(request().build().is_ok());
    assert!(request().amount(Decimal::ZERO).build().is_err());
    assert!(request().amount(Decimal::NEGATIVE_ONE).build().is_err());
    let without_id = UniversalTransfer::new()
        .from_account_type(Spot)
        .to_account_type(UsdtFuture)
        .asset(Asset::new("USDT").unwrap())
        .amount(Decimal::ONE);
    assert!(without_id.build().is_err());
    assert!(ClientTransferId::new("").is_err());
    assert!(AccountEmail::new("sub@test.com\n").is_err());
}

#[test]
fn history_takes_one_email_and_less_than_seven_days() {
    let history = QueryUniversalTransferHistory::new;
    let both = history()
        .from_email(email("a@test.com"))
        .to_email(email("b@test.com"));
    assert!(both.build().is_err());
    let interval = |end| {
        history()
            .start_time(1_700_000_000_000)
            .end_time(end)
            .build()
    };
    assert!(interval(1_700_604_799_999).is_ok());
    assert!(interval(1_700_604_800_000).is_err());
    assert!(interval(1_699_999_999_999).is_err());
}

#[tokio::test]
async fn a_lost_answer_is_settled_by_reading_with_the_same_id() {
    let mut lost = HttpFixture::new(200, "", r#"{"tranId":77"#, Some(100), false).await;
    let error = client(&lost)
        .universal_transfer(&transfer(), deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    let Error::Transport {
        client_order_ids, ..
    } = &error
    else {
        panic!("a truncated answer is a transport failure: {error:?}");
    };
    assert_eq!(client_order_ids["clientTranId"], "0199f3c2-transfer");
    assert!(
        lost.requests
            .recv()
            .await
            .unwrap()
            .starts_with(&format!("POST {PATH}"))
    );
    assert_eq!(lost.connections_accepted(), 1);
    lost.finish().await;

    let mut found = HttpFixture::new(
        200,
        "",
        r#"{"result":[{"tranId":77,"fromEmail":"sub@test.com","toEmail":"master@test.com","asset":"USDT","amount":"1.23456789","createTimeStamp":1700000001000,"fromAccountType":"USDT_FUTURE","toAccountType":"SPOT","status":"SUCCESS","clientTranId":"0199f3c2-transfer"}],"totalCount":1}"#,
        None,
        false,
    )
    .await;
    let history = client(&found)
        .query_universal_transfer_history(&settling(), deadline())
        .await
        .unwrap()
        .data;
    assert_eq!(history.total_count, Some(1));
    let row = &history.result[0];
    assert_eq!(row.tran_id, 77);
    assert_eq!(row.asset.as_str(), "USDT");
    assert_eq!(row.amount, Decimal::new(123_456_789, 8));
    assert_eq!(row.from_account_type, Some(UsdtFuture));
    assert_eq!(row.to_account_type, Some(Spot));
    assert_eq!(row.status, "SUCCESS");
    assert_eq!(row.client_tran_id.as_deref(), Some("0199f3c2-transfer"));

    let sent = found.requests.recv().await.unwrap();
    assert!(sent.starts_with(&format!("GET {PATH}?")));
    assert!(sent.contains("clientTranId=0199f3c2-transfer"));
    assert!(sent.contains("fromEmail=sub%40test.com"));
    found.finish().await;
}

#[tokio::test]
async fn history_without_its_rows_or_a_status_is_a_failed_read() {
    for body in [
        "{}",
        r#"{"result":[{"tranId":77,"asset":"USDT","amount":"1"}],"totalCount":1}"#,
        r#"{"result":[{"tranId":77,"asset":"USDT","amount":"NaN","status":"SUCCESS"}]}"#,
    ] {
        let fixture = HttpFixture::new(200, "", body, None, false).await;
        let error = client(&fixture)
            .query_universal_transfer_history(&settling(), deadline())
            .await
            .unwrap_err();
        assert_eq!(error.outcome(), Some(Outcome::ReadFailed), "{body}");
        fixture.finish().await;
    }
}

#[tokio::test]
async fn an_answer_without_a_transfer_id_does_not_confirm_the_transfer() {
    let fixture = HttpFixture::new(200, "", "{}", None, false).await;
    let error = client(&fixture)
        .universal_transfer(&transfer(), deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn refusals_match_the_pinned_error_code_page() {
    let page: serde_json::Value =
        serde_json::from_str(include_str!("../schema/sub-account-error-codes.json")).unwrap();
    for (field, status, expected) in [
        ("definitive", 400, Outcome::Rejected),
        ("definitive", 503, Outcome::Unknown),
        ("never_definitive", 400, Outcome::Unknown),
    ] {
        for entry in page[field].as_array().unwrap() {
            let code = entry["code"].as_i64().unwrap();
            let body = format!("{{\"code\":{code}}}");
            let fixture = HttpFixture::new(status, "", &body, None, false).await;
            let error = client(&fixture)
                .universal_transfer(&transfer(), deadline())
                .await
                .unwrap_err();
            assert_eq!(error.outcome(), Some(expected), "HTTP {status} code {code}");
            assert_eq!(fixture.connections_accepted(), 1);
            fixture.finish().await;
        }
    }
}

#[tokio::test]
async fn a_transfer_is_refused_unsent_when_either_reported_limit_is_used_up() {
    // One transfer costs 1 of the address limit and 360 of the account limit.
    for (header, sent) in [
        ("X-SAPI-USED-UID-WEIGHT-1M: 179640\r\n", 2),
        ("X-SAPI-USED-UID-WEIGHT-1M: 179641\r\n", 1),
        ("X-SAPI-USED-IP-WEIGHT-1M: 11999\r\n", 2),
        ("X-SAPI-USED-IP-WEIGHT-1M: 12000\r\n", 1),
    ] {
        let fixture = HttpFixture::new(200, header, r#"{"tranId":1}"#, None, false).await;
        let client = sub_account::RestClient::new(
            config()
                .budgets(Budgets::sapi().unwrap())
                .rest_url(&fixture.url)
                .unwrap(),
        )
        .unwrap();
        for _ in 0..sent {
            client
                .universal_transfer(&transfer(), deadline())
                .await
                .unwrap();
        }
        let error = client
            .universal_transfer(&transfer(), deadline())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Admission { .. }), "{header}");
        assert_eq!(error.outcome(), Some(Outcome::NotSent), "{header}");
        assert_eq!(fixture.connections_accepted(), sent, "{header}");
        fixture.finish().await;
    }
}

#[tokio::test]
async fn sub_account_spot_and_futures_balances_show_what_can_be_transferred() {
    let mut spot = HttpFixture::new(
        200,
        "X-SAPI-USED-UID-WEIGHT-1M: 180000\r\n",
        r#"{"balances":[{"freeze":"0","withdrawing":"0","asset":"ADA","free":"10000.000000000000000001","locked":"5"}]}"#,
        None,
        false,
    )
    .await;
    let request = QuerySubAccountAssetsV4::new()
        .email(email("sub@test.com"))
        .build()
        .unwrap();
    let spot_client = client(&spot);
    let assets = spot_client
        .query_sub_account_assets_v4(&request, deadline())
        .await
        .unwrap()
        .data;
    assert_eq!(assets.balances[0].asset.as_str(), "ADA");
    assert_eq!(
        assets.balances[0].free,
        Decimal::from_str_exact("10000.000000000000000001").unwrap()
    );
    assert_eq!(assets.balances[0].locked, Decimal::from(5));
    // This read is charged to the account limit, which the reply reported used up.
    assert!(matches!(
        spot_client
            .query_sub_account_assets_v4(&request, deadline())
            .await,
        Err(Error::Admission { .. })
    ));
    let sent = spot.requests.recv().await.unwrap();
    assert!(sent.starts_with("GET /sapi/v4/sub-account/assets?"));
    assert!(sent.contains("email=sub%40test.com"));
    spot.finish().await;

    let mut futures = HttpFixture::new(
        200,
        "",
        r#"{"deliveryAccountResp":{"email":"sub@test.com","assets":[{"asset":"BTC","maxWithdrawAmount":"0.88308000","walletBalance":"0.9"}]}}"#,
        None,
        false,
    )
    .await;
    let request = QuerySubAccountFuturesAccountV2::new()
        .email(email("sub@test.com"))
        .futures_type(2)
        .build()
        .unwrap();
    let account = client(&futures)
        .query_sub_account_futures_account_v2(&request, deadline())
        .await
        .unwrap()
        .data;
    assert!(account.future_account_resp.is_none());
    let asset = &account.delivery_account_resp.unwrap().assets[0];
    assert_eq!(asset.asset.as_str(), "BTC");
    assert_eq!(asset.max_withdraw_amount, Decimal::new(88_308, 5));
    assert_eq!(asset.wallet_balance, Decimal::new(9, 1));
    let sent = futures.requests.recv().await.unwrap();
    assert!(sent.starts_with("GET /sapi/v2/sub-account/futures/account?"));
    assert!(sent.contains("futuresType=2"));
    futures.finish().await;
    assert!(
        QuerySubAccountFuturesAccountV2::new()
            .email(email("sub@test.com"))
            .futures_type(3)
            .build()
            .is_err()
    );
}
