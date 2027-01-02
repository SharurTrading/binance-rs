// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Decimal, Error,
    core::{
        ParameterView,
        interval::{DAY, Interval, id_excludes_times},
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn required(p: &impl ParameterView, fields: &[&str]) -> Result<(), Error> {
    if fields.iter().any(|f| !p.contains_key(f)) {
        return Err(Error::Validation("required Spot parameter"));
    }
    Ok(())
}
pub(super) fn text<'a>(p: &'a impl ParameterView, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}
pub(crate) fn validate(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    if op == "userDataFilter" {
        return validate_filter(p);
    }
    crate::core::validate_parameters(p, &[], &[], &[])?;
    for key in [
        "quantity",
        "quoteOrderQty",
        "icebergQty",
        "quoteNotionalLimit",
    ] {
        if let Some(v) = p.get(key) {
            let d =
                super::wire::parse_decimal(v).map_err(|_| Error::Validation("Spot magnitude"))?;
            if d <= Decimal::ZERO {
                return Err(Error::Validation("positive Spot magnitude"));
            }
        }
    }
    if p.contains_key("symbol") && p.contains_key("symbols") {
        return Err(Error::Validation("symbol conflicts with symbols"));
    }
    if matches!(op, "ticker" | "tickerTradingDay")
        && !p.contains_key("symbol")
        && !p.contains_key("symbols")
    {
        return Err(Error::Validation("ticker symbol selection required"));
    }
    if let Some(symbols) = p.get("symbols") {
        let symbols = symbols
            .as_array()
            .ok_or(Error::Validation("symbols array"))?;
        if symbols.is_empty() {
            return Err(Error::Validation("empty symbols"));
        }
        for s in symbols {
            crate::Symbol::new(s.as_str().ok_or(Error::Validation("symbol identity"))?)?;
        }
    }
    if p.get("limit")
        .is_some_and(|v| v.as_i64().is_none_or(|v| v < 1))
    {
        return Err(Error::Validation("positive limit"));
    }
    if let (Some(start), Some(end)) = (
        p.get("startTime").and_then(Value::as_i64),
        p.get("endTime").and_then(Value::as_i64),
    ) && (start < 0 || end < start)
    {
        return Err(Error::Validation("time range"));
    }
    // https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account
    if matches!(
        op,
        "allOrders" | "allOrderList" | "allOrderLists" | "myTrades" | "myAllocations"
    ) {
        Interval::AtMost(DAY).check(p)?;
    }
    id_excludes_times(p, ids_without_times(op))?;
    if matches!(
        op,
        "getOrder" | "deleteOrder" | "orderStatus" | "orderCancel"
    ) && !p.contains_key("orderId")
        && !p.contains_key("origClientOrderId")
    {
        return Err(Error::Validation("Spot order identity required"));
    }
    if matches!(op, "newOrder" | "orderPlace" | "orderTest") {
        validate_order(p)?;
    }
    if matches!(
        op,
        "userDataStreamSubscribe" | "userDataStreamSubscribeSignature"
    ) && let Some(filter) = p.get("filter")
    {
        validate_filter(
            filter
                .as_object()
                .ok_or(Error::Validation("user data filter"))?,
        )?;
    }
    if let Some(tz) = text(p, "timeZone") {
        let (negative, value) = tz.strip_prefix('-').map_or((false, tz), |v| (true, v));
        let value = value.strip_prefix('+').unwrap_or(value);
        let (hour, minute) = value.split_once(':').unwrap_or((value, "0"));
        let hour = hour
            .parse::<i32>()
            .map_err(|_| Error::Validation("timeZone"))?;
        let minute = minute
            .parse::<i32>()
            .map_err(|_| Error::Validation("timeZone"))?;
        let minutes = hour
            .checked_mul(60)
            .and_then(|v| v.checked_add(minute))
            .ok_or(Error::Validation("timeZone"))?;
        if hour < 0 || !(0..60).contains(&minute) || minutes > if negative { 720 } else { 840 } {
            return Err(Error::Validation("timeZone"));
        }
    }
    validate_advanced(op, p)
}
/// The ids that a history read does not take beside `startTime` or `endTime`. The WebSocket API
/// pages of `myTrades` and `tradesAggregate` say so. The REST page of `myTrades` and both pages
/// of `myAllocations` list every supported combination, and none has an id and a time. The REST
/// page of `aggTrades` says nothing, so that read is left to the venue:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/account#my-trades>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account#my-trades>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account#my-allocations>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/market#trades-aggregate>
fn ids_without_times(op: &str) -> &'static [&'static str] {
    match op {
        "allOrderList" | "allOrderLists" | "tradesAggregate" => &["fromId"],
        "myTrades" => &["fromId", "orderId"],
        "myAllocations" => &["fromAllocationId", "orderId"],
        _ => &[],
    }
}
// A subscription filter names events by their own short fields. The venue's
// validation table refuses an empty filter, an empty or repeated value list, an
// unknown key and an unrecognized event type. Assets and symbols arrive as typed
// identities; whether one is listed, and every execution type, is the venue's to judge:
// https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#user-data-stream-subscription-filters
fn validate_filter<'a>(
    filter: impl IntoIterator<Item = (&'a String, &'a Value)>,
) -> Result<(), Error> {
    const EVENT_TYPES: [&str; 5] = [
        "executionReport",
        "balanceUpdate",
        "outboundAccountPosition",
        "listStatus",
        "externalLockUpdate",
    ];
    let mut filter = filter.into_iter().peekable();
    if filter.peek().is_none() {
        return Err(Error::Validation("empty user data filter"));
    }
    for (key, values) in filter {
        let values = values
            .as_array()
            .ok_or(Error::Validation("user data filter values"))?;
        if values.is_empty() {
            return Err(Error::Validation("empty user data filter values"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for value in values {
            let value = value
                .as_str()
                .ok_or(Error::Validation("user data filter value"))?;
            if !seen.insert(value) {
                return Err(Error::Validation("duplicate user data filter value"));
            }
            match key.as_str() {
                "e" if !EVENT_TYPES.contains(&value) => {
                    return Err(Error::Validation("user data filter value"));
                }
                "a" | "e" | "s" | "x" => (),
                _ => return Err(Error::Validation("user data filter key")),
            }
        }
    }
    Ok(())
}

/// The rules of one order, whether it is sent alone or is a leg of a list.
pub(super) fn validate_order(p: &impl ParameterView) -> Result<(), Error> {
    validate_order_terms(p)?;
    super::order_fields::validate(p)
}

fn validate_order_terms(p: &impl ParameterView) -> Result<(), Error> {
    required(p, &["symbol", "side", "type", "newClientOrderId"])?;
    let quantity = p.contains_key("quantity");
    let quote = p.contains_key("quoteOrderQty");
    if quantity && quote {
        return Err(Error::Validation(
            "base quantity conflicts with quote spend",
        ));
    }
    // A quote notional limit caps what a BUY order may spend. The venue refuses it
    // on SELL orders, beside a quote spend, and on LIMIT_MAKER orders:
    // https://github.com/binance/binance-spot-api-docs/blob/master/faqs/quoteNotionalLimit.md
    if p.contains_key("quoteNotionalLimit") {
        if text(p, "side") != Some("BUY") {
            return Err(Error::Validation("quote notional limit requires BUY"));
        }
        if quote {
            return Err(Error::Validation(
                "quote notional limit conflicts with quote spend",
            ));
        }
        if text(p, "type") == Some("LIMIT_MAKER") {
            return Err(Error::Validation(
                "quote notional limit conflicts with LIMIT_MAKER",
            ));
        }
    }
    validate_peg(p)?;
    let pegged = p.contains_key("pegPriceType");
    let price = || {
        if pegged || p.contains_key("price") {
            Ok(())
        } else {
            Err(Error::Validation("Spot limit price required"))
        }
    };
    match text(p, "type") {
        Some("MARKET") => {
            if quantity == quote {
                return Err(Error::Validation(
                    "MARKET requires base quantity or quote spend",
                ));
            }
            if p.contains_key("price") || pegged {
                return Err(Error::Validation("MARKET price/peg"));
            }
        }
        Some("LIMIT") => {
            required(p, &["quantity", "timeInForce"])?;
            price()?;
        }
        Some("LIMIT_MAKER") => {
            required(p, &["quantity"])?;
            price()?;
        }
        Some("STOP_LOSS" | "TAKE_PROFIT" | "STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT") => {
            required(p, &["quantity"])?;
            if !p.contains_key("stopPrice") && !p.contains_key("trailingDelta") {
                return Err(Error::Validation("Spot stop trigger required"));
            }
            if matches!(
                text(p, "type"),
                Some("STOP_LOSS_LIMIT" | "TAKE_PROFIT_LIMIT")
            ) {
                required(p, &["timeInForce"])?;
                price()?;
            }
        }
        _ => return Err(Error::Validation("Spot order type")),
    }
    if quote && text(p, "type") != Some("MARKET") {
        return Err(Error::Validation("quote spend requires MARKET"));
    }
    // Pending legs and WebSocket cancel-replace document this field as DECIMAL, which
    // travels as a string; other orders document an integer.
    if p.get("trailingDelta")
        .is_some_and(|v| !super::wire::parse_decimal(v).is_ok_and(|v| v > Decimal::ZERO))
    {
        return Err(Error::Validation("positive trailing delta"));
    }
    validate_strategy_type(p, "strategyType")
}
// The order pages reserve every strategy type below 1,000,000, for each order and list leg:
// https://developers.binance.com/en/docs/products/spot/rest-api
// https://developers.binance.com/en/docs/products/spot/web-socket-api
fn validate_strategy_type(p: &impl ParameterView, name: &str) -> Result<(), Error> {
    if p.get(name)
        .is_some_and(|v| v.as_i64().is_none_or(|v| v < 1_000_000))
    {
        return Err(Error::Validation("strategy type minimum"));
    }
    Ok(())
}
// What the venue documents about pegged orders. A `LIMIT` order pegged to its own side has
// to be GTC, a `LIMIT_MAKER` cannot peg to the opposite side, and an order that becomes a
// `MARKET` order has no price to peg. The offset counts price levels deeper into the book,
// so it is never negative:
// https://developers.binance.com/en/docs/products/spot/faqs/pegged_orders
// It is at most 100, which the WebSocket API page states for every order and list leg:
// https://developers.binance.com/en/docs/products/spot/web-socket-api
fn validate_peg(p: &impl ParameterView) -> Result<(), Error> {
    let offset = p.get("pegOffsetValue");
    if offset.is_some() != p.contains_key("pegOffsetType") {
        return Err(Error::Validation("peg offset pair"));
    }
    if !p.contains_key("pegPriceType") {
        return match offset {
            Some(_) => Err(Error::Validation("peg offset needs pegPriceType")),
            None => Ok(()),
        };
    }
    if offset.is_some_and(|v| v.as_i64().is_none_or(|v| !(0..=100).contains(&v))) {
        return Err(Error::Validation("peg offset price levels"));
    }
    let primary = text(p, "pegPriceType") == Some("PRIMARY_PEG");
    match text(p, "type") {
        Some("STOP_LOSS" | "TAKE_PROFIT") => Err(Error::Validation(
            "STOP_LOSS and TAKE_PROFIT cannot be pegged",
        )),
        Some("LIMIT_MAKER") if !primary => {
            Err(Error::Validation("LIMIT_MAKER allows only PRIMARY_PEG"))
        }
        // A missing time in force is a missing LIMIT parameter, whatever the price.
        Some("LIMIT") if primary && text(p, "timeInForce").is_some_and(|v| v != "GTC") => {
            Err(Error::Validation("PRIMARY_PEG on LIMIT requires GTC"))
        }
        _ => Ok(()),
    }
}
// Signing uses millisecond timestamps; receive windows preserve three fractional digits.
pub(crate) fn validate_time(p: &BTreeMap<String, Value>, _now: u64) -> Result<(), Error> {
    crate::core::validate_parameters(p, &[], &[], &[])
}

// Spot documents every 5xx as execution-unknown, and a 408 is no verdict on the request;
// the Futures 503 message rules do not apply.
pub(crate) fn definitive(status: u16, value: &serde_json::Value) -> bool {
    crate::core::error::refusal_status(status)
        && value
            .get("code")
            .and_then(Value::as_i64)
            .is_some_and(definitive_code)
}

/// Whether `code` is a refusal the Spot error-code page documents.
pub(crate) fn definitive_code(c: i64) -> bool {
    super::error_codes::DEFINITIVE.contains(&c)
}
// Partial response semantics are specific to Spot cancel/replace. Keep the shared
// transport unaware of product codes and never retain sensitive leg bodies in errors.
pub(crate) fn partial(status: u16, value: &Value) -> Option<crate::PartialOperation> {
    use crate::{OperationLeg, Outcome, PartialOperation};
    let data = value.get("data").unwrap_or(value);
    let leg = |name: &str| -> Option<OperationLeg> {
        let result = data.get(format!("{name}Result"))?.as_str()?;
        let response = data.get(format!("{name}Response"));
        let code = response.and_then(|v| v.get("code")).and_then(Value::as_i64);
        let order_id = response
            .and_then(|v| v.get("orderId"))
            .and_then(Value::as_i64);
        let sent_id = response
            .and_then(|v| v.get("clientOrderId"))
            .and_then(Value::as_str);
        let client_order_id = sent_id
            .filter(|id| crate::core::fits_in_error(id))
            .map(str::to_owned);
        let client_order_id_omitted = sent_id.is_some() && client_order_id.is_none();
        let valid_ack = response.is_some_and(|v| {
            if name == "cancel" {
                super::rest_models::OrderCancelReplaceResponseCancelResponse::deserialize(v).is_ok()
            } else {
                super::rest_models::OrderCancelReplaceResponseNewOrderResponseValue::deserialize(v)
                    .is_ok()
            }
        });
        let outcome = match result {
            "SUCCESS"
                if order_id.is_some()
                    && client_order_id.is_some()
                    && code.is_none()
                    && valid_ack =>
            {
                Outcome::Accepted
            }
            "FAILURE" if response.is_some_and(|v| definitive(status, v)) => Outcome::Rejected,
            "NOT_ATTEMPTED" if name == "newOrder" && response.is_none_or(Value::is_null) => {
                Outcome::NotSent
            }
            _ => Outcome::Unknown,
        };
        Some(OperationLeg {
            outcome,
            code,
            order_id,
            client_order_id,
            client_order_id_omitted,
        })
    };
    let cancel = leg("cancel")?;
    let new_order = leg("newOrder")?;
    let known_status = matches!(status, 400 | 409 | 429);
    let outcome =
        if !known_status || [cancel.outcome, new_order.outcome].contains(&Outcome::Unknown) {
            Outcome::Unknown
        } else {
            match (cancel.outcome, new_order.outcome) {
                (Outcome::Accepted, Outcome::Rejected) | (Outcome::Rejected, Outcome::Accepted) => {
                    Outcome::Partial
                }
                (Outcome::Rejected, Outcome::Rejected | Outcome::NotSent) => Outcome::Rejected,
                _ => Outcome::Unknown,
            }
        };
    Some(PartialOperation {
        legs: BTreeMap::from([("cancel".into(), cancel), ("newOrder".into(), new_order)]),
        outcome,
    })
}

fn validate_advanced(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    for (name, value) in p {
        if name.to_ascii_lowercase().ends_with("clientorderid") {
            super::ClientOrderId::new(
                value
                    .as_str()
                    .ok_or(Error::Validation("Spot caller identity"))?,
            )?;
        }
        if ["Qty", "Quantity", "Price", "QuoteNotionalLimit"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        {
            let amount = super::wire::parse_decimal(value)
                .map_err(|_| Error::Validation("Spot magnitude"))?;
            if !name.ends_with("Price") && amount <= Decimal::ZERO {
                return Err(Error::Validation("positive Spot magnitude"));
            }
        }
    }
    match op {
        "orderCancelReplace" => {
            required(p, &["cancelNewClientOrderId"])?;
            if !p.contains_key("cancelOrderId") && !p.contains_key("cancelOrigClientOrderId") {
                return Err(Error::Validation("cancel identity required"));
            }
            validate_order(p)?;
        }
        "orderAmendKeepPriority" => {
            required(p, &["newClientOrderId"])?;
            if !p.contains_key("orderId") && !p.contains_key("origClientOrderId") {
                return Err(Error::Validation("amend identity required"));
            }
        }
        "getOrderList" | "orderListStatus"
            if !p.contains_key("orderListId") && !p.contains_key("origClientOrderId") =>
        {
            return Err(Error::Validation("list identity required"));
        }
        "deleteOrderList" | "orderListCancel" => {
            required(p, &["newClientOrderId"])?;
            if !p.contains_key("orderListId") && !p.contains_key("listClientOrderId") {
                return Err(Error::Validation("list identity required"));
            }
        }
        "sorOrder" | "sorOrderPlace" | "sorOrderTest" => {
            validate_order(p)?;
            if !matches!(text(p, "type"), Some("LIMIT" | "MARKET"))
                || p.contains_key("quoteOrderQty")
            {
                return Err(Error::Validation("SOR order type/amount"));
            }
            // https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#sor-order-place
            if text(p, "type") == Some("MARKET") && p.contains_key("timeInForce") {
                return Err(Error::Validation("SOR time in force needs a LIMIT order"));
            }
        }
        "orderOco" | "orderListPlace" => {
            required(
                p,
                &[
                    "listClientOrderId",
                    "limitClientOrderId",
                    "stopClientOrderId",
                ],
            )?;
            validate_strategy_type(p, "limitStrategyType")?;
            validate_strategy_type(p, "stopStrategyType")?;
            if p.contains_key("stopLimitPrice") {
                required(p, &["stopLimitTimeInForce"])?;
            }
            // `stopIcebergQty` is for a STOP_LOSS_LIMIT leg. Without `stopLimitPrice` that leg is
            // a STOP_LOSS. The LIMIT_MAKER leg has no time in force to state beside
            // `limitIcebergQty`:
            // https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-list-place
            if p.contains_key("stopIcebergQty") {
                if !p.contains_key("stopLimitPrice") {
                    return Err(Error::Validation(super::order_fields::MARKET_ICEBERG));
                }
                if text(p, "stopLimitTimeInForce") != Some("GTC") {
                    return Err(Error::Validation("iceberg requires GTC"));
                }
            }
        }
        name if name.starts_with("orderListO") || name.starts_with("orderListPlaceO") => {
            super::order_lists::validate(op, p)?;
        }
        "myPreventedMatches"
            if !p.contains_key("orderId") && !p.contains_key("preventedMatchId") =>
        {
            return Err(Error::Validation("prevented match identity required"));
        }
        _ => (),
    }
    Ok(())
}
