// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Margin capital flow is read one page at a time, and v2 pages towards older records.
//!
//! <https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-cross-isolated-margin-capital-flow-v2>
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared fixture helpers")]
mod support;

use binance_client::margin::{
    Config, RecordId, RestClient,
    rest_models::QueryCrossIsolatedMarginCapitalFlowV2Response as Page,
    rest_requests::{QueryCrossIsolatedMarginCapitalFlow, QueryCrossIsolatedMarginCapitalFlowV2},
};
use binance_client::{Asset, Credentials, Error, Outcome, Symbol, WeightPools};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{FixedClock, HttpFixture, deadline};

const NOW: u64 = 1_796_100_000_000;
const SEVEN_DAYS: i64 = 604_800_000;

/// One account; clients built on the same pools share the IP scope and nothing else.
fn client(venue: &HttpFixture, pools: &WeightPools) -> RestClient {
    let config = Config::with_pools(pools)
        .unwrap()
        .rest_url(&venue.url)
        .unwrap()
        .clock(Arc::new(FixedClock(NOW)))
        .credentials(Credentials::hmac("synthetic-key", "synthetic-secret").unwrap());
    RestClient::new(config).unwrap()
}
async fn read(body: &Value, request: &QueryCrossIsolatedMarginCapitalFlowV2) -> (Page, String) {
    let mut venue = HttpFixture::new(200, "", &body.to_string(), None, false).await;
    let page = client(&venue, &WeightPools::new())
        .query_cross_isolated_margin_capital_flow_v2(request, deadline())
        .await
        .unwrap()
        .data;
    let wire = venue.requests.recv().await.unwrap();
    assert_eq!(venue.connections_accepted(), 1);
    venue.finish().await;
    (page, wire)
}
/// The documented response example.
fn documented_page() -> Value {
    json!({
        "rows": [
            {"id": 198_349_527_892_i64, "tranId": 436_853_160_728_i64,
             "timestamp": 1_796_043_146_000_i64, "asset": "USDT", "type": "SELL_INCOME",
             "amount": "9.568"},
            {"id": 198_349_527_891_i64, "tranId": 436_853_160_728_i64,
             "timestamp": 1_796_043_146_000_i64, "asset": "BTC", "type": "SELL_EXPENSE",
             "amount": "-0.00016"}
        ],
        "nextFromId": 198_349_527_891_i64
    })
}

#[tokio::test]
async fn v2_sends_every_parameter_in_one_signed_read_and_keeps_the_documented_page() {
    let end = i64::try_from(NOW).unwrap();
    let request = QueryCrossIsolatedMarginCapitalFlowV2::new()
        .asset(Asset::new("USDT").unwrap())
        .symbol(Symbol::new("BTCUSDT").unwrap())
        .type_value("SELL_INCOME")
        .start_time(end - SEVEN_DAYS)
        .end_time(end)
        .from_id(RecordId::new(198_349_527_893))
        .limit(2)
        .recv_window(60_000)
        .build()
        .unwrap();
    let (page, wire) = read(&documented_page(), &request).await;

    let query = wire
        .strip_prefix("GET /sapi/v2/margin/capital-flow?")
        .and_then(|rest| rest.split_once(" HTTP/1.1"))
        .unwrap()
        .0;
    let (signed, signature) = query.rsplit_once("&signature=").unwrap();
    assert_eq!(signature.len(), 64);
    let mut sent: Vec<_> = signed.split('&').collect();
    sent.sort_unstable();
    assert_eq!(
        sent,
        [
            "asset=USDT",
            "endTime=1796100000000",
            "fromId=198349527893",
            "limit=2",
            "recvWindow=60000",
            "startTime=1795495200000",
            "symbol=BTCUSDT",
            "timestamp=1796100000000",
            "type=SELL_INCOME",
        ]
    );
    assert!(wire.to_lowercase().contains("x-mbx-apikey: synthetic-key"));
    assert_eq!(page.rows[1].amount.to_string(), "-0.00016");
    assert_eq!(serde_json::to_value(&page).unwrap(), documented_page());
}

#[tokio::test]
async fn v2_next_from_id_requests_the_next_older_page_until_the_venue_states_none() {
    let (first, wire) = read(
        &documented_page(),
        &QueryCrossIsolatedMarginCapitalFlowV2::new(),
    )
    .await;
    assert!(!wire.contains("fromId"));
    let next = first.next_from_id.unwrap();

    let (last, wire) = read(
        &json!({"rows": []}),
        &QueryCrossIsolatedMarginCapitalFlowV2::new().from_id(next),
    )
    .await;
    assert!(wire.contains("fromId=198349527891&"), "{wire}");
    assert_eq!(last.rows, []);
    assert_eq!(last.next_from_id, None);
}

