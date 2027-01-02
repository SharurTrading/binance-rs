// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{Error, zeroized::zeroized_bytes};
use aws_lc_rs::{hmac, signature};
use base64::Engine as _;
use reqwest::header::HeaderValue;
use std::{fmt, fmt::Write as _, sync::Arc};
use zeroize::Zeroizing;

/// A signing boundary for externally held or hardware-backed key material.
pub trait Signer: Send + Sync {
    /// Sign the exact Binance payload and return its wire signature.
    ///
    /// # Errors
    /// Return `Error::Signing` without exposing key material on signing failure.
    fn sign(&self, payload: &[u8]) -> Result<String, Error>;
}

enum Key {
    Hmac(Zeroizing<Vec<u8>>),
    Rsa(signature::RsaKeyPair),
    Ed25519(signature::Ed25519KeyPair),
}
impl Signer for Key {
    fn sign(&self, payload: &[u8]) -> Result<String, Error> {
        match self {
            Self::Hmac(secret) => {
                let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
                let tag = hmac::sign(&key, payload);
                let mut output = String::with_capacity(64);
                for byte in tag.as_ref() {
                    write!(&mut output, "{byte:02x}").map_err(|_| Error::Signing)?;
                }
                Ok(output)
            }
            Self::Ed25519(key) => {
                Ok(base64::engine::general_purpose::STANDARD.encode(key.sign(payload).as_ref()))
            }
            Self::Rsa(key) => {
                let mut output = Zeroizing::new(vec![0; key.public_modulus_len()]);
                key.sign(
                    &signature::RSA_PKCS1_SHA256,
                    &aws_lc_rs::rand::SystemRandom::new(),
                    payload,
                    &mut output,
                )
                .map_err(|_| Error::Signing)?;
                Ok(base64::engine::general_purpose::STANDARD.encode(&*output))
            }
        }
    }
}

/// Redacted credentials. Key bytes are zeroized on drop; clones share ownership.
#[derive(Clone)]
pub struct Credentials {
    /// The API key. Its clones, in every request header, share the text, which is zeroized when
    /// the last of them drops.
    api_key: HeaderValue,
    signer: Arc<dyn Signer>,
    ed25519: bool,
}
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials([REDACTED])")
    }
}
impl Credentials {
    /// HMAC-SHA256 authentication.
    ///
    /// # Errors
    /// Refuses empty credentials or an invalid API key header.
    pub fn hmac(api_key: impl Into<String>, secret: impl Into<String>) -> Result<Self, Error> {
        // Both values are this library's now, so both are held before either can be refused.
        let secret = Zeroizing::new(secret.into());
        let api_key = api_key_header(api_key)?;
        if secret.is_empty() {
            return Err(Error::Validation("empty signing key"));
        }
        let key = Key::Hmac(Zeroizing::new(secret.as_bytes().to_vec()));
        Ok(Self::new(api_key, Arc::new(key), false))
    }
    /// RSA PKCS#8 DER authentication, using PKCS#1 v1.5 with SHA-256.
    ///
    /// # Errors
    /// Refuses invalid keys or API key headers.
    pub fn rsa_pkcs8(
        api_key: impl Into<String>,
        private_key: Zeroizing<Vec<u8>>,
    ) -> Result<Self, Error> {
        let api_key = api_key_header(api_key)?;
        let key = signature::RsaKeyPair::from_pkcs8(&private_key).map_err(|_| Error::Signing)?;
        drop(private_key);
        Ok(Self::new(api_key, Arc::new(Key::Rsa(key)), false))
    }
    /// Ed25519 PKCS#8 DER authentication.
    ///
    /// # Errors
    /// Refuses invalid keys or API key headers.
    pub fn ed25519_pkcs8(
        api_key: impl Into<String>,
        private_key: Zeroizing<Vec<u8>>,
    ) -> Result<Self, Error> {
        let api_key = api_key_header(api_key)?;
        let key =
            signature::Ed25519KeyPair::from_pkcs8(&private_key).map_err(|_| Error::Signing)?;
        drop(private_key);
        Ok(Self::new(api_key, Arc::new(Key::Ed25519(key)), true))
    }
    /// Attach an externally owned signer, such as an HSM.
    ///
    /// # Errors
    /// Refuses an empty or invalid API key header.
    pub fn external(api_key: impl Into<String>, signer: Arc<dyn Signer>) -> Result<Self, Error> {
        Ok(Self::new(api_key_header(api_key)?, signer, false))
    }
    /// Attach an external Ed25519 signer, permitting WebSocket session authentication.
    /// The caller guarantees the signer's algorithm; payloads are still signed explicitly.
    ///
    /// # Errors
    /// Refuses an empty or invalid API key header.
    pub fn external_ed25519(
        api_key: impl Into<String>,
        signer: Arc<dyn Signer>,
    ) -> Result<Self, Error> {
        Ok(Self::new(api_key_header(api_key)?, signer, true))
    }
    fn new(api_key: HeaderValue, signer: Arc<dyn Signer>, ed25519: bool) -> Self {
        Self {
            api_key,
            signer,
            ed25519,
        }
    }
    pub(crate) fn is_ed25519(&self) -> bool {
        self.ed25519
    }
    pub(crate) fn header(&self) -> HeaderValue {
        self.api_key.clone()
    }
    /// The API key, refused unless it is visible ASCII.
    pub(crate) fn api_key(&self) -> Result<&str, Error> {
        visible_text(&self.api_key)
    }
    pub(crate) fn sign(&self, payload: &[u8]) -> Result<Zeroizing<String>, Error> {
        self.signer
            .sign(payload)
            .map(Zeroizing::new)
            .map_err(|_| Error::Signing)
    }
}

