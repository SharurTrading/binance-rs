// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed Demo probes for issue #181: the
//! `GTE_GTC` close-position echo on both futures markets and the COIN-M
//! WebSocket API order-result fields. These probes never run in normal CI
//! (`--ignored` only) and require operator authorization (BN-VALIDATE-01):
//! each closes or cancels its own testnet orders on every path, verifies
//! nothing is left open, and only then checks the echoes. Credentials are
//! read from the environment (`TEST_KEY`, `TEST_SECRET`) and never logged.
//! The 2026-12-12 recordings live in
//! `tests/fixtures/demo-gte-gtc-2026-12-12.json` and
//! `tests/fixtures/demo-coinm-ws-order-echo-2026-12-12.json`; the
//! deterministic replay lives in `tests/demo_order_echo_contract.rs`.

#[cfg(test)]
mod tests {
    use binance_client::coinm::ws_requests::{CancelOrder, ModifyOrder, NewOrder as WsNewOrder};
    use binance_client::usdm::rest_requests::{
        CancelAlgoOrder, CurrentAllAlgoOpenOrders, CurrentAllOpenOrders, GetCurrentPositionMode,
        MarkPrice, NewAlgoOrder as UsdmNewAlgoOrder, NewOrder as UsdmNewOrder,
        PositionInformationV3, QueryAlgoOrder,
    };
    use binance_client::{
        ClientOrderId, Credentials, Decimal, Error, RequestId, Symbol, coinm, usdm,
    };
    use std::time::Duration;

