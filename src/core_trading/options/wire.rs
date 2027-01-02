// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Exact wire primitives and batch outcomes.

use crate::{Decimal, Outcome, SensitiveString};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

use crate::core::exact::Exact;
use crate::core::wire::{KlineRow, PriceRow, parse_decimal_text, refused};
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

/// A decimal number as Binance wrote it, which may have more digits than [`Decimal`] holds. Like
/// every other amount it is read from text or from a JSON number, with or without an exponent.
///
/// Two values are equal when their texts are: `1.0` is not `1.00`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct WideDecimal(String);
impl WideDecimal {
    /// Every digit that Binance sent. Text is unchanged; a JSON number with an exponent has it
    /// here as `e+3` or `e-3`, however it was spelled.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// The same number, or `None` when [`Decimal`] cannot hold all of its digits.
    #[must_use]
    pub fn to_decimal(&self) -> Option<Decimal> {
        parse_decimal_text(&self.0).ok()
    }
}
impl<'de> Deserialize<'de> for WideDecimal {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = match Value::deserialize(d)? {
            Value::String(text) => Some(text),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        };
        text.filter(|text| is_number(text))
            .map(Self)
            .ok_or_else(|| refused("a decimal number"))
    }
}

/// Whether the text is a number: digits, with at most a sign, a point and an exponent.
fn is_number(text: &str) -> bool {
    fn unsigned(part: &str) -> &str {
        part.strip_prefix(['+', '-']).unwrap_or(part)
    }
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    let (base, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let (base, exponent) = (unsigned(base), unsigned(exponent));
    let (whole, fraction) = base.split_once('.').unwrap_or((base, ""));
    [whole, fraction, exponent].into_iter().all(digits)
        && !(whole.is_empty() && fraction.is_empty())
        && !exponent.is_empty()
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
            return Ok(serde::Deserialize::deserialize(Exact(&value))
                .map_or_else(|_| Self::Unknown(value.into()), Self::Failure));
        }
        Ok(serde::Deserialize::deserialize(Exact(&value))
            .map(Self::Success)
            .or_else(|_| serde::Deserialize::deserialize(Exact(&value)).map(Self::Failure))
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
