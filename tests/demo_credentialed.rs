// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Explicitly invoked, credentialed demo probes for unpublished quota facts.
//!
//! These probes never run in normal CI (`--ignored` only) and require the
//! operator's explicit authorization (BN-VALIDATE-01). Credentials are read
//! from the environment (`TEST_KEY`, `TEST_SECRET`); they are never logged,
//! and neither are signed URLs or authentication payloads. Response status and
//! rate-counter evidence is reported, and the test order's reply is written to
//! `tests/fixtures` as a scrubbed recording dated by its run.

#[cfg(test)]
#[allow(dead_code, reason = "shared recorder; this probe opens no user stream")]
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
    use super::recording::{INCOMPLETE_NOTE, Recorder, Target, told};
    use super::recording_folder::Folder;
    use super::support::HttpFixture;
    use binance_client::usdm::{
        Config, Environment, RestClient,
        rest_requests::{CheckServerTime, TestOrder},
    };
    use binance_client::{ClientOrderId, Credentials, Decimal, RateEvidence, Symbol};
    use std::time::Duration;
    fn deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(15)
    }
    fn credentials() -> Credentials {
        let key = std::env::var("TEST_KEY").expect("TEST_KEY set for the authorized probe");
        let secret = std::env::var("TEST_SECRET").expect("TEST_SECRET set");
        Credentials::hmac(&key, &secret).expect("valid demo credentials")
    }

    const DEMO: &str = "https://demo-fapi.binance.com";

    /// Sends one test order between two reads of the server time, records its reply, and
    /// returns the counters of that reply. `upstream` is Binance, or a stand-in for it.
    async fn record_test_order(
        target: Target,
        upstream: &str,
        credentials: Credentials,
    ) -> Result<RateEvidence, String> {
        let recorder = Recorder::default();
        let relay = recorder.rest(upstream).await;
        let client = RestClient::new(
            Config::new(Environment::Demo)
                .unwrap()
                .rest_url(&relay.url)
                .unwrap()
                .credentials(credentials),
        )
        .unwrap();
        let probe = TestOrder::new()
            .symbol(Symbol::new("BTCUSDT").unwrap())
            .side("BUY")
            .type_value("MARKET")
            .quantity(Decimal::new(2, 3))
            .new_client_order_id(ClientOrderId::new("quota-probe/test").unwrap());
        let time = async || {
            let reply = client
                .check_server_time(&CheckServerTime::new(), deadline())
                .await;
            told(reply).map(|reply| reply.meta.rates)
        };
        let before = time().await;
        println!("before: {before:?}");
        let result = client.test_order(&probe, deadline()).await;
        let after = time().await;
        match &result {
            Ok(reply) => println!("test order accepted; counters: {:?}", reply.meta.rates),
            Err(binance_client::Error::Venue(venue)) => {
                println!("test order refused; counters: {:?}", venue.rates);
            }
            Err(binance_client::Error::Transport {
                meta: Some(meta), ..
            }) => println!("test order unread; counters: {:?}", meta.rates),
            Err(_) => println!("test order failed without counters"),
        }
        println!("after: {after:?}");
        let outcome = told(result).and_then(|reply| before.and(after).map(|_| reply));
        let reply = target
            .end_run(&recorder, [relay], "usdm", DEMO, outcome)
            .await?;
        // The zeroed validation-only acknowledgment decodes with every
        // unechoed field absent (issue #47).
        assert_eq!(reply.data.order_id, Some(0));
        assert_eq!(reply.data.executed_qty, None);
        Ok(reply.meta.rates)
    }

    /// Measures the actual demo quota consumption of one validation-only test
    /// order: the order-count headers on its own response and the IP weight
    /// delta between surrounding public reads. Issue #4 evidence; the
    /// validation-only order never reaches the matching engine.
    #[tokio::test]
    #[ignore = "authorized credentialed Demo probe that sends one validation-only test order; never runs in normal CI"]
    async fn demo_test_order_reports_actual_quota_counters() {
        let target = Target::today("demo-usdm-test-order").unwrap();
        let rates = record_test_order(target, DEMO, credentials())
            .await
            .unwrap();
        // The venue reports the order-limit counters on the accepted
        // validation-only acknowledgment.
        assert!(rates.counters.contains_key("x-mbx-order-count-10s"));
        assert!(rates.counters.contains_key("x-mbx-order-count-1m"));
    }

    /// The first reply is a refusal; in the second, the order ID became text.
    #[tokio::test]
    async fn a_test_order_that_failed_is_recorded_as_a_failed_run() {
        for (status, body) in [
            (400, r#"{"code":-2019,"msg":"Margin is insufficient."}"#),
            (200, r#"{"orderId":"0","status":""}"#),
        ] {
            let fixture = HttpFixture::new(status, "", body, None, false).await;
            let folder = Folder::new("test-order", "demo-usdm-test-order");
            let credentials = Credentials::hmac("synthetic-api-key", "synthetic-secret").unwrap();
            let ended = record_test_order(folder.target(), &fixture.url, credentials).await;
            assert!(ended.is_err(), "{status}");
            let written = folder.written();
            assert_eq!(written["note"], INCOMPLETE_NOTE, "{status}");
            assert_eq!(
                written["events"],
                serde_json::json!([{"reply":"POST order/test","httpStatus":status,"raw":body}])
            );
            fixture.finish().await;
        }
    }
}
