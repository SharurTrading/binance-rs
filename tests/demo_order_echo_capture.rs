// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed Demo probes for issue #181: the
//! `GTE_GTC` close-position echo on both futures markets and the COIN-M
//! WebSocket API order-result fields. The probes never run in normal CI
//! (`--ignored` only) and require operator authorization (BN-VALIDATE-01).
//! Each one refuses to start beside an existing order or position, cancels
//! and closes what it opened on every path, and fails unless the venue then
//! shows no order and no position. Only after that does it check the echoes.
//! That cleanup rule is tested here without credentials, in normal CI.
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
#[allow(
    dead_code,
    reason = "fixture helpers are shared across integration suites"
)]
mod support;

#[cfg(test)]
#[path = "support/order_probe.rs"]
mod order_probe;

#[cfg(test)]
#[path = "support/recording.rs"]
mod recording;

#[cfg(test)]
mod tests {
    use super::order_probe::credentials;
    use super::recording::{Listener, QUIET, Recorder, Target, told};
    use super::support::{FixedClock, HttpFixture};
    use binance_client::coinm::rest_requests::{
        CancelAlgoOrder as CoinmCancelAlgoOrder, CancelOrder as CoinmCancelOrder,
        CloseUserDataStream as CoinmCloseUserDataStream, CurrentAllOpenOrders as CoinmOpenOrders,
        IndexPriceAndMarkPrice, NewAlgoOrder as CoinmNewAlgoOrder, NewOrder as CoinmNewOrder,
        OpenAlgoOrders, PositionInformation, QueryAlgoOrder as CoinmQueryAlgoOrder,
        StartUserDataStream as CoinmStartUserDataStream,
    };
    use binance_client::coinm::ws_requests::{CancelOrder, ModifyOrder, NewOrder as WsNewOrder};
    use binance_client::usdm::rest_requests::{
        CancelAlgoOrder, CloseUserDataStream, CurrentAllAlgoOpenOrders, CurrentAllOpenOrders,
        GetCurrentPositionMode, MarkPrice, NewAlgoOrder as UsdmNewAlgoOrder,
        NewOrder as UsdmNewOrder, PositionInformationV3, QueryAlgoOrder, StartUserDataStream,
    };
    use binance_client::{
        ClientOrderId, Credentials, Decimal, Error, RequestId, Symbol, WeightPools, coinm, usdm,
    };
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::Arc;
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

    /// What the venue shows for the probed symbol.
    #[derive(Clone, Debug, PartialEq)]
    struct Holdings {
        orders: usize,
        algo_orders: usize,
        /// One amount per position row; `None` where the venue stated none.
        positions: Vec<Option<Decimal>>,
    }

    impl Holdings {
        /// An amount the venue did not state is not proof of a flat position.
        fn nothing(&self) -> bool {
            self.orders == 0
                && self.algo_orders == 0
                && self
                    .positions
                    .iter()
                    .all(|amount| *amount == Some(Decimal::ZERO))
        }
    }

