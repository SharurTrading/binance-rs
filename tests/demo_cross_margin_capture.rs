// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed demo capture of cross-margin position
//! `ACCOUNT_UPDATE` evidence for issue #69.
//!
//! These probes never run in normal CI (`--ignored` only) and require the
//! operator's explicit authorization (BN-VALIDATE-01): each probe places and
//! fully closes one minimal demo market position on its market, and refuses
//! to start unless `TEST_PLACES_DEMO_ORDERS` is `1`. Credentials
//! are read from the environment (`TEST_KEY`, `TEST_SECRET`); they, the listen
//! key, signed URLs and authentication payloads are never logged. Every order
//! reply and user event is kept as it arrived, in memory only; what is written to
//! `tests/fixtures`, dated by its run, holds stand-ins for the account's
//! identifiers and amounts.
//!
//! Cleanup is owned on every exit path, not only the happy one (BN-ORDER-01:
//! a timeout or failed read does not cancel the open order): after the open
//! order is accepted, the round trip returns a typed result — malformed
//! frames and unconfirmed fills are errors, never panics or unbounded waits —
//! and an unconditional cleanup routine reads the venue, flattens any held
//! position reduce-only, cancels stray orders, closes the listen key,
//! and prints the final held state. The cleanup outcome is then
//! verified: the probe fails rather than passing while holding venue state.
//! The replies and events are written before it fails, so a failed run still shows
//! what came.

#[cfg(test)]
#[path = "support/order_probe.rs"]
mod order_probe;

#[cfg(test)]
#[allow(dead_code, reason = "shared recorder; this probe reads its own stream")]
#[path = "support/recording.rs"]
mod recording;

#[cfg(test)]
#[path = "support/recording_folder.rs"]
mod recording_folder;

#[cfg(test)]
#[allow(dead_code, reason = "shared fixtures; only the HTTP one is used here")]
mod support;

#[cfg(test)]
mod tests {
    use super::order_probe::credentials;
    use super::recording::{INCOMPLETE_NOTE, Recorder, Relay, SCRUB_NOTE, Target, connect, told};
    use super::recording_folder::Folder;
    use super::support::HttpFixture;
    use binance_client::{ClientOrderId, Credentials, Decimal, Symbol};
    use futures_util::{SinkExt, Stream, StreamExt};
    use serde_json::{Value, json};
    use std::time::Duration;
    use tokio_websockets::Message;

