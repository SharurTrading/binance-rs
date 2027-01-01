// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! COIN-M conditional orders over REST and the WebSocket API: what each request refuses
//! before sending, what it charges, and what its reply and its failures leave known.
//!
//! Sources: the COIN-M [REST](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order)
//! and [WebSocket API](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-api/trade#new-algo-order)
//! trade pages.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]

#[allow(dead_code, reason = "shared synthetic fixture helpers")]
mod support;

use binance_client::{
    AccountUsage, BudgetLimits, Budgets, ClientOrderId, Credentials, Decimal, Error, ExitReserve,
    Outcome, RequestId, Symbol, WeightPools, coinm,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use support::{FixedClock, HttpFixture, deadline};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle, time::Instant};
use tokio_websockets::{Limits, Message, ServerBuilder};

fn symbol() -> Symbol {
    Symbol::new("BTCUSD_PERP").unwrap()
}

fn id(text: &str) -> ClientOrderId {
    ClientOrderId::new(text).unwrap()
}

/// The request pages list `GTC`, `IOC`, `FOK` and `GTX`; no COIN-M order page lists more.
#[test]
fn coinm_orders_accept_only_the_times_in_force_their_pages_list() {
    let algo = |time_in_force: &str| {
        coinm::rest_requests::NewAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(symbol())
            .side("SELL")
            .type_value("STOP")
            .quantity(Decimal::ONE)
            .price(Decimal::from(9_000))
            .trigger_price(Decimal::from(10_000))
            .client_algo_id(id("tif"))
            .time_in_force(time_in_force)
            .build()
            .is_ok()
    };
    let batch = |time_in_force: &str| {
        coinm::rest_requests::PlaceMultipleOrders::new()
            .batch_orders(vec![
                coinm::rest_models::PlaceMultipleOrdersBatchOrdersInputItem::new()
                    .symbol(symbol())
                    .side("BUY")
                    .type_value("LIMIT")
                    .quantity(Decimal::ONE)
                    .price(Decimal::from(9_000))
                    .time_in_force(time_in_force)
                    .new_client_order_id(id("tif")),
            ])
            .build()
            .is_ok()
    };
    for accepted in ["GTC", "IOC", "FOK", "GTX"] {
        assert!(algo(accepted), "{accepted}");
        assert!(batch(accepted), "{accepted}");
    }
    for refused in ["GTD", "RPI", "GTE_GTC"] {
        assert!(!algo(refused), "{refused}");
        assert!(!batch(refused), "{refused}");
    }
    // A refusal names the time in force, not an expiry no COIN-M page lets a caller send.
    let error = coinm::rest_requests::NewAlgoOrder::new()
        .algo_type("CONDITIONAL")
        .symbol(symbol())
        .side("SELL")
        .type_value("STOP_MARKET")
        .quantity(Decimal::ONE)
        .trigger_price(Decimal::from(10_000))
        .client_algo_id(id("tif"))
        .time_in_force("GTD")
        .build()
        .unwrap_err();
    assert!(
        matches!(error, Error::Validation("request enum")),
        "{error:?}"
    );
}

/// The `allOrders` page shows `GTD` with its `goodTillDate`, although no request takes it.
#[test]
fn a_coinm_order_history_row_names_its_good_till_date_time_in_force() {
    let rows: coinm::rest_models::AllOrdersResponse = serde_json::from_value(json!([{
        "orderId": 1_917_641, "clientOrderId": "abc", "timeInForce": "GTD",
        "goodTillDate": 1_579_385_751_000_i64
    }]))
    .unwrap();
    assert_eq!(rows[0].time_in_force, Some(coinm::enums::TimeInForce::Gtd));
    assert_eq!(rows[0].good_till_date, Some(1_579_385_751_000));
}

#[test]
fn coinm_rest_requests_report_their_documented_weight() {
    let amend = coinm::rest_requests::ModifyOrder::new()
        .symbol(symbol())
        .side("BUY")
        .order_id(7)
        .quantity(Decimal::ONE)
        .price(Decimal::from(9_000));
    assert_eq!(amend.weight().unwrap(), 0);
    let positions = coinm::rest_requests::PositionInformation::new();
    assert_eq!(positions.weight().unwrap(), 5);
}

fn config() -> coinm::Config {
    coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
        .unwrap()
        .clock(Arc::new(FixedClock(1_700_000_001_000)))
        .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap())
}

fn rest(config: coinm::Config, fixture: &HttpFixture) -> coinm::RestClient {
    coinm::RestClient::new(config.rest_url(&fixture.url).unwrap()).unwrap()
}

