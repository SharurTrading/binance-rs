// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Exact wire primitives and batch outcomes.

use crate::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::core::wire::KlineRow;
pub(crate) use crate::core::wire::{
    decimal, decimal_empty, decimal_option, decimal_option_empty, decimal_option_null_string,
    parse_decimal,
};

pub use super::super::futures_wire::{
    BatchFailure, BatchResult, MarginAsset, PriceKline, PriceLevel, StatedIdentity,
};

/// A Futures REST candlestick's documented twelve columns.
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
    pub contract_volume: Decimal,
    /// UTC closing timestamp in milliseconds.
    pub close_time: i64,
    /// Base-asset volume.
    pub base_volume: Decimal,
    /// Trade count.
    pub trades: i64,
    /// Taker buy contract volume.
    pub taker_buy_contract_volume: Decimal,
    /// Taker buy base-asset volume.
    pub taker_buy_base_volume: Decimal,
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
        tuple.serialize_element(&self.contract_volume.to_string())?;
        tuple.serialize_element(&self.close_time)?;
        tuple.serialize_element(&self.base_volume.to_string())?;
        tuple.serialize_element(&self.trades)?;
        tuple.serialize_element(&self.taker_buy_contract_volume.to_string())?;
        tuple.serialize_element(&self.taker_buy_base_volume.to_string())?;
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
            contract_volume,
            close_time,
            base_volume,
            trades,
            taker_buy_contract_volume,
            taker_buy_base_volume,
            reserved,
        ) = KlineRow::deserialize(d)?;
        Ok(Self {
            open_time,
            open,
            high,
            low,
            close,
            contract_volume,
            close_time,
            base_volume,
            trades,
            taker_buy_contract_volume,
            taker_buy_base_volume,
            reserved,
        })
    }
}
