// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed Demo probes for issue #181: the
//! `GTE_GTC` close-position echo on both futures markets and the COIN-M
//! WebSocket API order-result fields. The probes never run in normal CI
//! (`--ignored` only) and require operator authorization (BN-VALIDATE-01).
//! Each one refuses to start beside an existing order or position, cancels
//! and closes what it opened on every path, and fails unless the venue then
//! shows no order and no position. Only after that does it check the echoes.
//! That cleanup rule is in `tests/support/close_out.rs`. Normal CI tests it, and what
//! the probes do with it against a loopback venue, without credentials.
//!
//! Credentials are read from the environment (`TEST_KEY`, `TEST_SECRET`) and
//! never logged. A probe refuses to start unless `TEST_PLACES_DEMO_ORDERS` is `1`. The 2026-12-12 recordings live in
//! `tests/fixtures/demo-gte-gtc-2026-12-12.json` and
//! `tests/fixtures/demo-coinm-ws-order-echo-2026-12-12.json`; the
//! deterministic replay lives in `tests/demo_order_echo_contract.rs`.
//! Each probe writes a scrubbed recording of its order replies and user events
//! beside them, dated by its run. It does so after the cleanup and before any check, so a
//! reply that this crate cannot read is recorded too.

#[cfg(test)]
#[path = "support/close_out.rs"]
mod close_out;

#[cfg(test)]
#[path = "support/demo_holdings.rs"]
mod demo_holdings;

#[cfg(test)]
#[path = "support/loopback.rs"]
mod loopback;

#[cfg(test)]
#[path = "support/order_probe.rs"]
mod order_probe;

#[cfg(test)]
#[path = "support/recording.rs"]
mod recording;

#[cfg(test)]
mod tests {
    use super::close_out::{PAUSE, close_out};
    use super::demo_holdings::{Markets, coinm_holdings, usdm_holdings};
    use super::order_probe::credentials;
    use super::recording::{Listener, QUIET, Recorder, Target, told};
    use binance_client::coinm::rest_requests::{
        CancelAlgoOrder as CoinmCancelAlgoOrder, CancelOrder as CoinmCancelOrder,
        CloseUserDataStream as CoinmCloseUserDataStream, IndexPriceAndMarkPrice,
        NewAlgoOrder as CoinmNewAlgoOrder, NewOrder as CoinmNewOrder,
        QueryAlgoOrder as CoinmQueryAlgoOrder, StartUserDataStream as CoinmStartUserDataStream,
    };
    use binance_client::coinm::ws_requests::{CancelOrder, ModifyOrder, NewOrder as WsNewOrder};
    use binance_client::usdm::rest_requests::{
        CancelAlgoOrder, CloseUserDataStream, GetCurrentPositionMode, MarkPrice,
        NewAlgoOrder as UsdmNewAlgoOrder, NewOrder as UsdmNewOrder, QueryAlgoOrder,
        StartUserDataStream,
    };
    use binance_client::{ClientOrderId, Decimal, Error, RequestId, Symbol, coinm, usdm};
    use std::time::Duration;