    fn deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(20)
    }

    fn credentials() -> Credentials {
        let key = std::env::var("TEST_KEY").expect("TEST_KEY set for the authorized probe");
        let secret = std::env::var("TEST_SECRET").expect("TEST_SECRET set");
        Credentials::hmac(&key, &secret).expect("valid demo credentials")
    }

    /// The three probes share one operator account; the venue assertions
    /// (flat, no open orders) are only meaningful one probe at a time.
    static VENUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn client_order_id(value: &str) -> ClientOrderId {
        ClientOrderId::new(value).expect("synthetic client id")
    }

    /// REST flow shared shape: open a minimal market position, place a
    /// close-position `STOP_MARKET` algo order, read it back, cancel it,
    /// flatten, verify the venue holds nothing, then check both echoes.
    #[tokio::test]
    #[ignore = "authorized credentialed demo probe; never runs in normal CI"]
    async fn usdm_close_position_algo_echoes_gte_gtc_and_cleans_up() {
        let _venue = VENUE.lock().await;
        let client = usdm::RestClient::new(
            usdm::Config::new(usdm::Environment::Demo)
                .unwrap()
                .credentials(credentials()),
        )
        .unwrap();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let flow = usdm_algo_flow(&client, &symbol).await;
        // Owned cleanup on every path: cancel the algo, flatten, verify.
        let _ = client
            .cancel_algo_order(
                &CancelAlgoOrder::new().client_algo_id(client_order_id("echo181/algo")),
                deadline(),
            )
            .await;
        let _ = client
            .new_order(
                &UsdmNewOrder::new()
                    .symbol(symbol.clone())
                    .side("SELL")
                    .type_value("MARKET")
                    .quantity(Decimal::new(2, 3))
                    .reduce_only("true")
                    .new_client_order_id(client_order_id("echo181/close")),
                deadline(),
            )
            .await;
        let mut flat = false;
        for _ in 0..20 {
            let positions = client
                .position_information_v3(
                    &PositionInformationV3::new().symbol(symbol.clone()),
                    deadline(),
                )
                .await
                .unwrap();
            flat = positions
                .data
                .iter()
                .all(|p| p.position_amt == Some(Decimal::ZERO) || p.position_amt.is_none());
            if flat {
                break;
            }
        }
        assert!(flat, "flat");
        assert_eq!(
            client
                .current_all_open_orders(
                    &CurrentAllOpenOrders::new().symbol(symbol.clone()),
                    deadline()
                )
                .await
                .unwrap()
                .data,
            Vec::new()
        );
        assert_eq!(
            client
                .current_all_algo_open_orders(
                    &CurrentAllAlgoOpenOrders::new().symbol(symbol),
                    deadline()
                )
                .await
                .unwrap()
                .data,
            Vec::new()
        );
        let (placed, queried) = flow.unwrap();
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
    #[ignore = "authorized credentialed demo probe; never runs in normal CI"]
    async fn coinm_close_position_algo_echoes_gte_gtc_and_cleans_up() {
        use binance_client::coinm::rest_requests::{
            CancelAlgoOrder as CoinmCancelAlgoOrder, CurrentAllOpenOrders as CoinmOpenOrders,
            NewOrder as CoinmNewOrder, OpenAlgoOrders, PositionInformation,
        };
        let _venue = VENUE.lock().await;
        let client = coinm::RestClient::new(
            coinm::Config::new(coinm::Environment::Demo)
                .unwrap()
                .credentials(credentials()),
        )
        .unwrap();
        let symbol = Symbol::new("BTCUSD_PERP").unwrap();
        let flow = coinm_algo_flow(&client, &symbol).await;
        // Owned cleanup on every path: cancel the algo, flatten, verify.
        let _ = client
            .cancel_algo_order(
                &CoinmCancelAlgoOrder::new().client_algo_id(client_order_id("echo181/cm-algo")),
                deadline(),
            )
            .await;
        let _ = client
            .new_order(
                &CoinmNewOrder::new()
                    .symbol(symbol.clone())
                    .side("SELL")
                    .type_value("MARKET")
                    .quantity(Decimal::ONE)
                    .reduce_only("true")
                    .new_client_order_id(client_order_id("echo181/cm-close")),
                deadline(),
            )
            .await;
        // The reduce-only close fills asynchronously on the Demo book; poll
        // the venue read until it reports flat instead of racing the fill.
        let mut flat = false;
        for _ in 0..20 {
            let positions = client
                .position_information(
                    &PositionInformation::new().pair(Symbol::new("BTCUSD").unwrap()),
                    deadline(),
                )
                .await
                .unwrap();
            flat = positions
                .data
                .iter()
                .all(|p| p.position_amt == Some(Decimal::ZERO) || p.position_amt.is_none());
            if flat {
                break;
            }
        }
        assert!(flat, "flat");
        assert_eq!(
            client
                .current_all_open_orders(&CoinmOpenOrders::new().symbol(symbol.clone()), deadline())
                .await
                .unwrap()
                .data,
            Vec::new()
        );
        assert_eq!(
            client
                .open_algo_orders(&OpenAlgoOrders::new().symbol(symbol), deadline())
                .await
                .unwrap()
                .data,
            Vec::new()
        );
        let (placed, listed) = flow.unwrap();
        assert_eq!(placed, Some(coinm::enums::TimeInForce::GteGtc));
        assert_eq!(listed, Some(coinm::enums::TimeInForce::GteGtc));
    }

    /// The COIN-M counterpart of [`usdm_algo_flow`], with the same rule: nothing
    /// panics once the position is open.
    async fn coinm_algo_flow(
        client: &coinm::RestClient,
        symbol: &Symbol,
    ) -> Result<
        (
            Option<coinm::enums::TimeInForce>,
            Option<coinm::enums::TimeInForce>,
        ),
        Error,
    > {
        use binance_client::coinm::rest_requests::{
            NewAlgoOrder as CoinmNewAlgoOrder, NewOrder as CoinmNewOrder, OpenAlgoOrders,
            PositionInformation,
        };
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
        let positions = client
            .position_information(
                &PositionInformation::new().pair(Symbol::new("BTCUSD").unwrap()),
                deadline(),
            )
            .await?;
        let entry = positions
            .data
            .iter()
            .find(|p| p.symbol == Some(symbol.clone()))
            .and_then(|p| p.entry_price)
            .filter(|price| *price > Decimal::ZERO)
            .ok_or(Error::Gap("opened position entry price required"))?;
        let trigger = (entry * Decimal::new(9, 1)).round_dp(1);
        let algo = CoinmNewAlgoOrder::new()
            .algo_type("CONDITIONAL")
            .symbol(symbol.clone())
            .side("SELL")
            .type_value("STOP_MARKET")
            .trigger_price(trigger)
            .close_position("true")
            .client_algo_id(client_order_id("echo181/cm-algo"))
            .build()?;
        let placed = client.new_algo_order(&algo, deadline()).await?;
        let open_algos = client
            .open_algo_orders(&OpenAlgoOrders::new().symbol(symbol.clone()), deadline())
            .await?;
        let listed = open_algos
            .data
            .into_iter()
            .find(|row| row.client_algo_id == Some(client_order_id("echo181/cm-algo")))
            .ok_or(Error::Gap("placed algo order must be listed"))?;
        Ok((placed.data.time_in_force, listed.time_in_force))
    }

    /// COIN-M WebSocket API: the HMAC key cannot log a session in (-4056 on
    /// the 2026-12-12 run), so every request is signed individually by the
    /// client, exactly as a caller would send it.
    #[tokio::test]
    #[ignore = "authorized credentialed demo probe; never runs in normal CI"]
    async fn coinm_websocket_order_echoes_carry_typed_fields_and_clean_up() {
        use binance_client::coinm::rest_requests::{
            CancelOrder as CoinmCancelOrder, CurrentAllOpenOrders as CoinmOpenOrders,
        };
        let _venue = VENUE.lock().await;
        let config = coinm::Config::new(coinm::Environment::Demo)
            .unwrap()
            .credentials(credentials());
        let rest = coinm::RestClient::new(config.clone()).unwrap();
        let (client, mut events, driver) = coinm::WsClient::connect(config).await.unwrap();
        let driver = tokio::spawn(driver.run());
        let _ = events.recv().await;
        let symbol = Symbol::new("BTCUSD_PERP").unwrap();
        let flow = coinm_ws_flow(&client, &symbol).await;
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
        assert_eq!(
            rest.current_all_open_orders(&CoinmOpenOrders::new().symbol(symbol), deadline())
                .await
                .unwrap()
                .data,
            Vec::new()
        );
        client.close().await.unwrap();
        while events.recv().await.is_some() {}
        driver.await.unwrap().unwrap();
        let (placed, modified) = flow.unwrap();
        let cancelled = cancelled.unwrap().data;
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
                    .price(Decimal::new(40_000, 0))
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
                    .price(Decimal::new(40_000, 0))
                    .order_id(placed.order_id)
                    .build()?,
                RequestId::new("echo181modify")?,
                deadline(),
            )
            .await?
            .data;
        Ok((placed, modified))
    }
}
