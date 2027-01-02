// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The Ed25519 Demo key of a probe. FIX sessions and SBE market streams take no other kind.

use base64::{Engine, engine::general_purpose::STANDARD};
use binance_client::Credentials;
use zeroize::Zeroizing;

/// `TEST_ED25519_KEY` is the API key. `TEST_ED25519_PKCS8` is the private key as `openssl
/// genpkey` writes it in PEM, without the first and last line and on one line.
pub fn credentials_from(
    variable: impl Fn(&str) -> Option<String>,
) -> Result<Credentials, &'static str> {
    let key = variable("TEST_ED25519_KEY").ok_or("TEST_ED25519_KEY is not set")?;
    let text = variable("TEST_ED25519_PKCS8").ok_or("TEST_ED25519_PKCS8 is not set")?;
    let text = Zeroizing::new(text);
    let private = STANDARD
        .decode(text.as_str())
        .map_err(|_| "TEST_ED25519_PKCS8 is not base64")?;
    Credentials::ed25519_pkcs8(&key, Zeroizing::new(private))
        .map_err(|_| "TEST_ED25519_PKCS8 is not an Ed25519 private key")
}

/// A key of no account, as `openssl genpkey -algorithm ed25519` writes one: version 1, which
/// holds no public key: <https://www.rfc-editor.org/rfc/rfc8410#section-7>
fn synthetic_pkcs8() -> Vec<u8> {
    let mut private = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    private.extend([7; 32]);
    private
}

/// The credentials of a run on a loopback venue.
#[allow(dead_code, reason = "only the order probes run on one")]
pub fn synthetic() -> Credentials {
    Credentials::ed25519_pkcs8("synthetic", Zeroizing::new(synthetic_pkcs8())).unwrap()
}

#[test]
fn the_private_key_is_read_as_openssl_writes_it() {
    let read = |private: Option<String>| {
        credentials_from(|name| match name {
            "TEST_ED25519_KEY" => Some("synthetic".to_owned()),
            _ => private.clone(),
        })
    };
    assert!(read(Some(STANDARD.encode(synthetic_pkcs8()))).is_ok());
    let refusal = |private: Option<&str>| {
        read(private.map(str::to_owned)).expect_err("no private key was given")
    };
    assert_eq!(refusal(None), "TEST_ED25519_PKCS8 is not set");
    assert_eq!(refusal(Some("a b")), "TEST_ED25519_PKCS8 is not base64");
    assert_eq!(
        refusal(Some("AAAA")),
        "TEST_ED25519_PKCS8 is not an Ed25519 private key"
    );
}
