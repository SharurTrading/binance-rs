// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Exact financial wire values for SAPI.
use crate::Decimal;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::core::wire::{PriceRow, integer};
pub(crate) use crate::core::wire::{
    decimal, decimal_option, decimal_option_empty as decimal_empty_option,
    decimal_option_null_string, parse_decimal,
};

/// An exact native depth price/quantity pair; zero quantity remains a deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PriceLevel {
    /// Exact price, retaining its reported sign.
    pub price: Decimal,
    /// Exact quantity, retaining zero removal evidence.
    pub quantity: Decimal,
}
impl serde::Serialize for PriceLevel {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&[self.price.to_string(), self.quantity.to_string()], s)
    }
}
impl<'de> Deserialize<'de> for PriceLevel {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let PriceRow(price, quantity) = PriceRow::deserialize(d)?;
        Ok(Self { price, quantity })
    }
}
/// Alpha's documented twelve-column candlestick with exact financial values.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Kline {
    /// Opening UTC epoch milliseconds.
    pub open_time: i64,
    /// Opening price.
    pub open: Decimal,
    /// Highest price.
    pub high: Decimal,
    /// Lowest price.
    pub low: Decimal,
    /// Closing price.
    pub close: Decimal,
    /// Base asset volume.
    pub volume: Decimal,
    /// Closing UTC epoch milliseconds.
    pub close_time: i64,
    /// Quote asset volume.
    pub quote_volume: Decimal,
    /// Native trade count.
    pub trades: i64,
    /// Taker buy base volume.
    pub taker_buy_base_volume: Decimal,
    /// Taker buy quote volume.
    pub taker_buy_quote_volume: Decimal,
    /// Reserved final venue column, kept exactly.
    pub reserved: Value,
}
impl serde::Serialize for Kline {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut row = s.serialize_tuple(12)?;
        row.serialize_element(&self.open_time)?;
        for value in [self.open, self.high, self.low, self.close, self.volume] {
            row.serialize_element(&value.to_string())?;
        }
        row.serialize_element(&self.close_time)?;
        row.serialize_element(&self.quote_volume.to_string())?;
        row.serialize_element(&self.trades)?;
        row.serialize_element(&self.taker_buy_base_volume.to_string())?;
        row.serialize_element(&self.taker_buy_quote_volume.to_string())?;
        row.serialize_element(&self.reserved)?;
        row.end()
    }
}
/// The columns as sent, decoded in place so that a refusal names the column. Alpha documents
/// its integers as text.
#[derive(Deserialize)]
#[serde(expecting = "twelve kline columns")]
struct KlineRow(
    #[serde(deserialize_with = "integer")] i64,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "integer")] i64,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "integer")] i64,
    #[serde(deserialize_with = "decimal")] Decimal,
    #[serde(deserialize_with = "decimal")] Decimal,
    Value,
);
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
            taker_buy_base_volume,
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
            taker_buy_base_volume,
            taker_buy_quote_volume,
            reserved,
        })
    }
}