#[tokio::test]
async fn v2_keeps_the_symbol_and_note_only_where_the_venue_states_them() {
    let body = json!({"rows": [
        {"id": 2, "tranId": 20, "timestamp": 1_796_043_146_000_i64, "asset": "USDT",
         "symbol": "BTCUSDT", "type": "TRANSFER", "amount": "-5.50",
         "note": "INSTITUTIONAL_LOAN_TRANSFER"},
        {"id": 1, "tranId": 10, "timestamp": 1_596_043_145_000_i64, "asset": "USDT",
         "type": "A_LATER_TYPE", "amount": "101"}
    ]});
    let (page, _) = read(&body, &QueryCrossIsolatedMarginCapitalFlowV2::new()).await;
    let [isolated, cross] = page.rows.as_slice() else {
        panic!("{page:?}")
    };
    assert_eq!(
        isolated.symbol.as_ref().map(Symbol::as_str),
        Some("BTCUSDT")
    );
    assert_eq!(
        isolated.note.as_deref(),
        Some("INSTITUTIONAL_LOAN_TRANSFER")
    );
    assert_eq!((&cross.symbol, &cross.note), (&None, &None));
    assert_eq!(cross.type_value, "A_LATER_TYPE");
    assert_eq!(serde_json::to_value(&page).unwrap(), body);
}

#[test]
fn v2_refuses_a_page_with_missing_or_malformed_evidence() {
    let refused = |page: Value| serde_json::from_value::<Page>(page).is_err();
    assert!(!refused(documented_page()));
    assert!(refused(json!({"nextFromId": 1})), "no rows is not an end");
    assert!(refused(documented_page()["rows"].clone()), "the v1 array");
    for field in ["id", "tranId", "timestamp", "asset", "type", "amount"] {
        let mut page = documented_page();
        page["rows"][1].as_object_mut().unwrap().remove(field);
        assert!(refused(page), "row without {field}");
    }
    let mut page = documented_page();
    page["rows"][0]["amount"] = json!("9.5x");
    assert!(refused(page));
    let mut page = documented_page();
    page["nextFromId"] = json!("older");
    assert!(refused(page));
}

#[tokio::test]
async fn v2_refuses_undocumented_input_before_sending() {
    let new = QueryCrossIsolatedMarginCapitalFlowV2::new;
    let week = new().start_time(1_000).end_time(1_000 + SEVEN_DAYS);
    assert!(week.clone().limit(1_000).build().is_ok());
    let venue = HttpFixture::new(200, "", r#"{"rows":[]}"#, None, false).await;
    let client = client(&venue, &WeightPools::new());
    for request in [
        week.end_time(1_001 + SEVEN_DAYS),
        new().start_time(2).end_time(1),
        new().start_time(-1),
        new().limit(0),
        new().limit(1_001),
        new().recv_window(60_001),
        new().type_value("INTEREST"),
    ] {
        let error = client
            .query_cross_isolated_margin_capital_flow_v2(&request, deadline())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Validation(_)), "{error:?}");
        assert!(request.build().is_err());
    }
    assert_eq!(venue.connections_accepted(), 0);
    venue.finish().await;
}

#[tokio::test]
async fn v2_costs_one_hundred_of_its_own_ip_weight_shared_by_every_account() {
    for (used, admitted) in [(11_900, true), (11_901, false)] {
        let pools = WeightPools::new();
        let header = format!("X-SAPI-USED-IP-WEIGHT-1M: {used}\r\n");
        let venue = HttpFixture::new(200, &header, r#"{"rows":[]}"#, None, false).await;
        let request = QueryCrossIsolatedMarginCapitalFlowV2::new();
        client(&venue, &pools)
            .query_cross_isolated_margin_capital_flow_v2(&request, deadline())
            .await
            .unwrap();
        let second = client(&venue, &pools)
            .query_cross_isolated_margin_capital_flow_v2(&request, deadline())
            .await;
        if admitted {
            second.unwrap();
        } else {
            let error = second.unwrap_err();
            assert!(matches!(error, Error::Admission { .. }), "{error:?}");
            assert_eq!(error.outcome(), Some(Outcome::NotSent));
        }
        assert_eq!(venue.connections_accepted(), 1 + usize::from(admitted));
        venue.finish().await;

        // Each SAPI endpoint has its own counter, so a spent v2 leaves v1 readable.
        let venue = HttpFixture::new(200, "", "[]", None, false).await;
        client(&venue, &pools)
            .query_cross_isolated_margin_capital_flow(
                &QueryCrossIsolatedMarginCapitalFlow::new(),
                deadline(),
            )
            .await
            .unwrap();
        venue.finish().await;
    }
}

#[tokio::test]
async fn v1_reads_a_record_that_carries_no_note_and_no_symbol() {
    let body = json!([
        {"id": 3, "tranId": 30, "timestamp": 1_796_043_146_000_i64, "asset": "USDT",
         "type": "BORROW", "amount": "101"},
        {"id": 4, "tranId": 31, "timestamp": 1_596_043_147_000_i64, "asset": "USDT",
         "symbol": "BTCUSDT", "type": "TRANSFER", "amount": "-5.50",
         "note": "INSTITUTIONAL_LOAN_TRANSFER"}
    ]);
    let venue = HttpFixture::new(200, "", &body.to_string(), None, false).await;
    let rows = client(&venue, &WeightPools::new())
        .query_cross_isolated_margin_capital_flow(
            &QueryCrossIsolatedMarginCapitalFlow::new(),
            deadline(),
        )
        .await
        .unwrap()
        .data;
    venue.finish().await;
    assert_eq!(serde_json::to_value(&rows).unwrap(), body);
}
