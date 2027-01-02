// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The credentials of a probe that places Demo orders, withheld until the operator opts in.
//!
//! The harmless probes read the same `TEST_KEY` and `TEST_SECRET`, so those two being set
//! does not say that orders may be placed.

use binance_client::Credentials;

/// Must be `1` before any probe may place an order.
const OPT_IN: &str = "TEST_PLACES_DEMO_ORDERS";

/// The Demo credentials, or a panic before anything is sent when the operator did not opt in.
pub fn credentials() -> Credentials {
    credentials_from(|name| std::env::var(name).ok()).unwrap_or_else(|refusal| panic!("{refusal}"))
}

/// Refuses unless the operator opted in. A probe that signs with another key than
/// [`credentials`] asks this first.
pub fn opted_in(variable: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    match variable(OPT_IN).as_deref() {
        Some("1") => Ok(()),
        _ => Err(format!("this probe places Demo orders; set {OPT_IN}=1")),
    }
}

fn credentials_from(variable: impl Fn(&str) -> Option<String>) -> Result<Credentials, String> {
    opted_in(&variable)?;
    let key = variable("TEST_KEY").ok_or("TEST_KEY is not set")?;
    let secret = variable("TEST_SECRET").ok_or("TEST_SECRET is not set")?;
    Credentials::hmac(&key, &secret).map_err(|error| error.to_string())
}

#[test]
fn credentials_alone_do_not_let_a_probe_place_orders() {
    let run = |opt_in: Option<&str>| {
        credentials_from(|name| match name {
            OPT_IN => opt_in.map(str::to_owned),
            _ => Some("synthetic".to_owned()),
        })
    };
    for refused in [None, Some(""), Some("0"), Some("true")] {
        let refusal = run(refused).expect_err("no opt-in");
        assert!(refusal.contains(OPT_IN), "{refused:?}: {refusal}");
    }
    assert!(run(Some("1")).is_ok());
}
