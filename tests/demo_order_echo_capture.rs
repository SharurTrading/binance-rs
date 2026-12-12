// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed Demo probes for issue #181: the
//! `GTE_GTC` close-position echo on both futures markets and the COIN-M
//! WebSocket API order-result fields. These probes never run in normal CI
//! (`--ignored` only) and require operator authorization (BN-VALIDATE-01):
//! each places and fully closes or cancels its own testnet orders, then
//! verifies nothing is left open. Credentials are read from the environment
//! (`TEST_KEY`, `TEST_SECRET`) and never logged. The 2026-12-12 recordings
//! live in `tests/fixtures/demo-gte-gtc-2026-12-12.json` and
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
    /// close-position `STOP_MARKET` algo order, observe `GTE_GTC`, cancel it,
    /// flatten, and verify the venue holds nothing.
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
        flow.unwrap();
    }

    async fn usdm_algo_flow(client: &usdm::RestClient, symbol: &Symbol) -> Result<(), Error> {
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
        assert_eq!(
            placed.data.time_in_force,
            Some(usdm::enums::TimeInForce::GteGtc),
            "close-position echo"
        );
        let queried = client
            .query_algo_order(
                &QueryAlgoOrder::new().client_algo_id(client_order_id("echo181/algo")),
                deadline(),
            )
            .await?;
        assert_eq!(
            queried.data.time_in_force,
            Some(usdm::enums::TimeInForce::GteGtc)
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "authorized credentialed demo probe; never runs in normal CI"]
    async fn coinm_close_position_algo_echoes_gte_gtc_and_cleans_up() {
        use binance_client::coinm::rest_requests::{
            CancelAlgoOrder as CoinmCancelAlgoOrder, CurrentAllOpenOrders as CoinmOpenOrders,
            NewOrder as CoinmNewOrder, PositionInformation,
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
                .current_all_open_orders(&CoinmOpenOrders::new().symbol(symbol), deadline())
                .await
                .unwrap()
                .data,
            Vec::new()
        );
        flow.unwrap();
    }

    async fn coinm_algo_flow(client: &coinm::RestClient, symbol: &Symbol) -> Result<(), Error> {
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
            .expect("opened position entry price");
        assert!(entry > Decimal::ZERO, "filled entry price");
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
        assert_eq!(
            placed.data.time_in_force,
            Some(coinm::enums::TimeInForce::GteGtc),
            "close-position echo"
        );
        let open_algos = client
            .open_algo_orders(&OpenAlgoOrders::new().symbol(symbol.clone()), deadline())
            .await?;
        let queried = open_algos
            .data
            .iter()
            .find(|row| row.client_algo_id == Some(client_order_id("echo181/cm-algo")))
            .expect("placed algo order listed");
        assert_eq!(
            queried.time_in_force,
            Some(coinm::enums::TimeInForce::GteGtc)
        );
        Ok(())
    }

    /// COIN-M WebSocket API: the HMAC key cannot log a session in (-4056 on
    /// the 2026-12-12 run), so every request is signed individually by the
    /// client, exactly as a caller would send it.
    #[tokio::test]
    #[ignore = "authorized credentialed demo probe; never runs in normal CI"]
    async fn coinm_websocket_order_echoes_carry_typed_fields_and_clean_up() {
        let _venue = VENUE.lock().await;
        let (client, mut events, driver) = coinm::WsClient::connect(
            coinm::Config::new(coinm::Environment::Demo)
                .unwrap()
                .credentials(credentials()),
        )
        .await
        .unwrap();
        let driver = tokio::spawn(driver.run());
        let _ = events.recv().await;
        let symbol = Symbol::new("BTCUSD_PERP").unwrap();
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
                    .build()
                    .unwrap(),
                RequestId::new("echo181place").unwrap(),
                deadline(),
            )
            .await
            .unwrap();
        assert_eq!(
            placed.data.price_match,
            Some(coinm::enums::PriceMatch::None)
        );
        assert_eq!(
            placed.data.self_trade_prevention_mode,
            Some(coinm::enums::SelfTradePreventionMode::ExpireMaker)
        );
        let order_id = placed.data.order_id;
        let modified = client
            .modify_order(
                &ModifyOrder::new()
                    .symbol(symbol.clone())
                    .side("BUY")
                    .quantity(Decimal::new(2, 0))
                    .price(Decimal::new(40_000, 0))
                    .order_id(order_id)
                    .build()
                    .unwrap(),
                RequestId::new("echo181modify").unwrap(),
                deadline(),
            )
            .await
            .unwrap();
        assert_eq!(
            modified.data.price_match,
            Some(coinm::enums::PriceMatch::None)
        );
        let cancelled = client
            .cancel_order(
                &CancelOrder::new()
                    .symbol(symbol.clone())
                    .order_id(order_id)
                    .build()
                    .unwrap(),
                RequestId::new("echo181cancel").unwrap(),
                deadline(),
            )
            .await
            .unwrap();
        assert_eq!(
            cancelled.data.self_trade_prevention_mode,
            Some(coinm::enums::SelfTradePreventionMode::ExpireMaker)
        );
        assert_eq!(cancelled.data.good_till_date, Some(0));
        client.close().await.unwrap();
        while events.recv().await.is_some() {}
        driver.await.unwrap().unwrap();
    }
}
