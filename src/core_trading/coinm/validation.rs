// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{
        ParameterView,
        interval::{DAY, HOUR, Interval, YEAR, id_excludes_times},
        selection::{at_least_one, at_most_one},
    },
};
use serde_json::Value;

use crate::core_trading::futures::validation::{
    required, str_field, truth, validate_cancel_batch, validate_close_position,
    validate_price_protection, validate_type_fields,
};

pub(crate) fn validate(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    crate::core::validate_parameters(p, &[], &[], &[])?;
    if p.get("recvWindow").is_some_and(|v| {
        crate::core::request::text(v)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .is_none()
    }) {
        return Err(Error::Validation(
            "Futures recvWindow must be integer milliseconds",
        ));
    }
    validate_order_enums(p)?;
    validate_batch(op, p)?;
    validate_symbol_or_pair(op, p)?;
    if op == "newOrder" {
        validate_standard_order(p)?;
        validate_type_fields(p)?;
        // The page gives it to the stop and take-profit types, which use the algo endpoint.
        validate_price_protection(p, &[])?;
    }
    if op == "newAlgoOrder" {
        required(p, &["algoType", "symbol", "side", "type", "clientAlgoId"])?;
        if str_field(p, "algoType") != Some("CONDITIONAL") {
            return Err(Error::Validation("algoType"));
        }
        match str_field(p, "type") {
            Some("STOP" | "TAKE_PROFIT") => {
                required(p, &["quantity", "triggerPrice"])?;
                if !p.contains_key("price") && !p.contains_key("priceMatch") {
                    return Err(Error::Validation("conditional limit price"));
                }
            }
            Some("STOP_MARKET" | "TAKE_PROFIT_MARKET") => {
                required(p, &["triggerPrice"])?;
                if !truth(p, "closePosition") {
                    required(p, &["quantity"])?;
                }
            }
            Some("TRAILING_STOP_MARKET") => required(p, &["quantity", "callbackRate"])?,
            _ => return Err(Error::Validation("algo order type")),
        }
        validate_type_fields(p)?;
        validate_price_protection(p, &["STOP_MARKET", "TAKE_PROFIT_MARKET"])?;
    }
    if op == "modifyOrder" {
        // Native pinned REST/WS catalogs and the migrated COIN-M contract
        // require an explicit price. priceMatch does not establish an exception;
        // see docs/futures-modify-order-evidence.md.
        required(p, &["symbol", "side", "quantity", "price"])?;
    }
    if matches!(
        op,
        "cancelOrder"
            | "queryOrder"
            | "queryCurrentOpenOrder"
            | "modifyOrder"
            | "getOrderModifyHistory"
    ) && !p.contains_key("orderId")
        && !p.contains_key("origClientOrderId")
    {
        return Err(Error::Validation("order identity required"));
    }
    if matches!(op, "cancelAlgoOrder" | "queryAlgoOrder")
        && !p.contains_key("algoId")
        && !p.contains_key("clientAlgoId")
    {
        return Err(Error::Validation("algo identity required"));
    }
    if p.contains_key("price") && p.contains_key("priceMatch") {
        return Err(Error::Validation("price conflicts with priceMatch"));
    }
    if str_field(p, "positionSide").is_some_and(|s| s != "BOTH") && p.contains_key("reduceOnly") {
        return Err(Error::Validation("reduceOnly is forbidden in hedge mode"));
    }
    validate_close_position(p)?;
    if op == "cancelMultipleOrders" {
        validate_cancel_batch(p)?;
    }
    if let Some(interval) = history_interval(op) {
        interval.check(p)?;
    }
    // https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#account-trade-list
    if op == "accountTradeList" {
        id_excludes_times(p, &["fromId"])?;
    }
    Ok(())
}

/// Which reads take a `symbol` or a `pair`, and what a `pair` leaves out. Two of the rules are
/// in the Chinese notes alone: `allOrders` does not take both, and position information does not
/// take `marginAsset` with `pair`. The WebSocket API page of that read has no such note, and the
/// rule is held there too, because it is the same read:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/market-data#symbol-price-ticker>
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#account-trade-list>
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#all-orders>
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#position-information>
fn validate_symbol_or_pair(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    const SYMBOL_OR_PAIR: [&str; 2] = ["symbol", "pair"];
    if matches!(
        op,
        "ticker24hrPriceChangeStatistics"
            | "symbolPriceTicker"
            | "symbolOrderBookTicker"
            | "accountTradeList"
            | "allOrders"
    ) {
        at_most_one(p, &SYMBOL_OR_PAIR, "symbol conflicts with pair")?;
    }
    if matches!(op, "accountTradeList" | "allOrders") {
        at_least_one(p, &SYMBOL_OR_PAIR, "symbol or pair required")?;
        at_most_one(p, &["pair", "orderId"], "pair conflicts with orderId")?;
    }
    if op == "accountTradeList" {
        at_most_one(p, &["pair", "fromId"], "pair conflicts with fromId")?;
    }
    if op == "positionInformation" {
        at_most_one(
            p,
            &["marginAsset", "pair"],
            "marginAsset conflicts with pair",
        )?;
    }
    Ok(())
}