    fn deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(20)
    }

    /// The three probes share one operator account; the venue assertions
    /// (flat, no open orders) are only meaningful one probe at a time.
    static VENUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn client_order_id(value: &str) -> ClientOrderId {
        ClientOrderId::new(value).expect("synthetic client id")
    }

    /// Sells what the probe still holds, and never more: `reduceOnly` says so.
    async fn usdm_close_out(
        client: &usdm::RestClient,
        symbol: &Symbol,
        pause: Duration,
    ) -> Result<(), String> {
        let close = async |amount| {
            let close = UsdmNewOrder::new()
                .symbol(symbol.clone())
                .side("SELL")
                .type_value("MARKET")
                .quantity(amount)
                .reduce_only("true")
                .new_client_order_id(client_order_id("echo181/close"));
            client.new_order(&close, deadline()).await.map(drop)
        };
        close_out(pause, async || usdm_holdings(client, symbol).await, close).await
    }

    /// The COIN-M counterpart of [`usdm_close_out`]. Two probes use it, each with its own `id`.
    async fn coinm_close_out(
        client: &coinm::RestClient,
        symbol: &Symbol,
        id: &str,
        pause: Duration,
    ) -> Result<(), String> {
        let close = async |amount| {
            let close = CoinmNewOrder::new()
                .symbol(symbol.clone())
                .side("SELL")
                .type_value("MARKET")
                .quantity(amount)
                .reduce_only("true")
                .new_client_order_id(client_order_id(id));
            client.new_order(&close, deadline()).await.map(drop)
        };
        close_out(pause, async || coinm_holdings(client, symbol).await, close).await
    }

    /// Read before a probe places anything, so a missing price may panic.
    async fn coinm_mark_price(client: &coinm::RestClient, symbol: &Symbol) -> Decimal {
        client
            .index_price_and_mark_price(
                &IndexPriceAndMarkPrice::new().symbol(symbol.clone()),
                deadline(),
            )
            .await
            .unwrap()
            .data
            .iter()
            .find(|row| row.symbol.as_ref() == Some(symbol))
            .and_then(|row| row.mark_price)
            .filter(|price| *price > Decimal::ZERO)
            .expect("the venue states a mark price")
    }

    /// A BUY at half the mark price rests. The venue's `PERCENT_PRICE` filter bounds a BUY
    /// only from above: <https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/common-definition>
    fn resting_buy_price(mark: Decimal) -> Decimal {
        (mark * Decimal::new(5, 1)).round_dp(1)
    }

    /// REST flow shared shape: open a minimal market position, place a
    /// close-position `STOP_MARKET` algo order, read it back, cancel it,
    /// flatten, verify the venue holds nothing, then check both echoes.
    #[tokio::test]
    #[ignore = "authorized credentialed probe that opens and closes a Demo BTCUSDT position and places one algo order; never runs in normal CI"]
    async fn usdm_close_position_algo_echoes_gte_gtc_and_cleans_up() {
        let _venue = VENUE.lock().await;
        let target = Target::today("demo-gte-gtc-usdm").unwrap();
        let recorder = Recorder::default();
        let relay = recorder.rest("https://demo-fapi.binance.com").await;
        let client = usdm::RestClient::new(
            usdm::Config::new(usdm::Environment::Demo)
                .unwrap()
                .rest_url(&relay.url)
                .unwrap()
                .credentials(credentials()),
        )
        .unwrap();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let before = usdm_holdings(&client, &symbol).await.unwrap();
        assert!(before.nothing(), "not ours to close: {before:?}");
        let key = client
            .start_user_data_stream(&StartUserDataStream::new(), deadline())
            .await
            .unwrap()
            .data
            .listen_key
            .unwrap();
        let listener = recorder
            .listen(
                &format!("wss://demo-fstream.binance.com/private/ws/{}", key.as_str()),
                QUIET,
            )
            .await;
        let flow = usdm_algo_flow(&client, &symbol).await;
        // Owned cleanup on every path: cancel the algo, flatten, verify.
        let _ = client
            .cancel_algo_order(
                &CancelAlgoOrder::new().client_algo_id(client_order_id("echo181/algo")),
                deadline(),
            )
            .await;
        let closed = usdm_close_out(&client, &symbol, PAUSE).await;
        let heard = listener.finish().await;
        let _ = client
            .close_user_data_stream(&CloseUserDataStream::new(), deadline())
            .await;
        let outcome = closed.and(heard).and(told(flow));
        let (placed, queried) = target
            .end_run(
                &recorder,
                [relay],
                "usdm",
                "https://demo-fapi.binance.com",
                outcome,
            )
            .await
            .unwrap();
        assert_eq!(placed, Some(usdm::enums::TimeInForce::GteGtc));
        assert_eq!(queried, Some(usdm::enums::TimeInForce::GteGtc));
    }

    /// The time in force echoed by the placement and query replies. Nothing
    /// panics once the position is open, so the caller always cleans up.
    async fn usdm_algo_flow(
        client: &usdm::RestClient,
        symbol: &Symbol,
    ) -> Result<
        (
            Option<usdm::enums::TimeInForce>,
            Option<usdm::enums::TimeInForce>,
        ),
        Error,
    > {
        let mode = client
            .get_current_position_mode(&GetCurrentPositionMode::new(), deadline())
            .await?;
        assert_eq!(mode.data.dual_side_position, Some(false), "one-way probe");
        let mark = client
            .mark_price(&MarkPrice::new().symbol(symbol.clone()), deadline())
            .await?;
        let usdm::rest_models::MarkPriceResponse::Variant1(mark) = mark.data else {
            panic!("single-symbol mark price required");
        };
        let mark_price = mark.mark_price.unwrap();
        client
            .new_order(
                &UsdmNewOrder::new()
                    .symbol(symbol.clone())
                    .side("BUY")
                    .type_value("MARKET")
                    .quantity(Decimal::new(2, 3))
                    .new_client_order_id(client_order_id("echo181/open")),
                deadline(),
            )
            .await?;
        let trigger = (mark_price * Decimal::new(9, 1)).round_dp(2);
        let algo = UsdmNewAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(symbol.clone())
            .side("SELL")
            .type_value("STOP_MARKET")
            .trigger_price(trigger)
            .close_position("true")
            .client_algo_id(client_order_id("echo181/algo"))
            .build()?;
        let placed = client.new_algo_order(&algo, deadline()).await?;
        let queried = client
            .query_algo_order(
                &QueryAlgoOrder::new().client_algo_id(client_order_id("echo181/algo")),
                deadline(),
            )
            .await?;
        Ok((placed.data.time_in_force, queried.data.time_in_force))
    }

    #[tokio::test]
    #[ignore = "authorized credentialed probe that opens and closes a Demo BTCUSD_PERP position and places one algo order; never runs in normal CI"]
    async fn coinm_close_position_algo_echoes_gte_gtc_and_cleans_up() {
        let _venue = VENUE.lock().await;
        let target = Target::today("demo-gte-gtc-coinm").unwrap();
        let recorder = Recorder::default();
        let relay = recorder.rest("https://demo-dapi.binance.com").await;
        let client = coinm::RestClient::new(
            coinm::Config::new(coinm::Environment::Demo)
                .unwrap()
                .rest_url(&relay.url)
                .unwrap()
                .credentials(credentials()),
        )
        .unwrap();
        let symbol = Symbol::new("BTCUSD_PERP").unwrap();
        let before = coinm_holdings(&client, &symbol).await.unwrap();
        assert!(before.nothing(), "not ours to close: {before:?}");
        let mark = coinm_mark_price(&client, &symbol).await;
        let listener = coinm_listener(&client, &recorder).await;
        let flow = coinm_algo_flow(&client, &symbol, mark).await;
        // Owned cleanup on every path: cancel the algo, flatten, verify.
        let _ = client
            .cancel_algo_order(
                &CoinmCancelAlgoOrder::new().client_algo_id(client_order_id("echo181/cm-algo")),
                deadline(),
            )
            .await;
        let closed = coinm_close_out(&client, &symbol, "echo181/cm-close", PAUSE).await;
        let heard = listener.finish().await;
        let _ = client
            .close_user_data_stream(&CoinmCloseUserDataStream::new(), deadline())
            .await;
        let outcome = closed.and(heard).and(told(flow));
        let (placed, queried) = target
            .end_run(
                &recorder,
                [relay],
                "coinm",
                "https://demo-dapi.binance.com",
                outcome,
            )
            .await
            .unwrap();
        assert_eq!(placed, Some(coinm::enums::TimeInForce::GteGtc));
        assert_eq!(queried, Some(coinm::enums::TimeInForce::GteGtc));
    }

    /// Records the COIN-M user events from now on. Called before anything is placed, so a
    /// stream that cannot be opened may panic.
    async fn coinm_listener(client: &coinm::RestClient, recorder: &Recorder) -> Listener {
        let key = client
            .start_user_data_stream(&CoinmStartUserDataStream::new(), deadline())
            .await
            .unwrap()
            .data
            .listen_key
            .unwrap();
        let url = format!("wss://demo-dstream.binance.com/ws/{}", key.as_str());
        recorder.listen(&url, QUIET).await
    }

    /// The COIN-M counterpart of [`usdm_algo_flow`], with the same rule: nothing
    /// panics once the position is open.
    async fn coinm_algo_flow(
        client: &coinm::RestClient,
        symbol: &Symbol,
        mark: Decimal,
    ) -> Result<
        (
            Option<coinm::enums::TimeInForce>,
            Option<coinm::enums::TimeInForce>,
        ),
        Error,
    > {
        client
            .new_order(
                &CoinmNewOrder::new()
                    .symbol(symbol.clone())
                    .side("BUY")
                    .type_value("MARKET")
                    .quantity(Decimal::ONE)
                    .new_client_order_id(client_order_id("echo181/cm-open")),
                deadline(),
            )
            .await?;
        let algo = CoinmNewAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(symbol.clone())
            .side("SELL")
            .type_value("STOP_MARKET")
            .trigger_price((mark * Decimal::new(9, 1)).round_dp(1))
            .close_position("true")
            .client_algo_id(client_order_id("echo181/cm-algo"))
            .build()?;
        let placed = client.new_algo_order(&algo, deadline()).await?;
        let queried = client
            .query_algo_order(
                &CoinmQueryAlgoOrder::new().client_algo_id(client_order_id("echo181/cm-algo")),
                deadline(),
            )
            .await?;
        Ok((placed.data.time_in_force, queried.data.time_in_force))
    }

    /// COIN-M WebSocket API: the HMAC key cannot log a session in (-4056 on
    /// the 2026-12-12 run), so every request is signed individually by the
    /// client, exactly as a caller would send it.
    #[tokio::test]
    #[ignore = "authorized credentialed probe that places, modifies and cancels a Demo BTCUSD_PERP order; never runs in normal CI"]
    async fn coinm_websocket_order_echoes_carry_typed_fields_and_clean_up() {
        let _venue = VENUE.lock().await;
        let target = Target::today("demo-coinm-ws-order-echo").unwrap();
        let recorder = Recorder::default();
        let venue = "wss://testnet.binancefuture.com/ws-dapi/v1";
        let rest_relay = recorder.rest("https://demo-dapi.binance.com").await;
        let relay = recorder.websocket_api(venue).await;
        let config = coinm::Config::new(coinm::Environment::Demo)
            .unwrap()
            .rest_url(&rest_relay.url)
            .unwrap()
            .websocket_url(&relay.url)
            .unwrap()
            .credentials(credentials());
        let rest = coinm::RestClient::new(config.clone()).unwrap();
        let symbol = Symbol::new("BTCUSD_PERP").unwrap();
        let before = coinm_holdings(&rest, &symbol).await.unwrap();
        assert!(before.nothing(), "not ours to close: {before:?}");
        let price = resting_buy_price(coinm_mark_price(&rest, &symbol).await);
        let listener = coinm_listener(&rest, &recorder).await;
        let (client, mut events, driver) = coinm::WsClient::connect(config).await.unwrap();
        let driver = tokio::spawn(driver.run());
        let _ = events.recv().await;
        let flow = coinm_ws_flow(&client, &symbol, price).await;
        // Owned cleanup on every path. The client order ID names the order even
        // when its placement reply was lost, and REST still works if the socket died.
        let cancelled = client
            .cancel_order(
                &CancelOrder::new()
                    .symbol(symbol.clone())
                    .orig_client_order_id(client_order_id("echo181wsplace"))
                    .build()
                    .unwrap(),
                RequestId::new("echo181cancel").unwrap(),
                deadline(),
            )
            .await;
        if cancelled.is_err() {
            let _ = rest
                .cancel_order(
                    &CoinmCancelOrder::new()
                        .symbol(symbol.clone())
                        .orig_client_order_id(client_order_id("echo181wsplace")),
                    deadline(),
                )
                .await;
        }
        // The order is meant to rest, but a market that fell to its price filled it.
        let closed = coinm_close_out(&rest, &symbol, "echo181wsclose", PAUSE).await;
        let heard = listener.finish().await;
        let _ = rest
            .close_user_data_stream(&CoinmCloseUserDataStream::new(), deadline())
            .await;
        let left = told(client.close().await);
        while events.recv().await.is_some() {}
        let stopped = told(driver.await).and_then(told);
        let outcome = closed
            .and(heard)
            .and(told(flow))
            .and_then(|(placed, modified)| Ok((placed, modified, told(cancelled)?.data)))
            .and_then(|orders| left.and(stopped).map(|()| orders));
        let (placed, modified, cancelled) = target
            .end_run(&recorder, [relay, rest_relay], "coinm", venue, outcome)
            .await
            .unwrap();
        let echoed = (
            Some(coinm::enums::PriceMatch::None),
            Some(coinm::enums::SelfTradePreventionMode::ExpireMaker),
            Some(0),
        );
        assert_eq!(
            (
                placed.price_match,
                placed.self_trade_prevention_mode,
                placed.good_till_date
            ),
            echoed
        );
        assert_eq!(
            (
                modified.price_match,
                modified.self_trade_prevention_mode,
                modified.good_till_date
            ),
            echoed
        );
        assert_eq!(
            (
                cancelled.price_match,
                cancelled.self_trade_prevention_mode,
                cancelled.good_till_date
            ),
            echoed
        );
    }

    /// Places and modifies one resting order; the caller cancels it on every path.
    async fn coinm_ws_flow(
        client: &coinm::WsClient,
        symbol: &Symbol,
        price: Decimal,
    ) -> Result<
        (
            coinm::ws_models::NewOrderResponse,
            coinm::ws_models::ModifyOrderResponse,
        ),
        Error,
    > {
        let placed = client
            .new_order(
                &WsNewOrder::new()
                    .symbol(symbol.clone())
                    .side("BUY")
                    .type_value("LIMIT")
                    .time_in_force("GTC")
                    .quantity(Decimal::ONE)
                    .price(price)
                    .new_client_order_id(client_order_id("echo181wsplace"))
                    .build()?,
                RequestId::new("echo181place")?,
                deadline(),
            )
            .await?
            .data;
        let modified = client
            .modify_order(
                &ModifyOrder::new()
                    .symbol(symbol.clone())
                    .side("BUY")
                    .quantity(Decimal::new(2, 0))
                    .price(price)
                    .order_id(placed.order_id)
                    .build()?,
                RequestId::new("echo181modify")?,
                deadline(),
            )
            .await?
            .data;
        Ok((placed, modified))
    }

    #[test]
    fn a_resting_buy_follows_the_mark_price_down() {
        // The fixed 40,000 that this replaced would have filled at the second mark.
        for (mark, price) in [(466_370, 233_185), (399_999, 200_000)] {
            assert_eq!(
                resting_buy_price(Decimal::new(mark, 1)),
                Decimal::new(price, 1)
            );
        }
    }

    /// An amount that is not stated fails the close-out and closes nothing. One that stays is
    /// sold once.
    #[tokio::test]
    async fn the_close_out_sells_a_stated_amount_once_and_an_unstated_one_never() {
        for (stated, read, sold) in [("", "[None]", 0), (r#","positionAmt":"3""#, "[Some(3)]", 1)] {
            let rows = format!(r#"[{{"symbol":"BTCUSD_PERP","positionSide":"BOTH"{stated}}}]"#);
            let markets = Markets::new(&rows).await;
            let usdm = Symbol::new("BTCUSDT").unwrap();
            let coinm = Symbol::new("BTCUSD_PERP").unwrap();
            for answer in [
                usdm_close_out(&markets.usdm, &usdm, Duration::ZERO).await,
                coinm_close_out(&markets.coinm, &coinm, "close", Duration::ZERO).await,
            ] {
                let left = answer.unwrap_err();
                assert!(left.starts_with("not proven empty"), "{left}");
                assert!(left.contains(read), "{left}");
            }
            for orders in markets.orders() {
                assert_eq!(orders.len(), sold, "{orders:?}");
                for order in orders {
                    for (name, value) in
                        [("side", "SELL"), ("quantity", "3"), ("reduceOnly", "true")]
                    {
                        assert_eq!(order[name], value, "{order:?}");
                    }
                }
            }
        }
    }
}
