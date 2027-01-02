// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::Error;
use crate::core::wire::refused;
use serde::{Deserialize, Serialize};

fn identity(value: impl Into<String>) -> Result<String, Error> {
    let value = value.into();
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(Error::Validation("Sub Account identity"));
    }
    Ok(value)
}

/// The email Binance identifies a master or sub-account by; redacted in `Debug`.
///
/// Take it from the sub-account list, so a transfer only names an account Binance
/// itself reports as the user's own.
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct AccountEmail(String);

impl AccountEmail {
    /// Retain an account email exactly as Binance spells it.
    ///
    /// # Errors
    /// Refuses an empty email or control characters.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        identity(value).map(Self)
    }

    /// The exact provider spelling; avoid logging it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for AccountEmail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountEmail([REDACTED])")
    }
}

impl<'de> Deserialize<'de> for AccountEmail {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(d)?)
            .map_err(|_| refused("a nonempty account email without control characters"))
    }
}

/// The caller's own unique identity for one transfer (`clientTranId`).
///
/// Binance requires it to be unique and documents no length or character limit.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ClientTransferId(String);

impl ClientTransferId {
    /// Retain a caller-supplied transfer identity without transforming it.
    ///
    /// # Errors
    /// Refuses an empty identity or control characters.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        identity(value).map(Self)
    }

    /// The exact identity sent to Binance.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