/// The longest time each read may span, as the notes of its operation state it:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api>.
fn history_interval(op: &str) -> Option<Interval> {
    match op {
        "compressedAggregateTradesList" => Some(Interval::Under(HOUR)),
        "allOrders" | "queryAllAlgoOrders" => Some(Interval::Under(7 * DAY)),
        "accountTradeList" => Some(Interval::AtMost(7 * DAY)),
        "klineCandlestickData"
        | "continuousContractKlineCandlestickData"
        | "indexPriceKlineCandlestickData"
        | "markPriceKlineCandlestickData" => Some(Interval::AtMost(200 * DAY)),
        "getIncomeHistory"
        | "getDownloadIdForFuturesOrderHistory"
        | "getDownloadIdForFuturesTradeHistory"
        | "getDownloadIdForFuturesTransactionHistory" => Some(Interval::AtMost(YEAR)),
        _ => None,
    }
}

fn validate_batch(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    if matches!(op, "placeMultipleOrders" | "modifyMultipleOrders") {
        let batch = p
            .get("batchOrders")
            .and_then(Value::as_array)
            .ok_or(Error::Validation("batchOrders"))?;
        if batch.is_empty() || batch.len() > 5 {
            return Err(Error::Validation("documented five-order batch maximum"));
        }
        let mut ids = std::collections::BTreeSet::new();
        for member in batch {
            let member = member
                .as_object()
                .ok_or(Error::Validation("batch member"))?;
            validate(
                if op == "placeMultipleOrders" {
                    "newOrder"
                } else {
                    "modifyOrder"
                },
                member,
            )?;
            if let Some(id) = str_field(member, "newClientOrderId")
                && !ids.insert(id)
            {
                return Err(Error::Validation("duplicate batch client ID"));
            }
        }
    }
    Ok(())
}

fn validate_order_enums(p: &impl ParameterView) -> Result<(), Error> {
    crate::core::validate_parameters(
        p,
        &[],
        &[
            ("side", &["BUY", "SELL"]),
            ("positionSide", &["BOTH", "LONG", "SHORT"]),
            ("timeInForce", &["GTC", "IOC", "FOK", "GTX"]),
            ("reduceOnly", &["true", "false"]),
            ("closePosition", &["true", "false"]),
            (
                "priceMatch",
                &[
                    "NONE",
                    "OPPONENT",
                    "OPPONENT_5",
                    "OPPONENT_10",
                    "OPPONENT_20",
                    "QUEUE",
                    "QUEUE_5",
                    "QUEUE_10",
                    "QUEUE_20",
                ],
            ),
            ("newOrderRespType", &["ACK", "RESULT"]),
        ],
        &[],
    )?;
    // Only an algo order can trail, by 0.1 to 20 percent:
    // https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order
    if let Some(value) = p.get("callbackRate") {
        let value =
            super::wire::parse_decimal(value).map_err(|_| Error::Validation("callbackRate"))?;
        if value < crate::Decimal::new(1, 1) || value > crate::Decimal::from(20) {
            return Err(Error::Validation(
                "callbackRate outside its documented range",
            ));
        }
    }
    Ok(())
}

fn validate_standard_order(p: &impl ParameterView) -> Result<(), Error> {
    required(p, &["symbol", "side", "type", "newClientOrderId"])?;
    match str_field(p, "type") {
        Some("LIMIT") => {
            required(p, &["timeInForce", "quantity"])?;
            if !p.contains_key("price") && !p.contains_key("priceMatch") {
                return Err(Error::Validation("LIMIT needs price or priceMatch"));
            }
        }
        Some("MARKET") => required(p, &["quantity"])?,
        _ => {
            return Err(Error::Validation(
                "conditional execution uses the algo endpoint",
            ));
        }
    }
    Ok(())
}

/// No COIN-M request carries a time that is checked against the venue clock: its order
/// pages list neither `GTD` nor `goodTillDate`.
#[allow(
    clippy::unnecessary_wraps,
    reason = "every product's operations share this hook's signature"
)]
pub(crate) fn validate_time(_p: &impl ParameterView, _now: u64) -> Result<(), Error> {
    Ok(())
}

/// Whether a venue answer is a refusal of the request. The rule is the one both Futures
/// products share, over the codes this product's error-code page documents and those the
/// venue was observed to refuse with.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    use super::error_codes::{DEFINITIVE, OBSERVED};
    use crate::core_trading::futures::error_codes::definitive;
    definitive(status, value, &DEFINITIVE) || definitive(status, value, &OBSERVED)
}
