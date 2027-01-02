// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The identity of a token on Alpha's streams.

use crate::{Error, core::wire::refused};
use serde::{Deserialize, Serialize};

/// A token's contract address and the chain it is on, stated as `address@chain`, such as
/// `0x8fce7206e3043dd360f115afa956ee31b90b787c@56`.
///
/// The [stream pages](https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/ws-streams)
/// document this form and nothing else about either part, so each is kept exactly as sent.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct TokenContract(String);

impl TokenContract {
    /// Validate a stated contract without modifying it.
    ///
    /// # Errors
    /// Returns `Error::Validation` unless one `@` stands between an address and a chain ID.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        match value.split_once('@') {
            Some((address, chain))
                if !address.is_empty() && !chain.is_empty() && !chain.contains('@') =>
            {
                Ok(Self(value))
            }
            _ => Err(Error::Validation("TokenContract")),
        }
    }
    /// The address and chain ID as Binance stated them.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Display for TokenContract {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl<'de> Deserialize<'de> for TokenContract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(d)?)
            .map_err(|_| refused("a contract address and a chain ID joined by one at sign"))
    }
}
