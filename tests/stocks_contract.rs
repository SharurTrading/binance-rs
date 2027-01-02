// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Stocks corporate actions, settlement wallets, order prices and completed closes.
//!
//! <https://developers.binance.com/en/docs/products/stocks/change-log>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::advanced_trading::stocks::{
    ClientOrderId, Config, RestClient,
    event_payloads::{Payload, decode},
    rest_models::{
        EquityOrderHistoryResponse, TokenizedConvertHistoryResponse, TokenizedConvertStatusResponse,
    },
    rest_requests::{PlaceEquityOrder, TokenizedMint, TokenizedRedeem},
    stream_models::PriceStreamEventRatesItem,
};
use binance_client::{Asset, Credentials, Decimal, Error, Symbol, WeightPools};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

fn client(venue: &HttpFixture) -> RestClient {
    let config = Config::with_pools(&WeightPools::new())
        .unwrap()
        .rest_url(&venue.url)
        .unwrap()
        .clock(Arc::new(FixedClock(1_796_100_000_000)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap());
    RestClient::new(config).unwrap()
}
fn decimal(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}
fn caller_id() -> ClientOrderId {
    ClientOrderId::new("0123456789abcdef0123456789abcdef").unwrap()
}

/// Binance states the same contract for the equity and the bStocks record.
macro_rules! corporate_actions {
    ($module:ident, $request:ident, $page:ident, $read:ident, $path:literal, $asset:literal) => {
        mod $module {
            use super::*;
            use binance_client::advanced_trading::stocks::{
                rest_models::$page as Page, rest_requests::$request as Read,
            };

            /// The documented field examples, beside a decrease of a kind not listed yet. Both changed at
            /// the same time, so only the ID orders them.
            fn documented_page() -> Value {
                json!({
                    "items": [
                        {"id": 123_457, "userId": 100_001, "assetCode": $asset,
                         "eventType": "FORWARD_SPLIT", "amount": "10.50000000",
                         "dbModifyTime": 1_795_593_600_000_i64},
                        {"id": 123_456, "userId": 100_001, "assetCode": $asset,
                         "eventType": "A_LATER_EVENT", "amount": "-0.123456789",
                         "dbModifyTime": 1_795_593_600_000_i64}
                    ],
                    "nextTime": 1_795_593_600_000_i64,
                    "nextId": 123_456
                })
            }
            async fn read(body: &Value, request: &Read) -> (Page, String) {
                let mut venue = HttpFixture::new(200, "", &body.to_string(), None, false).await;
                let page = client(&venue).$read(request, deadline()).await.unwrap().data;
                let wire = venue.requests.recv().await.unwrap();
                assert_eq!(venue.connections_accepted(), 1);
                venue.finish().await;
                (page, wire)
            }

            #[tokio::test]
            async fn a_signed_read_keeps_every_signed_change_and_its_asset() {
                let (page, wire) = read(&documented_page(), &Read::new().limit(2)).await;
                let query = wire
                    .strip_prefix(concat!("GET ", $path, "?"))
                    .and_then(|rest| rest.split_once(" HTTP/1.1"))
                    .unwrap()
                    .0;
                let (signed, signature) = query.rsplit_once("&signature=").unwrap();
                assert_eq!(signature.len(), 64);
                let mut sent: Vec<_> = signed.split('&').collect();
                sent.sort_unstable();
                assert_eq!(sent[0], "limit=2");
                assert!(sent.iter().all(|pair| !pair.starts_with("last")), "{sent:?}");
                let [split, later] = page.items.as_slice() else {
                    panic!("{page:?}")
                };
                assert_eq!(split.asset_code, Asset::new($asset).unwrap());
                assert_eq!(split.amount, decimal("10.5"));
                assert_eq!(later.amount, decimal("-0.123456789"));
                assert_eq!(later.event_type, "A_LATER_EVENT");
                assert_eq!(serde_json::to_value(&page).unwrap(), documented_page());
            }

            #[tokio::test]
            async fn the_returned_cursor_reads_the_next_page_until_none_is_returned() {
                let (first, _) = read(&documented_page(), &Read::new().limit(2)).await;
                let next = Read::new()
                    .limit(2)
                    .last_time(first.next_time.unwrap())
                    .last_id(first.next_id.unwrap());
                let (last, wire) = read(&json!({"items": []}), &next).await;
                assert!(wire.contains("lastTime=1795593600000&"), "{wire}");
                assert!(wire.contains("lastId=123456&"), "{wire}");
                assert_eq!(last.items, []);
                assert_eq!((last.next_time, last.next_id), (None, None));
            }

            #[tokio::test]
            async fn half_a_cursor_or_an_undocumented_bound_is_refused_before_sending() {
                let first = || Read::new().limit(20);
                assert!(first().last_time(0).last_id(1).build().is_ok());
                assert!(Read::new().limit(100).build().is_ok());
                let venue = HttpFixture::new(200, "", r#"{"items":[]}"#, None, false).await;
                for request in [
                    Read::new(),
                    Read::new().limit(0),
                    Read::new().limit(101),
                    first().last_time(1),
                    first().last_id(1),
                    first().last_time(-1).last_id(1),
                    first().last_time(0).last_id(0),
                ] {
                    let error = client(&venue).$read(&request, deadline()).await.unwrap_err();
                    assert!(matches!(error, Error::Validation(_)), "{error:?}");
                    assert!(request.build().is_err());
                }
                assert_eq!(venue.connections_accepted(), 0);
                venue.finish().await;
            }

            #[test]
            fn a_page_that_omits_evidence_of_a_change_is_refused() {
                let refused = |page: Value| serde_json::from_value::<Page>(page).is_err();
                assert!(!refused(documented_page()));
                assert!(refused(json!({})), "no items is not an empty page");
                for field in ["id", "assetCode", "eventType", "amount", "dbModifyTime"] {
                    let mut page = documented_page();
                    page["items"][1].as_object_mut().unwrap().remove(field);
                    assert!(refused(page), "record without {field}");
                }
                let mut page = documented_page();
                page["items"][0]["amount"] = json!("10.5x");
                assert!(refused(page));
            }
        }
    };
}
corporate_actions!(
    equity_corporate_actions,
    CorporateActionRecords,
    CorporateActionRecordsResponse,
    corporate_action_records,
    "/sapi/v1/equity/corp-action/history",
    "EQ_AAPL"
);
corporate_actions!(
    bstocks_corporate_actions,
    BstocksCorporateActionRecords,
    BstocksCorporateActionRecordsResponse,
    bstocks_corporate_action_records,
    "/sapi/v1/bstocks/corp-action/history",
    "AAPLB"
);

const WALLET: &str = "tokenizedAssetSettleWalletType";

fn buy() -> PlaceEquityOrder {
    PlaceEquityOrder::new()
        .symbol(Symbol::new("AAPL").unwrap())
        .side("BUY")
        .order_type("MARKET")
        .notional(Decimal::from(20))
        .client_order_id(caller_id())
}
fn mint() -> TokenizedMint {
    TokenizedMint::new()
        .underlying_asset(Asset::new("AAPL").unwrap())
        .underlying_asset_amount(Decimal::ONE)
        .client_order_id(caller_id())
}
fn redeem() -> TokenizedRedeem {
    TokenizedRedeem::new()
        .tokenized_asset(Asset::new("AAPLB").unwrap())
        .tokenized_asset_amount(Decimal::ONE)
        .client_order_id(caller_id())
}

#[tokio::test]
async fn the_settlement_wallet_is_sent_only_as_the_caller_chose_it() {
    for wallet in [None, Some("MAIN"), Some("CARD")] {
        let (mut buy, mut mint, mut redeem) = (buy(), mint(), redeem());
        if let Some(wallet) = wallet {
            buy = buy.tokenized_asset_settle_wallet_type(wallet);
            mint = mint.tokenized_asset_settle_wallet_type(wallet);
            redeem = redeem.tokenized_asset_settle_wallet_type(wallet);
        }
        let receipt = json!({"status": "S", "orderId": "synthetic",
            "clientOrderId": caller_id().as_str()});
        let mut venue = HttpFixture::new(200, "", &receipt.to_string(), None, false).await;
        client(&venue)
            .place_equity_order(&buy, deadline())
            .await
            .unwrap();
        let mut sent = vec![venue.requests.recv().await.unwrap()];
        venue.finish().await;

        let mut receipt = json!({"issuerRequestId": "synthetic", "status": "P"});
        if let Some(wallet) = wallet {
            receipt[WALLET] = json!(wallet);
        }
        let mut venue = HttpFixture::new(200, "", &receipt.to_string(), None, false).await;
        let client = client(&venue);
        let minted = client.tokenized_mint(&mint, deadline()).await.unwrap().data;
        sent.push(venue.requests.recv().await.unwrap());
        let redeemed = client
            .tokenized_redeem(&redeem, deadline())
            .await
            .unwrap()
            .data;
        sent.push(venue.requests.recv().await.unwrap());
        venue.finish().await;

        assert_eq!(minted.tokenized_asset_settle_wallet_type.as_deref(), wallet);
        assert_eq!(
            redeemed.tokenized_asset_settle_wallet_type.as_deref(),
            wallet
        );
        for wire in sent {
            match wallet {
                Some(wallet) => assert!(wire.contains(&format!("{WALLET}={wallet}")), "{wire}"),
                None => assert!(!wire.contains(WALLET), "{wire}"),
            }
        }
    }
}

#[test]
fn a_settlement_wallet_binance_does_not_document_is_refused_before_sending() {
    for wallet in ["SPOT", "FUNDING", "main", ""] {
        assert!(
            buy()
                .tokenized_asset_settle_wallet_type(wallet)
                .build()
                .is_err()
        );
        assert!(
            mint()
                .tokenized_asset_settle_wallet_type(wallet)
                .build()
                .is_err()
        );
        assert!(
            redeem()
                .tokenized_asset_settle_wallet_type(wallet)
                .build()
                .is_err()
        );
    }
}

#[test]
fn a_conversion_record_names_the_wallet_it_settled_in() {
    let record = json!({"underlyingAsset": "AAPL", "underlyingAssetAmount": "1.000000000",
        "tokenizedAsset": "AAPLB", "tokenizedAssetAmount": "1.000000000",
        "issuerRequestId": "synthetic", "convertType": "REDEEM", "status": "S",
        "createdAt": 1, "updatedAt": 2, WALLET: "MAIN"});
    let status: TokenizedConvertStatusResponse = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(
        status.tokenized_asset_settle_wallet_type.as_deref(),
        Some("MAIN")
    );
    let page: TokenizedConvertHistoryResponse =
        serde_json::from_value(json!({"rows": [record], "hasMore": false})).unwrap();
    assert_eq!(
        page.rows.unwrap()[0]
            .tokenized_asset_settle_wallet_type
            .as_deref(),
        Some("MAIN")
    );
}

/// <https://developers.binance.com/en/docs/products/stocks/change-log>, 2026-11-18.
#[test]
fn order_history_keeps_both_prices_for_every_order_type() {
    for order_type in [
        "LIMIT",
        "STOP_LOSS_LIMIT",
        "TAKE_PROFIT_LIMIT",
        "STOP_LIMIT",
    ] {
        let page: EquityOrderHistoryResponse = serde_json::from_value(json!({"rows": [
            {"symbol": "AAPL", "orderType": order_type, "limitPrice": "180.50",
             "avgFilledPrice": "180.48", "status": "FILLED"}
        ]}))
        .unwrap();
        let row = &page.rows.unwrap()[0];
        assert_eq!(row.order_type.as_deref(), Some(order_type));
        assert_eq!(row.limit_price, Some(decimal("180.50")));
        assert_eq!(row.avg_filled_price, Some(decimal("180.48")));
    }
}

fn rate(rate: &Value) -> Result<PriceStreamEventRatesItem, Error> {
    let frame = json!({"e": "price", "rates": [rate]});
    decode(Some("priceStream"), frame).map(|payload| {
        let Payload::PriceStream(event) = payload else {
            panic!("{payload:?}")
        };
        event.rates[0].clone()
    })
}

#[test]
fn a_price_rate_states_its_two_latest_completed_closes_exactly() {
    let documented = json!({"s": "AAPL", "ac": "EQ_AAPL", "p": "182.5",
        "t": 1_710_320_400_000_i64, "pc": "181.2000", "tc": "182.0000",
        "lrc": "182.0000", "prc": "181.2000", "mp": "ON"});
    let both = rate(&documented).unwrap();
    assert_eq!(both.lrc, Some(decimal("182.0000")));
    assert_eq!(both.prc, Some(decimal("181.2000")));

    // A new listing has one completed day, which is not the same as a close of zero.
    let mut listed = documented.clone();
    listed["prc"] = Value::Null;
    let listed = rate(&listed).unwrap();
    assert_eq!((listed.lrc, listed.prc), (both.lrc, None));

    let mut early = documented.clone();
    early.as_object_mut().unwrap().remove("lrc");
    early.as_object_mut().unwrap().remove("prc");
    let early = rate(&early).unwrap();
    assert_eq!((early.lrc, early.prc), (None, None));

    for field in ["lrc", "prc"] {
        let mut malformed = documented.clone();
        malformed[field] = json!("182.0x");
        let error = rate(&malformed).unwrap_err();
        assert!(
            matches!(&error, Error::MalformedEvent { .. }),
            "{field}: {error:?}"
        );
        assert!(error.to_string().contains(field), "{error}");
    }
}

#[test]
fn a_history_page_holds_at_most_a_hundred_records() {
    use binance_client::advanced_trading::stocks::rest_requests::{
        EquityOrderHistory, EquityTradeHistory, TokenizedConvertHistory,
    };
    let accepted = |size| {
        [
            EquityOrderHistory::new()
                .start_time(0)
                .end_time(1)
                .size(size)
                .build()
                .is_ok(),
            EquityTradeHistory::new()
                .start_time(0)
                .end_time(1)
                .size(size)
                .build()
                .is_ok(),
            TokenizedConvertHistory::new().size(size).build().is_ok(),
        ]
    };
    assert_eq!(accepted(100), [true; 3]);
    assert_eq!(accepted(101), [false; 3]);
}
