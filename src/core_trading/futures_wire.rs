// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Shared Futures wire shapes with identical provider semantics.

use crate::core::exact::Exact;
use crate::core::wire::{UnknownMessage, decimal, refused};
use crate::{Decimal, Error, Outcome, SensitiveString};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

/// An exact [price, quantity] pair, retaining zero quantities for deletion updates.
///
/// Quantities can only enter through the validated constructor or deserializer.
///
/// ```compile_fail
/// use binance_client::{Decimal, usdm::wire::PriceLevel};
/// let mut level = PriceLevel::new(Decimal::ONE, Decimal::ONE)?;
/// level.quantity = -Decimal::ONE;
/// # Ok::<(), binance_client::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PriceLevel {
    /// Signed price of this level, exactly as sent; zero and negative prices are kept.
    price: Decimal,
    /// Absolute quantity at this level, not a delta.
    quantity: Decimal,
}
impl PriceLevel {
    /// Signed price exactly as stated by the venue.
    #[must_use]
    pub fn price(&self) -> Decimal {
        self.price
    }

    /// Absolute quantity; zero removes a level.
    #[must_use]
    pub fn quantity(&self) -> Decimal {
        self.quantity
    }

    /// Construct a Futures price level without rounding.
    ///
    /// The price is signed: the venue states no sign for a level price, so its
    /// sign is the consumer's to judge. The venue documents each level's quantity
    /// as the absolute quantity for a price level in both the
    /// [USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/websocket-market-streams/How-to-manage-a-local-order-book-correctly)
    /// and [COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/websocket-market-streams/How-to-manage-a-local-order-book-correctly) documentation.
    ///
    /// # Errors
    /// Refuses a negative quantity, which an absolute level quantity cannot be.
    pub fn new(price: Decimal, quantity: Decimal) -> Result<Self, Error> {
        if quantity < Decimal::ZERO {
            return Err(Error::Validation("price level"));
        }
        Ok(Self { price, quantity })
    }
}
/// A level as sent, decoded in place so that a refusal names the column.
#[derive(Deserialize)]
#[serde(expecting = "a price and quantity pair")]
struct Row(
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "absolute_quantity")] Decimal,
);
fn absolute_quantity<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
    let quantity = decimal(d)?;
    if quantity < Decimal::ZERO {
        return Err(refused("an exact decimal of zero or more"));
    }
    Ok(quantity)
}
impl<'de> Deserialize<'de> for PriceLevel {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Row(price, quantity) = Row::deserialize(d)?;
        Self::new(price, quantity).map_err(serde::de::Error::custom)
    }
}
impl Serialize for PriceLevel {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        [self.price.to_string(), self.quantity.to_string()].serialize(s)
    }
}

/// An identity as an event states it, kept even when the venue sends a form its type refuses.
///
/// An order event can be the only push that reports a fill, and one position row must not
/// cost a whole account statement. A readable statement is validated as `T`. Any other JSON,
/// such as a number, an empty string or a client order ID outside the documented grammar,
/// stays in `Unreadable` exactly as sent, and the rest of the event is delivered with it.
/// The consumer decides what such a statement means for that order or row alone.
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
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Named(identity) => identity.serialize(s),
            Self::Unreadable(value) => value.serialize(s),
        }
    }
}
impl<'de, T: DeserializeOwned> Deserialize<'de> for StatedIdentity<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        Ok(T::deserialize(&value).map_or_else(|_| Self::Unreadable(value.into()), Self::Named))
    }
}

/// A position row's margin asset (`ma`), as the venue states it.
pub type MarginAsset = StatedIdentity<crate::Asset>;
impl MarginAsset {
    /// The stated asset, when the venue stated readable asset text.
    #[must_use]
    pub fn as_asset(&self) -> Option<&crate::Asset> {
        self.named()
    }
    /// The stated asset's spelling, when it is readable asset text.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        self.named().map(crate::Asset::as_str)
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
    Unknown(UnknownMessage),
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
    pub extra: UnknownMessage,
}
impl BatchFailure {
    /// Classify only documented rejection evidence; unknown codes remain unknown.
    ///
    /// A member's failure carries no product, so a refusal is a code both Futures
    /// error-code pages document.
    #[must_use]
    pub fn outcome(&self) -> Outcome {
        if crate::core_trading::futures::error_codes::batch_member_refused(self.code) {
            Outcome::Rejected
        } else {
            Outcome::Unknown
        }
    }
}

/// A REST index price, mark price or premium index candlestick, which has no volume.
///
/// The pages document the remaining columns as ignored, except that COIN-M calls column 8 of an
/// index or mark price candle the number of basic data. No column is a volume or a trade count.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PriceKline {
    /// Opening timestamp in milliseconds.
    pub open_time: i64,
    /// Opening price or premium.
    pub open: Decimal,
    /// Highest price or premium.
    pub high: Decimal,
    /// Lowest price or premium.
    pub low: Decimal,
    /// Closing price or premium.
    pub close: Decimal,
    /// Closing timestamp in milliseconds.
    pub close_time: i64,
    /// The columns at indices 5, 7, 8, 9, 10 and 11, retained exactly.
    pub ignored_columns: [Value; 6],
}
impl Serialize for PriceKline {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut tuple = s.serialize_tuple(12)?;
        tuple.serialize_element(&self.open_time)?;
        for price in [self.open, self.high, self.low, self.close] {
            tuple.serialize_element(&price.to_string())?;
        }
        tuple.serialize_element(&self.ignored_columns[0])?;
        tuple.serialize_element(&self.close_time)?;
        for value in &self.ignored_columns[1..] {
            tuple.serialize_element(value)?;
        }
        tuple.end()
    }
}
/// The columns as sent, decoded in place so that a refusal names the column.
#[derive(Deserialize)]
#[serde(expecting = "twelve kline columns")]
struct PriceKlineRow(
    i64,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    Value,
    i64,
    Value,
    Value,
    Value,
    Value,
    Value,
);
impl<'de> Deserialize<'de> for PriceKline {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let PriceKlineRow(
            open_time,
            open,
            high,
            low,
            close,
            fifth,
            close_time,
            seventh,
            eighth,
            ninth,
            tenth,
            eleventh,
        ) = PriceKlineRow::deserialize(d)?;
        Ok(Self {
            open_time,
            open,
            high,
            low,
            close,
            close_time,
            ignored_columns: [fifth, seventh, eighth, ninth, tenth, eleventh],
        })
    }
}
