// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Exact wire primitives and batch outcomes.

use crate::{Decimal, Outcome, SensitiveString};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

use crate::core::wire::{KlineRow, PriceRow, refused};
pub(crate) use crate::core::wire::{decimal, decimal_option, parse_decimal};

/// An exact [price, quantity] pair, retaining zero quantities for deletion updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PriceLevel {
    /// Price of this level.
    pub price: Decimal,
    /// Provider quantity at this level, preserving its exact sign.
    pub quantity: Decimal,
}
impl PriceLevel {
    /// Preserve exact provider prices and quantities, including their signs.
    #[must_use]
    pub fn new(price: Decimal, quantity: Decimal) -> Self {
        Self { price, quantity }
    }
}
impl<'de> Deserialize<'de> for PriceLevel {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let PriceRow(price, quantity) = PriceRow::deserialize(d)?;
        Ok(Self::new(price, quantity))
    }
}
impl Serialize for PriceLevel {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        [self.price.to_string(), self.quantity.to_string()].serialize(s)
    }
}

/// A decimal number as Binance wrote it, which may have more digits than [`Decimal`] holds.
///
/// Two values are equal when their texts are: `1.0` is not `1.00`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct WideDecimal(String);
impl WideDecimal {
    /// Every digit that Binance sent.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// The same number, or `None` when [`Decimal`] cannot hold all of its digits.
    #[must_use]
    pub fn to_decimal(&self) -> Option<Decimal> {
        Decimal::from_str_exact(&self.0).ok()
    }
}
impl<'de> Deserialize<'de> for WideDecimal {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        const EXPECTED: &str = "a decimal number as text";
        let Value::String(text) = Value::deserialize(d)? else {
            return Err(refused(EXPECTED));
        };
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let number = text.strip_prefix('-').unwrap_or(&text);
        let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
        if digits(whole) && digits(fraction) {
            Ok(Self(text))
        } else {
            Err(refused(EXPECTED))
        }
    }
}

/// An Options REST candlestick's documented twelve columns.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Kline {
    /// UTC opening timestamp in milliseconds.
    pub open_time: i64,
    /// Opening price.
    pub open: Decimal,
    /// Highest price.
    pub high: Decimal,
    /// Lowest price.
    pub low: Decimal,
    /// Closing price.
    pub close: Decimal,
    /// Contract volume.
    pub volume: Decimal,
    /// UTC closing timestamp in milliseconds.
    pub close_time: i64,
    /// Quote-asset volume.
    pub quote_volume: Decimal,
    /// Trade count.
    pub trades: i64,
    /// Taker buy contract volume.
    pub taker_buy_volume: Decimal,
    /// Taker buy quote-asset volume.
    pub taker_buy_quote_volume: Decimal,
    /// Provider's reserved final column, not interpreted as financial truth.
    pub reserved: Value,
}
impl Serialize for Kline {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut tuple = s.serialize_tuple(12)?;
        tuple.serialize_element(&self.open_time)?;
        tuple.serialize_element(&self.open.to_string())?;
        tuple.serialize_element(&self.high.to_string())?;
        tuple.serialize_element(&self.low.to_string())?;
        tuple.serialize_element(&self.close.to_string())?;
        tuple.serialize_element(&self.volume.to_string())?;
        tuple.serialize_element(&self.close_time)?;
        tuple.serialize_element(&self.quote_volume.to_string())?;
        tuple.serialize_element(&self.trades)?;
        tuple.serialize_element(&self.taker_buy_volume.to_string())?;
        tuple.serialize_element(&self.taker_buy_quote_volume.to_string())?;
        tuple.serialize_element(&self.reserved)?;
        tuple.end()
    }
}
impl<'de> Deserialize<'de> for Kline {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let KlineRow(
            open_time,
            open,
            high,
            low,
            close,
            volume,
            close_time,
            quote_volume,
            trades,
            taker_buy_volume,
            taker_buy_quote_volume,
            reserved,
        ) = KlineRow::deserialize(d)?;
        Ok(Self {
            open_time,
            open,
            high,
            low,
            close,
            volume,
            close_time,
            quote_volume,
            trades,
            taker_buy_volume,
            taker_buy_quote_volume,
            reserved,
        })
    }
}

/// A member of a batch: successes and failures remain in original input order.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[non_exhaustive]
#[serde(untagged)]
pub enum BatchResult<T> {
    /// Successful order evidence.
    Success(T),
    /// Venue refusal or uncertainty for this individual member.
    Failure(BatchFailure),
    /// Malformed or future member evidence, retained without losing other receipts.
    /// Resolve this member through venue reads before considering another submit.
    Unknown(super::event_payloads::UnknownMessage),
}
impl<'de, T: DeserializeOwned> Deserialize<'de> for BatchResult<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        if value
            .get("code")
            .and_then(Value::as_i64)
            .is_some_and(|code| code < 0)
        {
            return Ok(serde::Deserialize::deserialize(&value)
                .map_or_else(|_| Self::Unknown(value.into()), Self::Failure));
        }
        Ok(serde::Deserialize::deserialize(&value)
            .map(Self::Success)
            .or_else(|_| serde::Deserialize::deserialize(&value).map(Self::Failure))
            .unwrap_or_else(|_| Self::Unknown(value.into())))
    }
}

/// Per-member failure evidence. The message is redacted by default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchFailure {
    /// Venue code for this member.
    pub code: i64,
    /// Raw provider diagnostic, available only through explicit sensitive-string access.
    pub msg: Option<SensitiveString>,
    /// Additional provider evidence, with redacted Debug output.
    #[serde(flatten)]
    pub extra: super::event_payloads::UnknownMessage,
}
impl BatchFailure {
    /// Classify only documented rejection evidence; unknown codes remain unknown.
    #[must_use]
    pub fn outcome(&self) -> Outcome {
        let value = serde_json::json!({"code":self.code});
        if super::validation::definitive(400, &value) {
            Outcome::Rejected
        } else {
            Outcome::Unknown
        }
    }
}