/// The header of `api_key`, whose text is zeroized when its last clone drops.
///
/// A constructor calls this before it checks the signing key, so that the API key is cleared even
/// when the signing key is refused. An invalid API key returns early from it, so a signing key
/// must already be in zeroizing storage.
fn api_key_header(api_key: impl Into<String>) -> Result<HeaderValue, Error> {
    let text = zeroized_bytes(Zeroizing::new(api_key.into()));
    let mut header =
        HeaderValue::from_maybe_shared(text).map_err(|_| Error::Validation("API key header"))?;
    header.set_sensitive(true);
    if visible_text(&header)?.is_empty() {
        return Err(Error::Validation("API key header"));
    }
    Ok(header)
}

fn visible_text(header: &HeaderValue) -> Result<&str, Error> {
    header
        .to_str()
        .map_err(|_| Error::Validation("API key header"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::{
        encoding::{AsDer, Pkcs8V1Der},
        signature::KeyPair as _,
    };

    #[test]
    fn hmac_matches_rfc_4231_vector() {
        let signer = Key::Hmac(Zeroizing::new(vec![0x0b; 20]));
        assert_eq!(
            signer.sign(b"Hi There").unwrap(),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn ed25519_pkcs8_signatures_verify_and_keys_remain_redacted() {
        // Public synthetic seed; no exchange account has this key.
        let pair = signature::Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let der: Pkcs8V1Der<'_> = pair.as_der().unwrap();
        let credentials =
            Credentials::ed25519_pkcs8("synthetic-api-key", Zeroizing::new(der.as_ref().to_vec()))
                .unwrap();
        let signature = base64::engine::general_purpose::STANDARD
            .decode(&*credentials.sign(b"exact=payload").unwrap())
            .unwrap();
        signature::UnparsedPublicKey::new(&signature::ED25519, pair.public_key())
            .verify(b"exact=payload", &signature)
            .unwrap();
        assert!(credentials.is_ed25519());
        assert!(!format!("{credentials:?}").contains("synthetic-api-key"));
        assert!(Credentials::rsa_pkcs8("synthetic", Zeroizing::new(vec![1, 2, 3])).is_err());
        assert!(Credentials::ed25519_pkcs8("synthetic", Zeroizing::new(vec![1, 2, 3])).is_err());
    }

    /// The header is the caller's own text: neither the check nor a request copies it.
    #[test]
    fn every_api_key_header_shares_the_one_zeroizing_allocation() {
        let key = "synthetic-api-key".to_owned();
        let text = key.as_ptr();
        let credentials = Credentials::hmac(key, "synthetic-secret").unwrap();
        assert_eq!(credentials.api_key().unwrap().as_ptr(), text);
        for credentials in [credentials.clone(), credentials] {
            let header = credentials.header();
            assert!(header.is_sensitive());
            assert_eq!(header, "synthetic-api-key");
            assert_eq!(header.as_bytes().as_ptr(), text);
        }
    }

    #[test]
    fn an_api_key_that_is_not_a_visible_ascii_header_is_refused() {
        for key in ["", "a\nb", "a\0b", "a\u{7f}b", "cl\u{e9}"] {
            assert!(
                matches!(
                    Credentials::hmac(key, "synthetic-secret"),
                    Err(Error::Validation("API key header"))
                ),
                "{key:?}"
            );
        }
    }

    /// No test can read a freed secret. It reaches zeroizing storage only by being converted, so
    /// one left unconverted was dropped as the caller's plain text.
    #[test]
    fn the_secret_is_held_before_the_api_key_is_refused() {
        struct Secret<'a>(&'a std::cell::Cell<bool>);
        impl From<Secret<'_>> for String {
            fn from(secret: Secret<'_>) -> Self {
                secret.0.set(true);
                "synthetic-secret".to_owned()
            }
        }
        for key in ["", "synthetic-api-key\n"] {
            let held = std::cell::Cell::new(false);
            assert!(matches!(
                Credentials::hmac(key, Secret(&held)),
                Err(Error::Validation("API key header"))
            ));
            assert!(held.get(), "{key:?}");
        }
    }

    /// No test can read a freed key. The API key being refused first shows that it was in its
    /// zeroizing header before the signing key was looked at.
    #[test]
    fn the_api_key_is_held_before_the_signing_key_is_checked() {
        let der = || Zeroizing::new(vec![1, 2, 3]);
        for refused in [
            Credentials::hmac("", ""),
            Credentials::rsa_pkcs8("", der()),
            Credentials::ed25519_pkcs8("", der()),
        ] {
            assert!(matches!(refused, Err(Error::Validation("API key header"))));
        }
        assert!(matches!(
            Credentials::hmac("synthetic", ""),
            Err(Error::Validation("empty signing key"))
        ));
    }
}