fn refused_before_sending(error: &Error) {
    assert!(matches!(error, Error::Admission { .. }), "{error:?}");
    assert_eq!(error.outcome(), Some(Outcome::NotSent));
}

fn cancel_all() -> coinm::rest_requests::CancelAllAlgoOpenOrders {
    coinm::rest_requests::CancelAllAlgoOpenOrders::new().symbol(symbol())
}

const DONE: &str = r#"{"code":200,"msg":"The operation of cancel all open order is done."}"#;

#[tokio::test]
async fn cancel_all_needs_a_symbol_and_sends_one_signed_delete() {
    let mut fixture = HttpFixture::new(200, "", DONE, None, false).await;
    let config = config();
    let client = rest(config.clone(), &fixture);
    let unnamed = coinm::rest_requests::CancelAllAlgoOpenOrders::new();
    assert!(matches!(unnamed.weight(), Err(Error::Validation(_))));
    // The page states 60000 as the longest recvWindow.
    assert!(cancel_all().recv_window(60_000).build().is_ok());
    assert!(cancel_all().recv_window(60_001).build().is_err());
    assert!(matches!(
        client
            .cancel_all_algo_open_orders(&unnamed, deadline())
            .await,
        Err(Error::Validation(_))
    ));
    assert_eq!(fixture.connections_accepted(), 0);

    assert_eq!(cancel_all().weight().unwrap(), 1);
    let reply = client
        .cancel_all_algo_open_orders(&cancel_all(), deadline())
        .await
        .unwrap();
    assert_eq!(reply.data.code, 200);
    // The reply names no order: nothing beyond the code and the message arrived.
    assert_eq!(reply.data.extra.as_value(), &json!({}));
    assert_eq!(config.pool_usage().unwrap().request_weight.used, 1);
    assert_eq!(order_slots(&config.account_usage().unwrap()), 0);

    let wire = fixture.requests.recv().await.unwrap();
    assert!(
        wire.starts_with("DELETE /dapi/v1/algoOpenOrders HTTP/1.1\r\n"),
        "{wire}"
    );
    let body = wire.split_once("\r\n\r\n").unwrap().1;
    let (payload, signature) = body.rsplit_once("&signature=").unwrap();
    let params: std::collections::BTreeMap<_, _> =
        url::form_urlencoded::parse(payload.as_bytes()).collect();
    assert_eq!(params["symbol"], "BTCUSD_PERP");
    assert_eq!(params["timestamp"], "1700000001000");
    assert_eq!(params.len(), 2);
    assert_eq!(signature.len(), 64);
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn cancel_all_without_a_usable_answer_stays_unknown_and_is_not_repeated() {
    for (status, body, promised) in [
        (500, "{}", None),
        // A truncated body: fewer bytes than the header promises.
        (200, DONE, Some(DONE.len() + 10)),
        // A reply without its documented `code` is not read as a cancellation.
        (200, "{}", None),
    ] {
        let fixture = HttpFixture::new(status, "", body, promised, false).await;
        let error = rest(config(), &fixture)
            .cancel_all_algo_open_orders(&cancel_all(), deadline())
            .await
            .unwrap_err();
        assert_eq!(error.outcome(), Some(Outcome::Unknown), "{status} {body}");
        assert_eq!(fixture.connections_accepted(), 1, "{status} {body}");
        fixture.finish().await;
    }
}

#[tokio::test]
async fn cancel_all_keeps_a_documented_refusal() {
    let fixture = HttpFixture::new(
        400,
        "",
        r#"{"code":-1121,"msg":"Invalid symbol."}"#,
        None,
        false,
    )
    .await;
    let error = rest(config(), &fixture)
        .cancel_all_algo_open_orders(&cancel_all(), deadline())
        .await
        .unwrap_err();
    assert_eq!(error.outcome(), Some(Outcome::Rejected));
    assert_eq!(fixture.connections_accepted(), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn cancel_all_draws_on_the_exit_reserve_that_refuses_an_ordinary_read() {
    let mut fixture = HttpFixture::new(200, "", DONE, None, false).await;
    let budgets = Budgets::new(BudgetLimits::coinm().weight_per_minute(1)).unwrap();
    budgets
        .set_exit_reserve(ExitReserve::default().request_weight(1))
        .unwrap();
    let client = rest(config().budgets(budgets), &fixture);
    refused_before_sending(
        &client
            .open_algo_orders(
                &coinm::rest_requests::OpenAlgoOrders::new().symbol(symbol()),
                deadline(),
            )
            .await
            .unwrap_err(),
    );
    client
        .cancel_all_algo_open_orders(&cancel_all(), deadline())
        .await
        .unwrap();
    // The venue's whole limit is spent, and the reserve never exceeds it.
    refused_before_sending(
        &client
            .cancel_all_algo_open_orders(&cancel_all(), deadline())
            .await
            .unwrap_err(),
    );
    assert_eq!(fixture.connections_accepted(), 1);
    assert!(
        fixture
            .requests
            .recv()
            .await
            .unwrap()
            .starts_with("DELETE /dapi/v1/algoOpenOrders ")
    );
    fixture.finish().await;
}

/// The placement pages and the WebSocket cancel page state no longest `recvWindow`; the
/// client keeps its own 60 seconds.
#[test]
fn conditional_orders_keep_the_clients_longest_receive_window() {
    macro_rules! accepts {
        ($requests:ident, $window:expr) => {
            [
                coinm::$requests::NewAlgoOrder::new()
                    .algo_type("CONDITIONAL")
                    .symbol(symbol())
                    .side("SELL")
                    .type_value("STOP_MARKET")
                    .trigger_price(Decimal::from(10_000))
                    .quantity(Decimal::ONE)
                    .client_algo_id(id("window"))
                    .recv_window($window)
                    .build()
                    .is_ok(),
                coinm::$requests::CancelAlgoOrder::new()
                    .algo_id(7)
                    .recv_window($window)
                    .build()
                    .is_ok(),
            ]
        };
    }
    for (window, accepted) in [(60_000, true), (60_001, false), (0, false)] {
        assert_eq!(accepts!(rest_requests, window), [accepted; 2], "{window}");
        assert_eq!(accepts!(ws_requests, window), [accepted; 2], "{window}");
    }
}

/// The same placement rules hold on both transports.
macro_rules! placement_contract {
    ($name:ident, $requests:ident) => {
        #[test]
        fn $name() {
            let base = |kind: &str| {
                coinm::$requests::NewAlgoOrder::new()
                    .algo_type("CONDITIONAL")
                    .symbol(symbol())
                    .side("SELL")
                    .type_value(kind)
                    .client_algo_id(id("caller/algo:1"))
            };
            let trigger = Decimal::from(10_000);
            let stop = || base("STOP_MARKET").trigger_price(trigger);
            let limit = || base("STOP").trigger_price(trigger).quantity(Decimal::ONE);
            let trailing = |rate: &str| {
                base("TRAILING_STOP_MARKET")
                    .quantity(Decimal::ONE)
                    .callback_rate(Decimal::from_str_exact(rate).unwrap())
            };
            for (accepted, order) in [
                ("market stop", stop().quantity(Decimal::ONE)),
                ("close position", stop().close_position("true")),
                ("limit stop", limit().price(trigger)),
                ("matched limit stop", limit().price_match("OPPONENT")),
                ("narrowest trail", trailing("0.1")),
                ("widest trail", trailing("20")),
                (
                    "acknowledgment",
                    stop().quantity(Decimal::ONE).response_type("ACK"),
                ),
                (
                    "result",
                    stop().quantity(Decimal::ONE).response_type("RESULT"),
                ),
                ("post-only", limit().price(trigger).time_in_force("GTX")),
            ] {
                assert!(order.build().is_ok(), "{accepted}");
            }
            for (refused, order) in [
                ("no quantity", stop()),
                ("no trigger", base("STOP_MARKET").quantity(Decimal::ONE)),
                ("no limit price", limit()),
                (
                    "two limit prices",
                    limit().price(trigger).price_match("OPPONENT"),
                ),
                (
                    "closing with a quantity",
                    stop().close_position("true").quantity(Decimal::ONE),
                ),
                (
                    "closing with reduceOnly",
                    stop().close_position("true").reduce_only("true"),
                ),
                (
                    "reduceOnly in hedge mode",
                    stop()
                        .quantity(Decimal::ONE)
                        .position_side("LONG")
                        .reduce_only("true"),
                ),
                ("plain type", base("LIMIT").quantity(Decimal::ONE)),
                ("trail below range", trailing("0.09")),
                ("trail above range", trailing("20.1")),
                (
                    "unlisted reply type",
                    stop().quantity(Decimal::ONE).response_type("FULL"),
                ),
                (
                    "unlisted time in force",
                    limit().price(trigger).time_in_force("GTD"),
                ),
                (
                    "no caller id",
                    coinm::$requests::NewAlgoOrder::new()
                        .algo_type("CONDITIONAL")
                        .symbol(symbol())
                        .side("SELL")
                        .type_value("STOP_MARKET")
                        .trigger_price(trigger)
                        .quantity(Decimal::ONE),
                ),
            ] {
                assert!(
                    matches!(order.build(), Err(Error::Validation(_))),
                    "{refused}"
                );
            }
            assert!(
                coinm::$requests::CancelAlgoOrder::new().build().is_err(),
                "a cancel names its order"
            );
            assert!(
                coinm::$requests::CancelAlgoOrder::new()
                    .algo_id(7)
                    .build()
                    .is_ok()
            );
        }
    };
}
placement_contract!(
    rest_placements_follow_the_page_before_sending,
    rest_requests
);
placement_contract!(
    websocket_placements_follow_the_page_before_sending,
    ws_requests
);

fn order_slots(usage: &AccountUsage) -> u64 {
    usage.orders.iter().map(|window| window.used).sum()
}

fn ws_stop(caller: &str) -> coinm::ws_requests::NewAlgoOrder {
    coinm::ws_requests::NewAlgoOrder::new()
        .algo_type("CONDITIONAL")
        .symbol(symbol())
        .side("SELL")
        .type_value("STOP_MARKET")
        .trigger_price(Decimal::from(10_000))
        .quantity(Decimal::ONE)
        .client_algo_id(id(caller))
        .response_type("RESULT")
}

fn placed(caller: &str) -> Value {
    json!({
        "algoId": 3_000_000_000_003_505_i64, "clientAlgoId": caller, "algoType": "CONDITIONAL",
        "orderType": "STOP_MARKET", "symbol": "BTCUSD_PERP", "side": "SELL",
        "positionSide": "BOTH", "timeInForce": "GTC", "quantity": "1", "algoStatus": "NEW",
        "triggerPrice": "10000.0", "price": "0.0", "icebergQuantity": null, "goodTillDate": 0
    })
}

/// One WebSocket API session that answers each request with the next `(status, member, value)`,
/// waiting first when `hold` is given, and returns the requests it received.
async fn venue(
    replies: Vec<(u16, &'static str, Value)>,
    hold: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
) -> (String, JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut peer = ServerBuilder::new()
            .limits(Limits::unlimited())
            .accept(stream)
            .await
            .unwrap()
            .1;
        let mut received = Vec::new();
        let mut hold = hold;
        for (status, member, value) in replies {
            let request: Value =
                serde_json::from_slice(peer.next().await.unwrap().unwrap().as_payload()).unwrap();
            if let Some((seen, release)) = hold.take() {
                seen.send(()).unwrap();
                release.await.unwrap();
            }
            let reply = json!({"id": request["id"], "status": status, member: value});
            received.push(request);
            peer.send(Message::text(reply.to_string())).await.unwrap();
        }
        while let Some(message) = peer.next().await {
            let message = message.unwrap();
            if message.is_close() {
                peer.flush().await.unwrap();
                break;
            }
            assert!(!message.is_text(), "an unexpected request reached the wire");
        }
        received
    });
    (url, server)
}

#[tokio::test]
async fn websocket_placement_and_cancel_answer_in_kind_and_charge_their_own_budgets() {
    let (url, server) = venue(
        vec![
            (200, "result", placed("caller/algo:1")),
            (
                200,
                "result",
                json!({"algoId": 3_000_000_000_003_505_i64, "clientAlgoId": "caller/algo:1",
                    "code": "200", "msg": "success"}),
            ),
            (
                400,
                "error",
                json!({"code": -2021, "msg": "Order would immediately trigger."}),
            ),
        ],
        None,
    )
    .await;
    let config = config();
    let (client, mut events, driver) =
        coinm::WsClient::connect(config.clone().websocket_url(&url).unwrap())
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    let handshake = config.pool_usage().unwrap().request_weight.used;

    let order = client
        .new_algo_order(
            &ws_stop("caller/algo:1"),
            RequestId::new("place").unwrap(),
            deadline(),
        )
        .await
        .unwrap();
    assert_eq!(order.data.algo_id, 3_000_000_000_003_505);
    assert_eq!(order.data.client_algo_id, Some(id("caller/algo:1")));
    assert_eq!(order.data.algo_status, Some(coinm::enums::AlgoStatus::New));
    assert_eq!(order.data.trigger_price, Some(Decimal::from(10_000)));
    assert_eq!(order.data.iceberg_quantity, None);
    assert_eq!(order.data.extra.as_value(), &json!({}));
    // No IP weight, one slot on each of the two order limits.
    assert_eq!(config.pool_usage().unwrap().request_weight.used, handshake);
    assert_eq!(order_slots(&config.account_usage().unwrap()), 2);

    let cancel = coinm::ws_requests::CancelAlgoOrder::new().client_algo_id(id("caller/algo:1"));
    let cancelled = client
        .cancel_algo_order(&cancel, RequestId::new("cancel").unwrap(), deadline())
        .await
        .unwrap();
    assert_eq!(cancelled.data.algo_id, 3_000_000_000_003_505);
    assert_eq!(cancelled.data.code, "200");
    assert_eq!(
        config.pool_usage().unwrap().request_weight.used,
        handshake + 1
    );
    assert_eq!(order_slots(&config.account_usage().unwrap()), 2);

    let refused = client
        .new_algo_order(
            &ws_stop("caller/algo:2"),
            RequestId::new("refused").unwrap(),
            deadline(),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.outcome(), Some(Outcome::Rejected));

    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["method"], "algoOrder.place");
    let params = &requests[0]["params"];
    assert_eq!(params["algoType"], "CONDITIONAL");
    assert_eq!(params["type"], "STOP_MARKET");
    assert_eq!(params["triggerPrice"], "10000");
    assert_eq!(params["clientAlgoId"], "caller/algo:1");
    assert_eq!(params["newOrderRespType"], "RESULT");
    assert_eq!(params["apiKey"], "synthetic-api-key");
    assert!(params["signature"].is_string());
    assert_eq!(requests[1]["method"], "algoOrder.cancel");
    assert_eq!(requests[1]["params"]["clientAlgoId"], "caller/algo:1");
}

#[tokio::test]
async fn websocket_cancel_draws_on_the_exit_reserve_that_refuses_an_ordinary_read() {
    let (url, server) = venue(
        vec![(200, "result", json!({"algoId": 7, "code": "200"}))],
        None,
    )
    .await;
    // The handshake weighs 5; the last unit is reserved for exits.
    let budgets = Budgets::new(BudgetLimits::coinm().weight_per_minute(6)).unwrap();
    budgets
        .set_exit_reserve(ExitReserve::default().request_weight(1))
        .unwrap();
    let (client, mut events, driver) =
        coinm::WsClient::connect(config().budgets(budgets).websocket_url(&url).unwrap())
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    refused_before_sending(
        &client
            .query_order(
                &coinm::ws_requests::QueryOrder::new()
                    .symbol(symbol())
                    .order_id(7),
                RequestId::new("ordinary").unwrap(),
                deadline(),
            )
            .await
            .unwrap_err(),
    );
    client
        .cancel_algo_order(
            &coinm::ws_requests::CancelAlgoOrder::new().algo_id(7),
            RequestId::new("exit").unwrap(),
            deadline(),
        )
        .await
        .unwrap();
    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    assert_eq!(server.await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_unanswered_websocket_placement_stays_unknown_and_its_late_answer_keeps_the_caller() {
    let (seen_tx, seen_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (url, server) = venue(
        vec![(200, "result", placed("caller/late"))],
        Some((seen_tx, release_rx)),
    )
    .await;
    let (client, mut events, driver) =
        coinm::WsClient::connect(config().websocket_url(&url).unwrap())
            .await
            .unwrap();
    let driver = tokio::spawn(driver.run());
    let sender = client.clone();
    let request = tokio::spawn(async move {
        sender
            .new_algo_order(
                &ws_stop("caller/late"),
                RequestId::new("late").unwrap(),
                Instant::now() + Duration::from_secs(1),
            )
            .await
    });
    seen_rx.await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(1)).await;
    let error = request.await.unwrap().unwrap_err();
    tokio::time::resume();
    assert_eq!(error.outcome(), Some(Outcome::Unknown));
    let Error::Transport {
        client_order_ids, ..
    } = error
    else {
        panic!("missing caller id: {error:?}")
    };
    assert_eq!(client_order_ids["clientAlgoId"], "caller/late");

    release_tx.send(()).unwrap();
    let late = loop {
        match events.recv().await.unwrap() {
            coinm::ApiEvent::LateResponse {
                generation,
                id,
                result,
            } => {
                assert_eq!(generation, client.generation());
                assert_eq!(id.as_str(), "late");
                break result.unwrap();
            }
            coinm::ApiEvent::Established(_) => {}
            other => panic!("unexpected event {other:?}"),
        }
    };
    assert_eq!(late.meta.client_order_ids["clientAlgoId"], "caller/late");
    let coinm::event_payloads::ApiPayload::NewAlgoOrder(order) = late.data else {
        panic!("a late placement keeps its own type")
    };
    assert_eq!(order.client_algo_id, Some(id("caller/late")));
    client.close().await.unwrap();
    while events.recv().await.is_some() {}
    driver.await.unwrap().unwrap();
    // Sent once: the venue received no second placement before the close.
    assert_eq!(server.await.unwrap().len(), 1);
}
