// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::Error;
use super::decode::whole_part;
use super::wire::{UnknownMessage, refused};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// What a [`Symbol`] expects, for refusals.
pub(crate) const SYMBOL: &str = "a nonempty symbol without control characters";

macro_rules! identity {
    ($name:ident, $doc:literal, $expected:expr, $validate:expr) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);
        impl $name {
            /// Validate a provider identity without modifying it.
            ///
            /// # Errors
            /// Returns `Error::Validation` for an invalid identity.
            pub fn new(value: impl Into<String>) -> Result<Self, Error> {
                let value = value.into();
                if !($validate)(&value) {
                    return Err(Error::Validation(stringify!($name)));
                }
                Ok(Self(value))
            }
            /// The exact provider identity.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Self::new(String::deserialize(d)?).map_err(|_| refused($expected))
            }
        }
    };
}
identity!(
    Asset,
    "A provider asset identity, including Unicode; never a reporting currency selection.",
    "a nonempty asset without control characters",
    |s: &str| !s.is_empty() && !s.chars().any(char::is_control)
);
identity!(
    Symbol,
    "A provider-supplied symbol; never infer assets from its spelling.",
    SYMBOL,
    |s: &str| !s.is_empty() && !s.chars().any(char::is_control)
);
identity!(
    ClientOrderId,
    "Caller-owned Futures client order ID, with Binance's documented grammar.",
    "a client order ID in the documented Futures grammar",
    |s: &str| !s.is_empty()
        && s.len() <= 36
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:/".contains(&b))
);
identity!(
    RequestId,
    "Caller-supplied WebSocket correlation ID, unique within a socket generation.",
    "a nonempty request ID without control characters",
    |s: &str| !s.is_empty() && !s.chars().any(char::is_control)
);

/// An identity as the venue states it, kept even in a form that its type refuses.
///
/// An order event can be the only push that reports a fill, one balance or position row must
/// not cost a whole account statement, one row not a whole list, and one asset not the answer
/// that the venue has given to a repayment. A readable statement is
/// validated as `T`. Any other JSON, such as a number, an empty string or a client order ID
/// outside the documented grammar, stays in `Unreadable` exactly as sent, and the rest of the
/// message is delivered with it. The consumer decides what such a statement means for that
/// order or row alone.
///
/// An identity that Binance documents as text without a grammar, such as an account alias, is a
/// `StatedIdentity<String>`: any text is `Named`, even an empty one, and other JSON `Unreadable`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StatedIdentity<T> {
    /// The validated identity, exactly as the venue spelled it.
    Named(T),
    /// Stated evidence the type refuses, retained exactly; never logged implicitly.
    Unreadable(UnknownMessage),
}
impl<T> StatedIdentity<T> {
    /// The validated identity, or `None` when the venue's statement is `Unreadable`.
    #[must_use]
    pub fn named(&self) -> Option<&T> {
        match self {
            Self::Named(identity) => Some(identity),
            Self::Unreadable(_) => None,
        }
    }
}
impl<T: Serialize> Serialize for StatedIdentity<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Named(identity) => identity.serialize(s),
            Self::Unreadable(value) => value.serialize(s),
        }
    }
}
impl<'de, T: DeserializeOwned> Deserialize<'de> for StatedIdentity<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = whole_part(d)?;
        Ok(T::deserialize(&**value).map_or_else(
            |_| Self::Unreadable(UnknownMessage::kept(value)),
            Self::Named,
        ))
    }
}

/// A provider secret, such as a listen key or a signed download link: redacted, and
/// zeroized when its last clone drops.
///
/// Sending or receiving one also leaves copies that are not cleared, most of them inside the
/// HTTP, TLS, WebSocket and JSON libraries. `SECURITY.md` lists those of an API key, a secret
/// key, a listen key or a listen token.
#[derive(Clone)]
pub struct SensitiveString(std::sync::Arc<zeroize::Zeroizing<String>>);
impl SensitiveString {
    /// Keep a caller-supplied secret without logging it.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(std::sync::Arc::new(zeroize::Zeroizing::new(value.into())))
    }
    /// Explicit access for a provider request; never log the result.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for SensitiveString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}
impl PartialEq for SensitiveString {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}
impl Eq for SensitiveString {}
impl serde::Serialize for SensitiveString {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> serde::Deserialize<'de> for SensitiveString {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::new(String::deserialize(d)?))
    }
}
