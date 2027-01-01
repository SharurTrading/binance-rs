// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Native Options stream dispatch and retained future fields.
pub use crate::core::wire::UnknownMessage;
use serde_json::Value;

use crate::{Error, core::zeroized::zeroized};

/// Provider-native market evidence, without consumer policy.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MarketPayload {
    /// Documented `IndexPriceStreams` event.
    IndexPriceStreams(Box<Vec<super::stream_models::IndexPriceStreamsEventItem>>),
    /// Documented `KlineCandlestickStreams` event.
    KlineCandlestickStreams(Box<super::stream_models::KlineCandlestickStreamsEvent>),
    /// Documented `OptionMarkPrice` event.
    OptionMarkPrice(Box<Vec<super::stream_models::OptionMarkPriceEventItem>>),
    /// Documented `NewSymbolInfo` event.
    NewSymbolInfo(Box<super::stream_models::NewSymbolInfoEvent>),
    /// Documented `OpenInterest` event.
    OpenInterest(Box<Vec<super::stream_models::OpenInterestEventItem>>),
    /// Documented `DiffBookDepthStreams` event.
    DiffBookDepthStreams(Box<super::stream_models::DiffBookDepthStreamsEvent>),
    /// Documented `IndividualSymbolBookTickerStreams` event.
    IndividualSymbolBookTickerStreams(
        Box<super::stream_models::IndividualSymbolBookTickerStreamsEvent>,
    ),
    /// Documented `PartialBookDepthStreams` event.
    PartialBookDepthStreams(Box<super::stream_models::PartialBookDepthStreamsEvent>),
    /// Documented `Hour24Ticker` event.
    Hour24Ticker(Box<super::stream_models::Hour24TickerEvent>),
    /// Documented `TradeStreams` event.
    TradeStreams(Box<super::stream_models::TradeStreamsEvent>),
    /// Future event evidence, retained with redacted diagnostics.
    Unknown(UnknownMessage),
}

/// Provider-native user evidence, without consumer policy.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum UserPayload {
    /// Documented `AccountUpdate` event.
    AccountUpdate(Box<super::stream_models::AccountUpdateEvent>),
    /// Documented `BalancePositionUpdate` event.
    BalancePositionUpdate(Box<super::stream_models::BalancePositionUpdateEvent>),
    /// Documented `GreekUpdate` event.
    GreekUpdate(Box<super::stream_models::GreekUpdateEvent>),
    /// Documented `ListenKeyExpired` event.
    ListenKeyExpired(Box<super::stream_models::ListenKeyExpiredEvent>),
    /// Documented `OrderTradeUpdate` event.
    OrderTradeUpdate(Box<super::stream_models::OrderTradeUpdateEvent>),
    /// Documented `RiskLevelChange` event.
    RiskLevelChange(Box<super::stream_models::RiskLevelChangeEvent>),
    /// Future event evidence, retained with redacted diagnostics.
    Unknown(UnknownMessage),
}

/// Decode a documented user-data payload or its stream/data envelope.
/// Partial balance and position updates contain only changed entries.
///
/// # Errors
/// Returns a named field diagnostic for malformed known records, or a
/// continuity gap for a missing event kind.
pub fn user_payload(value: Value) -> Result<UserPayload, Error> {
    // A message can name the listen key, even one that is refused here, and so can the stream
    // name of its envelope, so both are zeroized on drop.
    let mut value = zeroized(value);
    if value.get("stream").is_some() {
        let data = value.get_mut("data").map(Value::take);
        value = zeroized(data.ok_or(Error::Gap("Options private stream envelope"))?);
    }
    let event = value
        .get("e")
        .and_then(Value::as_str)
        .ok_or(Error::Gap("Options user event kind"))?;
    match event {
        "ACCOUNT_UPDATE" => crate::core::decode::decode_account_event("ACCOUNT_UPDATE", &value)
            .map(|v| UserPayload::AccountUpdate(Box::new(v))),
        "BALANCE_POSITION_UPDATE" => {
            crate::core::decode::decode_account_event("BALANCE_POSITION_UPDATE", &value)
                .map(|v| UserPayload::BalancePositionUpdate(Box::new(v)))
        }
        "GREEK_UPDATE" => crate::core::decode::decode_account_event("GREEK_UPDATE", &value)
            .map(|v| UserPayload::GreekUpdate(Box::new(v))),
        "listenKeyExpired" => crate::core::decode::decode_account_event("listenKeyExpired", &value)
            .map(|v| UserPayload::ListenKeyExpired(Box::new(v))),
        "ORDER_TRADE_UPDATE" => {
            let record: super::stream_models::OrderTradeUpdateEvent =
                crate::core::decode::decode_account_event("ORDER_TRADE_UPDATE", &value)?;
            if record.o.n != crate::Decimal::ZERO && record.o.upper_n.is_none() {
                return Err(crate::core::decode::malformed(
                    "ORDER_TRADE_UPDATE",
                    "o.N",
                    "the asset of a nonzero commission",
                ));
            }
            Ok(UserPayload::OrderTradeUpdate(Box::new(record)))
        }
        "RISK_LEVEL_CHANGE" => {
            crate::core::decode::decode_account_event("RISK_LEVEL_CHANGE", &value)
                .map(|v| UserPayload::RiskLevelChange(Box::new(v)))
        }
        _ => Ok(UserPayload::Unknown(UnknownMessage::kept(value))),
    }
}

pub(crate) fn market_payload(kind: &str, value: Value) -> Result<MarketPayload, Error> {
    match kind {
        "indexPriceStreams" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::IndexPriceStreams(Box::new(v))),
        "klineCandlestickStreams" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::KlineCandlestickStreams(Box::new(v))),
        "optionMarkPrice" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::OptionMarkPrice(Box::new(v))),
        "newSymbolInfo" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::NewSymbolInfo(Box::new(v))),
        "openInterest" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::OpenInterest(Box::new(v))),
        "diffBookDepthStreams" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::DiffBookDepthStreams(Box::new(v))),
        "individualSymbolBookTickerStreams" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::IndividualSymbolBookTickerStreams(Box::new(v))),
        "partialBookDepthStreams" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::PartialBookDepthStreams(Box::new(v))),
        "hour24Ticker" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::Hour24Ticker(Box::new(v))),
        "tradeStreams" => crate::core::decode::decode_event(kind, value)
            .map(|v| MarketPayload::TradeStreams(Box::new(v))),
        _ => Ok(MarketPayload::Unknown(value.into())),
    }
}

/// Asset for monetary valuations explicitly denominated by Options documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValuationAsset {
    /// USDT, as specified for `ACCOUNT_UPDATE` valuations.
    Usdt,
}
impl super::stream_models::AccountUpdateEvent {
    /// Documented valuation asset; no currency is selected or converted.
    #[must_use]
    pub fn valuation_asset(&self) -> ValuationAsset {
        ValuationAsset::Usdt
    }
}