    fn deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(15)
    }

    /// How long a leg waits for its next frame.
    const ARRIVAL: Duration = Duration::from_secs(30);
    /// How long the stream stays silent once the round trip is complete.
    const SETTLED: Duration = Duration::from_secs(5);

    /// What a recording says about the market of its round trip.
    struct Market {
        name: &'static str,
        symbol: &'static str,
        rest: &'static str,
        streams: &'static str,
        stream_path: &'static str,
        quantity: &'static str,
    }

    const USDM: Market = Market {
        name: "usdm",
        symbol: "BTCUSDT",
        rest: "https://demo-fapi.binance.com",
        streams: "wss://demo-fstream.binance.com",
        stream_path: "/private/ws/<listenKey>",
        quantity: "0.001",
    };
    const COINM: Market = Market {
        name: "coinm",
        symbol: "BTCUSD_PERP",
        rest: "https://demo-dapi.binance.com",
        streams: "wss://demo-dstream.binance.com",
        stream_path: "/ws/<listenKey>",
        quantity: "1",
    };

    impl Market {
        /// Ends a round trip that is already cleaned up. Writes its order replies and user
        /// events whatever the outcome, and only then passes the outcome on.
        async fn end_run(
            &self,
            target: Target,
            recorder: &Recorder,
            relay: Relay,
            dual: bool,
            outcome: Result<String, String>,
        ) -> Result<String, String> {
            relay.finish().await;
            let recording = json!({
                "run": format!("issue-69-{}-cross-margin-account-update", self.name),
                "observedAtUnixSeconds": jiff::Timestamp::now().as_second(),
                "credentialed": true,
                "scrub": SCRUB_NOTE,
                "phaseAttribution": "phase labels capture-session attribution; a delayed venue push is attributed to the leg that observed it.",
                "environment": {
                    "rest": self.rest,
                    "streams": self.streams,
                    "streamPath": self.stream_path
                },
                "market": self.name,
                "symbol": self.symbol,
                "positionMode": if dual { "hedge" } else { "one-way" },
                "restMarginType": outcome.as_deref().ok(),
                "tradedQuantity": self.quantity,
                "events": recorder.events()
            });
            target.save_with(recording, outcome)
        }
    }

    /// Record every frame, as it arrived, and add what it says to `frames`, until `stop`
    /// accepts those of this phase or `quiet` passes without traffic. A frame that is not
    /// valid JSON, a stream that ends and an endless one are typed errors, never
    /// panics, so the caller's cleanup still runs.
    ///
    /// A `phase` label is capture-session attribution: a delayed venue push is
    /// attributed to the leg that observed it, not to venue causality.
    async fn capture_frames<S>(
        stream: &mut S,
        recorder: &Recorder,
        frames: &mut Vec<Value>,
        phase: &'static str,
        quiet: Duration,
        mut stop: impl FnMut(&[Value]) -> bool,
    ) -> Result<(), String>
    where
        S: Stream<Item = Result<Message, tokio_websockets::Error>> + Unpin,
    {
        let first = frames.len();
        for _ in 0..1000 {
            if stop(&frames[first..]) {
                return Ok(());
            }
            let Ok(next) = tokio::time::timeout(quiet, stream.next()).await else {
                return Ok(());
            };
            let Some(Ok(message)) = next else {
                return Err("the user stream ended during the run".to_owned());
            };
            let Some(text) = message.as_text() else {
                continue;
            };
            recorder.push(json!({"phase": phase, "raw": text}));
            let value: Value = serde_json::from_str(text)
                .map_err(|error| format!("malformed venue frame: {error}"))?;
            println!(
                "{phase}: recorded {}",
                value["e"].as_str().unwrap_or("a frame")
            );
            frames.push(value);
        }
        Err("the user stream did not fall silent".to_owned())
    }

    fn position_entries(frame: &Value, symbol: &str) -> Vec<Value> {
        frame["a"]["P"].as_array().map_or_default(|items| {
            items
                .iter()
                .filter(|item| item["s"].as_str() == Some(symbol))
                .cloned()
                .collect()
        })
    }

    /// The order ID became text, so the client cannot read the reply to the opening order.
    #[tokio::test]
    async fn an_order_reply_the_client_cannot_read_is_recorded_with_the_events() {
        use binance_client::usdm::{Config, Environment, RestClient, rest_requests::NewOrder};
        let body = r#"{"orderId":"1000000000000000001","status":"NEW"}"#;
        let fixture = HttpFixture::new(200, "", body, None, false).await;
        let folder = Folder::new("cross-margin", "usdm-cross-margin-account-update");
        let (target, recorder) = (folder.target(), Recorder::default());
        let relay = recorder.rest(&fixture.url).await;
        let client = RestClient::new(
            Config::new(Environment::Demo)
                .unwrap()
                .rest_url(&relay.url)
                .unwrap()
                .credentials(Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap()),
        )
        .unwrap();
        let order = NewOrder::new()
            .symbol(Symbol::new(USDM.symbol).unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::new(1, 3))
            .new_client_order_id(ClientOrderId::new("issue69/offline").unwrap())
            .build()
            .unwrap();
        let opened = told(client.new_order(&order, deadline()).await);
        let event = r#"{"e":"ACCOUNT_UPDATE","a":{"m":"ORDER"}}"#;
        let mut stream = futures_util::stream::iter([Ok(Message::text(event))]);
        let mut frames = Vec::new();
        let heard = capture_frames(&mut stream, &recorder, &mut frames, "open", ARRIVAL, |_| {
            false
        })
        .await;
        assert_eq!(frames.len(), 1);

        let outcome = opened.and(heard).map(|()| "cross".to_owned());
        let ended = USDM.end_run(target, &recorder, relay, false, outcome).await;
        assert!(ended.unwrap_err().contains("ResponseDecodeFailed"));
        let written = folder.written();
        assert_eq!(written["note"], INCOMPLETE_NOTE);
        assert_eq!(
            written["events"],
            json!([
                {"reply":"POST order","httpStatus":200,"raw":body},
                {"phase":"open","raw":event}
            ])
        );
        fixture.finish().await;
    }

    /// USD-M: one minimal `BTCUSDT` cross-margin round trip on the demo
    /// environment, capturing the native `ACCOUNT_UPDATE` pushes. Issue #69's
    /// remaining acceptance criterion; the recorded evidence settles whether a
    /// cross-margin position carries `iw`.
    #[tokio::test]
    #[ignore = "authorized credentialed demo probe placing and closing one demo market position; never runs in normal CI"]
    #[allow(
        clippy::too_many_lines,
        reason = "one sequential authorized probe; splitting would obscure the capture-cleanup sequence"
    )]
    async fn demo_usdm_cross_margin_account_update_capture() {
        use binance_client::usdm::{
            Config, Environment, RestClient,
            rest_requests::{
                ChangeMarginType, CurrentAllOpenOrders, GetCurrentPositionMode, NewOrder,
                PositionInformationV2, StartUserDataStream,
            },
        };
        let target = Target::today("usdm-cross-margin-account-update").unwrap();
        let recorder = Recorder::default();
        let relay = recorder.rest(USDM.rest).await;
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let client = RestClient::new(
            Config::new(Environment::Demo)
                .unwrap()
                .rest_url(&relay.url)
                .unwrap()
                .credentials(credentials()),
        )
        .unwrap();
        let dual = client
            .get_current_position_mode(&GetCurrentPositionMode::new().build().unwrap(), deadline())
            .await
            .unwrap()
            .data
            .dual_side_position
            .unwrap_or(false);
        println!("position mode: {}", if dual { "hedge" } else { "one-way" });

        // The probe owns its cleanup: it never touches an existing position.
        let before = client
            .position_information_v2(
                &PositionInformationV2::new()
                    .symbol(symbol.clone())
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
            .unwrap()
            .data;
        assert!(
            before
                .iter()
                .all(|item| item.position_amt.unwrap_or(Decimal::ZERO) == Decimal::ZERO),
            "refusing to run beside an existing BTCUSDT position"
        );

        // -4046 is the documented "No need to change margin type." reply
        // ([error code](https://developers.binance.com/en/docs/derivatives/usds-margined-futures/error-code)):
        // already cross. Any other refusal fails the probe before any order is
        // sent.
        match client
            .change_margin_type(
                &ChangeMarginType::new()
                    .symbol(symbol.clone())
                    .margin_type("CROSSED")
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
        {
            Ok(_) => println!("margin type set to CROSSED"),
            Err(binance_client::Error::Venue(failure)) if failure.code == Some(-4046) => {
                println!("margin type already CROSSED");
            }
            Err(error) => panic!("changeMarginType refused: {error}"),
        }

        let listen_key = client
            .start_user_data_stream(&StartUserDataStream::new().build().unwrap(), deadline())
            .await
            .unwrap()
            .data
            .listen_key
            .expect("listen key");
        let mut stream = connect(&format!(
            "wss://demo-fstream.binance.com/private/ws/{}",
            listen_key.as_str()
        ))
        .await;

        // From the open order on, failures return typed errors so the
        // unconditional cleanup below still owns the venue state.
        let mut frames = Vec::new();
        let capture: Result<String, String> = async {
            let mut order = NewOrder::new()
                .symbol(symbol.clone())
                .side("BUY")
                .type_value("MARKET")
                .quantity(Decimal::new(1, 3))
                .new_client_order_id(ClientOrderId::new("issue69/usdm-open").unwrap());
            if dual {
                order = order.position_side("LONG");
            }
            client
                .new_order(&order.build().unwrap(), deadline())
                .await
                .map_err(|error| format!("open order: {error}"))?;
            capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "open",
                ARRIVAL,
                |frames| {
                    frames.iter().any(|frame| {
                        position_entries(frame, "BTCUSDT")
                            .iter()
                            .any(|entry| entry["pa"].as_str().is_some_and(|pa| pa != "0"))
                    })
                },
            )
            .await
            .map_err(|error| format!("open leg: {error}"))?;
            if !frames.iter().any(|frame| {
                position_entries(frame, "BTCUSDT")
                    .iter()
                    .any(|entry| entry["pa"].as_str().is_some_and(|pa| pa != "0"))
            }) {
                return Err("no open-leg ACCOUNT_UPDATE observed".to_owned());
            }

            // A slow fill is resolved by bounded venue reads, never by an
            // unbounded wait or an assumption.
            let (held_amt, margin_type) =
                {
                    let mut confirmed = None;
                    for _ in 0..15 {
                        let positions = client
                            .position_information_v2(
                                &PositionInformationV2::new()
                                    .symbol(symbol.clone())
                                    .build()
                                    .unwrap(),
                                deadline(),
                            )
                            .await
                            .map_err(|error| format!("position read: {error}"))?;
                        if let Some(found) = positions.data.iter().find(|item| {
                            item.position_amt.unwrap_or(Decimal::ZERO) != Decimal::ZERO
                        }) {
                            confirmed = Some((
                                found.position_amt.unwrap_or(Decimal::ZERO),
                                found.margin_type.clone(),
                            ));
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    confirmed.ok_or_else(|| {
                        "venue reads did not confirm the demo position within the bounded 15s wait"
                            .to_owned()
                    })?
                };
            let margin_type = margin_type.unwrap_or_else(|| "absent".to_owned());
            println!("held {held_amt} with marginType {margin_type}");
            if margin_type != "cross" {
                return Err(format!(
                    "probe requires a cross position, read {margin_type}"
                ));
            }

            let mut close = NewOrder::new()
                .symbol(symbol.clone())
                .side("SELL")
                .type_value("MARKET")
                .quantity(held_amt.abs())
                .reduce_only("true")
                .new_client_order_id(ClientOrderId::new("issue69/usdm-close").unwrap());
            if dual {
                close = close.position_side("LONG");
            }
            client
                .new_order(&close.build().unwrap(), deadline())
                .await
                .map_err(|error| format!("close order: {error}"))?;
            let opened = frames.len();
            capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "close",
                ARRIVAL,
                |frames| {
                    frames.iter().any(|frame| {
                        position_entries(frame, "BTCUSDT")
                            .iter()
                            .any(|entry| entry["pa"].as_str() == Some("0"))
                    })
                },
            )
            .await
            .map_err(|error| format!("close leg: {error}"))?;
            if !frames[opened..].iter().any(|frame| {
                position_entries(frame, "BTCUSDT")
                    .iter()
                    .any(|entry| entry["pa"].as_str() == Some("0"))
            }) {
                return Err("no close-leg ACCOUNT_UPDATE observed".to_owned());
            }
            // The order's own events may follow the one that shows it closed.
            capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "close",
                SETTLED,
                |_| false,
            )
            .await?;
            Ok(margin_type)
        }
        .await;

        // Owned cleanup runs on every exit, success or failure, and its
        // outcome is verified: the probe fails rather than passing while
        // holding venue state.
        usdm_owned_cleanup(&client, &symbol, dual).await;
        if capture.is_err() {
            // What the failed run left unread, and the events of the cleanup itself.
            let _ = capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "cleanup",
                SETTLED,
                |_| false,
            )
            .await;
        }
        let _ = stream.send(Message::close(None, "")).await;
        let verified = async {
            let after = told(
                client
                    .position_information_v2(
                        &PositionInformationV2::new()
                            .symbol(symbol.clone())
                            .build()
                            .unwrap(),
                        deadline(),
                    )
                    .await,
            )?
            .data;
            if !after
                .iter()
                .all(|item| item.position_amt.unwrap_or(Decimal::ZERO) == Decimal::ZERO)
            {
                return Err("demo position not flat after owned cleanup".to_owned());
            }
            let open = told(
                client
                    .current_all_open_orders(
                        &CurrentAllOpenOrders::new()
                            .symbol(symbol.clone())
                            .build()
                            .unwrap(),
                        deadline(),
                    )
                    .await,
            )?
            .data;
            if !open.is_empty() {
                return Err("demo orders remain open after owned cleanup".to_owned());
            }
            Ok(())
        }
        .await;
        let outcome = verified.and(capture);

        USDM.end_run(target, &recorder, relay, dual, outcome)
            .await
            .unwrap();
    }

    /// Best-effort, failure-tolerant flatten-and-close: reads the venue,
    /// closes any held position reduce-only, cancels stray orders, closes the
    /// listen key, and always prints the final held state.
    #[allow(
        clippy::too_many_lines,
        reason = "failure-tolerant cleanup must stay one sequential routine"
    )]
    async fn usdm_owned_cleanup(
        client: &binance_client::usdm::RestClient,
        symbol: &Symbol,
        dual: bool,
    ) {
        use binance_client::usdm::rest_requests::{
            CancelAllOpenOrders, CloseUserDataStream, CurrentAllOpenOrders, PositionInformationV2,
        };
        for attempt in 0..3 {
            let Ok(positions) = client
                .position_information_v2(
                    &PositionInformationV2::new()
                        .symbol(symbol.clone())
                        .build()
                        .unwrap(),
                    deadline(),
                )
                .await
            else {
                println!("cleanup: position read failed on attempt {attempt}");
                break;
            };
            let held: Vec<_> = positions
                .data
                .iter()
                .filter(|item| item.position_amt.unwrap_or(Decimal::ZERO) != Decimal::ZERO)
                .collect();
            if held.is_empty() {
                println!("cleanup: flat after {attempt} attempt(s)");
                break;
            }
            for item in held {
                let amount = item.position_amt.unwrap_or(Decimal::ZERO);
                let mut close = binance_client::usdm::rest_requests::NewOrder::new()
                    .symbol(symbol.clone())
                    .side(if amount > Decimal::ZERO {
                        "SELL"
                    } else {
                        "BUY"
                    })
                    .type_value("MARKET")
                    .quantity(amount.abs())
                    .reduce_only("true")
                    .new_client_order_id(
                        ClientOrderId::new(format!("issue69/usdm-clean{attempt}").as_str())
                            .unwrap(),
                    );
                if dual {
                    let Some(side) = item
                        .position_side
                        .as_ref()
                        .map(binance_client::usdm::enums::PositionSide::as_str)
                    else {
                        println!(
                            "cleanup: hedge position without a reported side; not auto-closed"
                        );
                        continue;
                    };
                    close = close.position_side(side);
                }
                match client.new_order(&close.build().unwrap(), deadline()).await {
                    Ok(_) => println!("cleanup: reduce-only close sent for {amount}"),
                    Err(error) => println!("cleanup: close refused: {error}"),
                }
            }
            // Let the closing fills settle before the next venue read.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        match client
            .cancel_all_open_orders(
                &CancelAllOpenOrders::new()
                    .symbol(symbol.clone())
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
        {
            Ok(_) => println!("cleanup: no open orders remain"),
            Err(error) => println!("cleanup: cancel-all failed: {error}"),
        }
        match client
            .current_all_open_orders(
                &CurrentAllOpenOrders::new()
                    .symbol(symbol.clone())
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
        {
            Ok(orders) => println!("cleanup: {} open order(s) reported", orders.data.len()),
            Err(error) => println!("cleanup: open-order read failed: {error}"),
        }
        match client
            .close_user_data_stream(&CloseUserDataStream::new().build().unwrap(), deadline())
            .await
        {
            Ok(_) => println!("cleanup: listen key closed"),
            Err(error) => println!("cleanup: listen-key close failed: {error}"),
        }
    }

    /// COIN-M: one minimal `BTCUSD_PERP` cross-margin round trip on the demo
    /// environment, capturing the native `ACCOUNT_UPDATE` pushes for the
    /// inverse market's own schema.
    #[tokio::test]
    #[ignore = "authorized credentialed demo probe placing and closing one demo market position; never runs in normal CI"]
    #[allow(
        clippy::too_many_lines,
        reason = "one sequential authorized probe; splitting would obscure the capture-cleanup sequence"
    )]
    async fn demo_coinm_cross_margin_account_update_capture() {
        use binance_client::coinm::{
            Config, Environment, RestClient,
            rest_requests::{
                ChangeMarginType, CurrentAllOpenOrders, GetCurrentPositionMode, NewOrder,
                PositionInformation, StartUserDataStream,
            },
        };
        let target = Target::today("coinm-cross-margin-account-update").unwrap();
        let recorder = Recorder::default();
        let relay = recorder.rest(COINM.rest).await;
        let symbol = Symbol::new("BTCUSD_PERP").unwrap();
        let client = RestClient::new(
            Config::new(Environment::Demo)
                .unwrap()
                .rest_url(&relay.url)
                .unwrap()
                .credentials(credentials()),
        )
        .unwrap();
        let dual = client
            .get_current_position_mode(&GetCurrentPositionMode::new().build().unwrap(), deadline())
            .await
            .unwrap()
            .data
            .dual_side_position
            .unwrap_or(false);
        println!("position mode: {}", if dual { "hedge" } else { "one-way" });

        let before = client
            .position_information(
                &PositionInformation::new()
                    .pair(Symbol::new("BTCUSD").unwrap())
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
            .unwrap()
            .data;
        assert!(
            before
                .iter()
                .all(|item| item.position_amt.unwrap_or(Decimal::ZERO) == Decimal::ZERO),
            "refusing to run beside an existing BTCUSD_PERP position"
        );

        // -4046 is the documented "No need to change margin type." reply
        // ([error code](https://developers.binance.com/en/docs/derivatives/coin-margined-futures/error-code)):
        // already cross. Any other refusal fails the probe before any order is
        // sent.
        match client
            .change_margin_type(
                &ChangeMarginType::new()
                    .symbol(symbol.clone())
                    .margin_type("CROSSED")
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
        {
            Ok(_) => println!("margin type set to CROSSED"),
            Err(binance_client::Error::Venue(failure)) if failure.code == Some(-4046) => {
                println!("margin type already CROSSED");
            }
            Err(error) => panic!("changeMarginType refused: {error}"),
        }

        let listen_key = client
            .start_user_data_stream(&StartUserDataStream::new().build().unwrap(), deadline())
            .await
            .unwrap()
            .data
            .listen_key
            .expect("listen key");
        let mut stream = connect(&format!(
            "wss://demo-dstream.binance.com/ws/{}",
            listen_key.as_str()
        ))
        .await;

        let mut frames = Vec::new();
        let capture: Result<String, String> = async {
            let mut order = NewOrder::new()
                .symbol(symbol.clone())
                .side("BUY")
                .type_value("MARKET")
                .quantity(Decimal::ONE)
                .new_client_order_id(ClientOrderId::new("issue69/coinm-open").unwrap());
            if dual {
                order = order.position_side("LONG");
            }
            client
                .new_order(&order.build().unwrap(), deadline())
                .await
                .map_err(|error| format!("open order: {error}"))?;
            capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "open",
                ARRIVAL,
                |frames| {
                    frames.iter().any(|frame| {
                        position_entries(frame, "BTCUSD_PERP")
                            .iter()
                            .any(|entry| entry["pa"].as_str().is_some_and(|pa| pa != "0"))
                    })
                },
            )
            .await
            .map_err(|error| format!("open leg: {error}"))?;
            if !frames.iter().any(|frame| {
                position_entries(frame, "BTCUSD_PERP")
                    .iter()
                    .any(|entry| entry["pa"].as_str().is_some_and(|pa| pa != "0"))
            }) {
                return Err("no open-leg ACCOUNT_UPDATE observed".to_owned());
            }

            // A slow fill is resolved by bounded venue reads, never by an
            // unbounded wait or an assumption.
            let (held_amt, margin_type) = {
                let mut confirmed = None;
                for _ in 0..15 {
                    let positions = client
                        .position_information(
                            &PositionInformation::new()
                                .pair(Symbol::new("BTCUSD").unwrap())
                                .build()
                                .unwrap(),
                            deadline(),
                        )
                        .await
                        .map_err(|error| format!("position read: {error}"))?;
                    if let Some(found) = positions
                        .data
                        .into_iter()
                        .filter(|item| {
                            item.symbol
                                .as_ref()
                                .is_some_and(|s| s.as_str() == "BTCUSD_PERP")
                        })
                        .find(|item| item.position_amt.unwrap_or(Decimal::ZERO) != Decimal::ZERO)
                    {
                        confirmed = Some((
                            found.position_amt.unwrap_or(Decimal::ZERO),
                            found.margin_type,
                        ));
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                confirmed.ok_or_else(|| {
                    "venue reads did not confirm the demo position within the bounded 15s wait"
                        .to_owned()
                })?
            };
            let margin_type = margin_type.unwrap_or_else(|| "absent".to_owned());
            println!("held {held_amt} with marginType {margin_type}");
            if margin_type != "cross" {
                return Err(format!(
                    "probe requires a cross position, read {margin_type}"
                ));
            }

            let mut close = NewOrder::new()
                .symbol(symbol.clone())
                .side("SELL")
                .type_value("MARKET")
                .quantity(held_amt.abs())
                .reduce_only("true")
                .new_client_order_id(ClientOrderId::new("issue69/coinm-close").unwrap());
            if dual {
                close = close.position_side("LONG");
            }
            client
                .new_order(&close.build().unwrap(), deadline())
                .await
                .map_err(|error| format!("close order: {error}"))?;
            let opened = frames.len();
            capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "close",
                ARRIVAL,
                |frames| {
                    frames.iter().any(|frame| {
                        position_entries(frame, "BTCUSD_PERP")
                            .iter()
                            .any(|entry| entry["pa"].as_str() == Some("0"))
                    })
                },
            )
            .await
            .map_err(|error| format!("close leg: {error}"))?;
            if !frames[opened..].iter().any(|frame| {
                position_entries(frame, "BTCUSD_PERP")
                    .iter()
                    .any(|entry| entry["pa"].as_str() == Some("0"))
            }) {
                return Err("no close-leg ACCOUNT_UPDATE observed".to_owned());
            }
            // The order's own events may follow the one that shows it closed.
            capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "close",
                SETTLED,
                |_| false,
            )
            .await?;
            Ok(margin_type)
        }
        .await;

        // Owned cleanup runs on every exit, success or failure, and its
        // outcome is verified: the probe fails rather than passing while
        // holding venue state.
        coinm_owned_cleanup(&client, &symbol, dual).await;
        if capture.is_err() {
            // What the failed run left unread, and the events of the cleanup itself.
            let _ = capture_frames(
                &mut stream,
                &recorder,
                &mut frames,
                "cleanup",
                SETTLED,
                |_| false,
            )
            .await;
        }
        let _ = stream.send(Message::close(None, "")).await;
        let verified = async {
            let after = told(
                client
                    .position_information(
                        &PositionInformation::new()
                            .pair(Symbol::new("BTCUSD").unwrap())
                            .build()
                            .unwrap(),
                        deadline(),
                    )
                    .await,
            )?
            .data;
            if !after
                .iter()
                .filter(|item| {
                    item.symbol
                        .as_ref()
                        .is_some_and(|s| s.as_str() == "BTCUSD_PERP")
                })
                .all(|item| item.position_amt.unwrap_or(Decimal::ZERO) == Decimal::ZERO)
            {
                return Err("demo position not flat after owned cleanup".to_owned());
            }
            let open = told(
                client
                    .current_all_open_orders(
                        &CurrentAllOpenOrders::new()
                            .symbol(symbol.clone())
                            .build()
                            .unwrap(),
                        deadline(),
                    )
                    .await,
            )?
            .data;
            if !open.is_empty() {
                return Err("demo orders remain open after owned cleanup".to_owned());
            }
            Ok(())
        }
        .await;
        let outcome = verified.and(capture);

        COINM
            .end_run(target, &recorder, relay, dual, outcome)
            .await
            .unwrap();
    }

    /// COIN-M counterpart of the unconditional flatten-and-close routine.
    #[allow(
        clippy::too_many_lines,
        reason = "failure-tolerant cleanup must stay one sequential routine"
    )]
    async fn coinm_owned_cleanup(
        client: &binance_client::coinm::RestClient,
        symbol: &Symbol,
        dual: bool,
    ) {
        use binance_client::coinm::rest_requests::{
            CancelAllOpenOrders, CloseUserDataStream, CurrentAllOpenOrders, PositionInformation,
        };
        for attempt in 0..3 {
            let Ok(positions) = client
                .position_information(
                    &PositionInformation::new()
                        .pair(Symbol::new("BTCUSD").unwrap())
                        .build()
                        .unwrap(),
                    deadline(),
                )
                .await
            else {
                println!("cleanup: position read failed on attempt {attempt}");
                break;
            };
            let held: Vec<_> = positions
                .data
                .iter()
                .filter(|item| {
                    item.symbol
                        .as_ref()
                        .is_some_and(|s| s.as_str() == symbol.as_str())
                        && item.position_amt.unwrap_or(Decimal::ZERO) != Decimal::ZERO
                })
                .collect();
            if held.is_empty() {
                println!("cleanup: flat after {attempt} attempt(s)");
                break;
            }
            for item in held {
                let amount = item.position_amt.unwrap_or(Decimal::ZERO);
                let mut close = binance_client::coinm::rest_requests::NewOrder::new()
                    .symbol(symbol.clone())
                    .side(if amount > Decimal::ZERO {
                        "SELL"
                    } else {
                        "BUY"
                    })
                    .type_value("MARKET")
                    .quantity(amount.abs())
                    .reduce_only("true")
                    .new_client_order_id(
                        ClientOrderId::new(format!("issue69/coinm-clean{attempt}").as_str())
                            .unwrap(),
                    );
                if dual {
                    let Some(side) = item
                        .position_side
                        .as_ref()
                        .map(binance_client::coinm::enums::PositionSide::as_str)
                    else {
                        println!(
                            "cleanup: hedge position without a reported side; not auto-closed"
                        );
                        continue;
                    };
                    close = close.position_side(side);
                }
                match client.new_order(&close.build().unwrap(), deadline()).await {
                    Ok(_) => println!("cleanup: reduce-only close sent for {amount}"),
                    Err(error) => println!("cleanup: close refused: {error}"),
                }
            }
            // Let the closing fills settle before the next venue read.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        match client
            .cancel_all_open_orders(
                &CancelAllOpenOrders::new()
                    .symbol(symbol.clone())
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
        {
            Ok(_) => println!("cleanup: no open orders remain"),
            Err(error) => println!("cleanup: cancel-all failed: {error}"),
        }
        match client
            .current_all_open_orders(
                &CurrentAllOpenOrders::new()
                    .symbol(symbol.clone())
                    .build()
                    .unwrap(),
                deadline(),
            )
            .await
        {
            Ok(orders) => println!("cleanup: {} open order(s) reported", orders.data.len()),
            Err(error) => println!("cleanup: open-order read failed: {error}"),
        }
        match client
            .close_user_data_stream(&CloseUserDataStream::new().build().unwrap(), deadline())
            .await
        {
            Ok(_) => println!("cleanup: listen key closed"),
            Err(error) => println!("cleanup: listen-key close failed: {error}"),
        }
    }
}