    /// Closes the position a probe still holds, and succeeds only once the venue shows
    /// nothing left. Otherwise the error says what remains, so the operator can act.
    ///
    /// The close is sent once, and only when no order rests, since an open order can still
    /// change the position. The venue must show nothing twice in a row, because the position
    /// read can lag: both markets' position pages send readers who need timeliness to the
    /// user data stream.
    async fn close_out(
        read: impl AsyncFn() -> Result<Holdings, Error>,
        close: impl AsyncFn(Decimal) -> Result<(), Error>,
    ) -> Result<(), String> {
        let mut closed = None;
        let mut last = None;
        let mut empty_reads = 0;
        for _ in 0..20 {
            let seen = read().await;
            empty_reads = match &seen {
                Ok(holdings) if holdings.nothing() => empty_reads + 1,
                _ => 0,
            };
            if empty_reads == 2 {
                return Ok(());
            }
            if let Ok(holdings) = &seen
                && holdings.orders == 0
                && closed.is_none()
                && let Some(amount) = holdings
                    .positions
                    .iter()
                    .flatten()
                    .copied()
                    .find(|amount| *amount > Decimal::ZERO)
            {
                closed = Some(close(amount).await);
            }
            last = Some(seen);
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(format!(
            "not proven empty: last read {last:?}, close {closed:?}"
        ))
    }

    /// Orders are read before positions, so a fill between the reads is still seen.
    async fn usdm_holdings(client: &usdm::RestClient, symbol: &Symbol) -> Result<Holdings, Error> {
        let orders = client
            .current_all_open_orders(
                &CurrentAllOpenOrders::new().symbol(symbol.clone()),
                deadline(),
            )
            .await?;
        let algo_orders = client
            .current_all_algo_open_orders(
                &CurrentAllAlgoOpenOrders::new().symbol(symbol.clone()),
                deadline(),
            )
            .await?;
        // This read lists only symbols with a position or an open order:
        // <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#position-information-v3>
        let positions = client
            .position_information_v3(
                &PositionInformationV3::new().symbol(symbol.clone()),
                deadline(),
            )
            .await?;
        Ok(Holdings {
            orders: orders.data.len(),
            algo_orders: algo_orders.data.len(),
            positions: positions.data.iter().map(|row| row.position_amt).collect(),
        })
    }

    /// The COIN-M counterpart of [`usdm_holdings`]. This market lists flat symbols too, so
    /// a missing row is an amount the venue did not state:
    /// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#position-information>
    async fn coinm_holdings(
        client: &coinm::RestClient,
        symbol: &Symbol,
    ) -> Result<Holdings, Error> {
        let orders = client
            .current_all_open_orders(&CoinmOpenOrders::new().symbol(symbol.clone()), deadline())
            .await?;
        let algo_orders = client
            .open_algo_orders(&OpenAlgoOrders::new().symbol(symbol.clone()), deadline())
            .await?;
        let rows = client
            .position_information(
                &PositionInformation::new().pair(Symbol::new("BTCUSD")?),
                deadline(),
            )
            .await?;
        let mut positions: Vec<_> = rows
            .data
            .iter()
            .filter(|row| row.symbol.as_ref() == Some(symbol))
            .map(|row| row.position_amt)
            .collect();
        if positions.is_empty() {
            positions.push(None);
        }
        Ok(Holdings {
            orders: orders.data.len(),
            algo_orders: algo_orders.data.len(),
            positions,
        })
    }

    /// Sells `amount` contracts, and never more than the position holds.
    async fn coinm_close(
        client: &coinm::RestClient,
        symbol: &Symbol,
        amount: Decimal,
        id: &str,
    ) -> Result<(), Error> {
        client
            .new_order(
                &CoinmNewOrder::new()
                    .symbol(symbol.clone())
                    .side("SELL")
                    .type_value("MARKET")
                    .quantity(amount)
                    .reduce_only("true")
                    .new_client_order_id(client_order_id(id)),
                deadline(),
            )
            .await
            .map(drop)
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
        let closed = close_out(
            async || usdm_holdings(&client, &symbol).await,
            async |amount| {
                client
                    .new_order(
                        &UsdmNewOrder::new()
                            .symbol(symbol.clone())
                            .side("SELL")
                            .type_value("MARKET")
                            .quantity(amount)
                            .reduce_only("true")
                            .new_client_order_id(client_order_id("echo181/close")),
                        deadline(),
                    )
                    .await
                    .map(drop)
            },
        )
        .await;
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
        let closed = close_out(
            async || coinm_holdings(&client, &symbol).await,
            async |amount| coinm_close(&client, &symbol, amount, "echo181/cm-close").await,
        )
        .await;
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
        let closed = close_out(
            async || coinm_holdings(&rest, &symbol).await,
            async |amount| coinm_close(&rest, &symbol, amount, "echo181wsclose").await,
        )
        .await;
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

    fn holding(orders: usize, algo_orders: usize, positions: &[Option<Decimal>]) -> Holdings {
        Holdings {
            orders,
            algo_orders,
            positions: positions.to_vec(),
        }
    }

    /// Runs [`close_out`] over scripted reads, the last one repeating, and returns its
    /// answer with the amounts it closed.
    async fn scripted(reads: Vec<Result<Holdings, Error>>) -> (Result<(), String>, Vec<Decimal>) {
        let reads = RefCell::new(VecDeque::from(reads));
        let closes = RefCell::new(Vec::new());
        let answer = close_out(
            async || {
                let mut reads = reads.borrow_mut();
                match reads.front() {
                    Some(Ok(last)) if reads.len() == 1 => Ok(last.clone()),
                    _ => reads.pop_front().unwrap(),
                }
            },
            async |amount| {
                closes.borrow_mut().push(amount);
                Ok(())
            },
        )
        .await;
        (answer, closes.into_inner())
    }

    #[tokio::test(start_paused = true)]
    async fn cleanup_closes_a_resting_order_that_filled_instead() {
        let two = Some(Decimal::TWO);
        let flat = Some(Decimal::ZERO);
        let (answer, closes) = scripted(vec![
            // The fill is not final while the order is still open.
            Ok(holding(1, 0, &[Some(Decimal::ONE)])),
            Err(Error::Closed),
            Ok(holding(0, 0, &[two])),
            // The close fills later; it is not sent again.
            Ok(holding(0, 0, &[two])),
            Ok(holding(0, 0, &[flat])),
        ])
        .await;
        assert_eq!(answer, Ok(()));
        assert_eq!(closes, [Decimal::TWO]);
    }

    #[tokio::test(start_paused = true)]
    async fn cleanup_closes_a_fill_that_reaches_the_position_read_late() {
        let flat = Some(Decimal::ZERO);
        let (answer, closes) = scripted(vec![
            Ok(holding(0, 0, &[flat])),
            Ok(holding(0, 0, &[Some(Decimal::ONE)])),
            Ok(holding(0, 0, &[flat])),
        ])
        .await;
        assert_eq!(answer, Ok(()));
        assert_eq!(closes, [Decimal::ONE]);
    }

    /// Neither a position nor a failed read may stand between the two empty reads.
    #[tokio::test(start_paused = true)]
    async fn cleanup_needs_two_empty_reads_in_a_row() {
        let empty = || Ok(holding(0, 0, &[Some(Decimal::ZERO)]));
        let held = || Ok(holding(0, 0, &[Some(Decimal::ONE)]));
        for between in [held(), Err(Error::Closed)] {
            let case = format!("{between:?}");
            let (answer, closes) = scripted(vec![empty(), between, empty(), held()]).await;
            assert!(answer.is_err(), "{case}");
            assert_eq!(closes, [Decimal::ONE], "{case}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cleanup_fails_while_the_venue_has_not_shown_it_empty() {
        let flat = Some(Decimal::ZERO);
        for left in [
            holding(0, 0, &[None]),
            holding(0, 0, &[flat, None]),
            holding(1, 0, &[flat]),
            holding(0, 1, &[flat]),
            // A short is not something a probe opened.
            holding(0, 0, &[Some(Decimal::NEGATIVE_ONE)]),
        ] {
            let (answer, closes) = scripted(vec![Ok(left.clone())]).await;
            assert!(answer.unwrap_err().contains(&format!("{left:?}")));
            assert_eq!(closes, [], "{left:?}");
        }
    }

    /// USD-M leaves a flat symbol out of its position read; COIN-M lists it.
    #[tokio::test]
    async fn an_empty_position_read_is_flat_on_usdm_only() {
        let credentials = || Credentials::hmac("synthetic-key", "synthetic-secret").unwrap();
        let clock = Arc::new(FixedClock(1_700_000_001_000));
        let fixture = HttpFixture::new(200, "", "[]", None, false).await;
        let usdm = usdm::RestClient::new(
            usdm::Config::with_pools(usdm::Environment::Demo, &WeightPools::new())
                .unwrap()
                .rest_url(&fixture.url)
                .unwrap()
                .clock(clock.clone())
                .credentials(credentials()),
        )
        .unwrap();
        let coinm = coinm::RestClient::new(
            coinm::Config::with_pools(coinm::Environment::Demo, &WeightPools::new())
                .unwrap()
                .rest_url(&fixture.url)
                .unwrap()
                .clock(clock)
                .credentials(credentials()),
        )
        .unwrap();
        let read = usdm_holdings(&usdm, &Symbol::new("BTCUSDT").unwrap()).await;
        assert!(read.unwrap().nothing());
        let read = coinm_holdings(&coinm, &Symbol::new("BTCUSD_PERP").unwrap()).await;
        assert_eq!(read.unwrap(), holding(0, 0, &[None]));
        fixture.finish().await;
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
}
