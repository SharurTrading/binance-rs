// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Isolated margin accounts, each decoded by itself.
//!
//! [One reply](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-isolated-margin-account-info)
//! lists every isolated account of the user. An account that cannot be read says so
//! and leaves the others as stated.

use super::event_payloads::UnknownMessage;
use super::rest_models;
use crate::Symbol;
use crate::core::decode::{Refused, decode_named, whole_part};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// One isolated margin account of a reply, or why that account alone was not read.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum IsolatedAccountRead {
    /// The account as the venue states it.
    Account(Box<super::rest_models::QueryIsolatedMarginAccountInfoResponseAssetsItem>),
    /// The account could not be read. Its balances and debt are unknown, not zero.
    Unreadable(Box<UnreadableIsolatedAccount>),
}

impl IsolatedAccountRead {
    /// The account, or why it could not be read.
    ///
    /// # Errors
    /// Returns the failure of this account alone.
    pub fn as_result(
        &self,
    ) -> Result<
        &rest_models::QueryIsolatedMarginAccountInfoResponseAssetsItem,
        &UnreadableIsolatedAccount,
    > {
        match self {
            Self::Account(account) => Ok(account),
            Self::Unreadable(failure) => Err(failure),
        }
    }

    /// The owned account, or why it could not be read.
    ///
    /// # Errors
    /// Returns the failure of this account alone.
    pub fn into_result(
        self,
    ) -> Result<
        rest_models::QueryIsolatedMarginAccountInfoResponseAssetsItem,
        UnreadableIsolatedAccount,
    > {
        match self {
            Self::Account(account) => Ok(*account),
            Self::Unreadable(failure) => Err(*failure),
        }
    }
}

impl<'de> Deserialize<'de> for IsolatedAccountRead {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let row = whole_part(deserializer)?;
        Ok(match decode_named("(account)", &**row) {
            Ok(account) => Self::Account(Box::new(account)),
            Err(Refused { field, expected }) => {
                let symbol = row
                    .get("symbol")
                    .and_then(Value::as_str)
                    .and_then(|symbol| Symbol::new(symbol).ok());
                Self::Unreadable(Box::new(UnreadableIsolatedAccount {
                    symbol,
                    field,
                    expected,
                    row: UnknownMessage::kept(row),
                }))
            }
        })
    }
}

/// An isolated margin account whose row is missing a required field or holds one that
/// cannot be read. Nothing was defaulted or guessed. The message never shows a wire
/// value.
#[derive(Clone, Debug, PartialEq, thiserror::Error, Serialize)]
#[error(
    "isolated margin account {} unreadable at {field}: expected {expected}",
    self.symbol.as_ref().map_or("without a symbol", Symbol::as_str)
)]
#[serde(transparent)]
#[non_exhaustive]
pub struct UnreadableIsolatedAccount {
    /// The account's pair, where the row states a usable one.
    #[serde(skip)]
    pub symbol: Option<Symbol>,
    /// Path of the refused field by wire names, such as `quoteAsset.borrowed`;
    /// `(account)` when the row is not an object.
    #[serde(skip)]
    pub field: String,
    /// The type expected at that path; never a wire value.
    #[serde(skip)]
    pub expected: String,
    /// The row exactly as sent, redacted in diagnostics.
    pub row: UnknownMessage,
}
