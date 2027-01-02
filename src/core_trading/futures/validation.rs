// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{Error, core::ParameterView};
use serde_json::Value;

pub(crate) fn str_field<'a>(p: &'a impl ParameterView, name: &str) -> Option<&'a str> {
    p.get(name).and_then(Value::as_str)
}
pub(crate) fn truth(p: &impl ParameterView, name: &str) -> bool {
    p.get(name)
        .is_some_and(|v| v == &Value::Bool(true) || v.as_str() == Some("true"))
}
pub(crate) fn required(p: &impl ParameterView, names: &[&str]) -> Result<(), Error> {
    if names.iter().any(|n| !p.contains_key(n)) {
        return Err(Error::Validation("conditional required parameter"));
    }
    Ok(())
}
/// One list names one to ten orders, as both catalogs state for the
/// [USDⓈ-M](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#cancel-multiple-orders)
/// and [COIN-M](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#cancel-multiple-orders)
/// batch cancels. Their Chinese note alone adds that both lists must not be sent together.
/// The generated bindings hold the maximum of ten.
pub(crate) fn validate_cancel_batch(p: &impl ParameterView) -> Result<(), Error> {
    let lists = (p.get("orderIdList"), p.get("origClientOrderIdList"));
    let ((Some(list), None) | (None, Some(list))) = lists else {
        return Err(Error::Validation("one batch cancellation identity list"));
    };
    if list.as_array().is_none_or(Vec::is_empty) {
        return Err(Error::Validation("empty batch cancellation list"));
    }
    Ok(())
}
/// Refuse a field that the type of a Futures order does not take. The pages make `priceMatch`
/// "only available for" three types, and give each of the others as "used with" its own:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#new-algo-order>
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#test-order>
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order>
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-order>
///
/// A `MARKET` order has no `price` either. The definitions say so of USDⓈ-M, and those of
/// Portfolio Margin of both markets, while the COIN-M ones are silent:
/// <https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/common-definition>
/// <https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/common-definition>
pub(crate) fn validate_type_fields(p: &impl ParameterView) -> Result<(), Error> {
    let kind = str_field(p, "type");
    // Were the venue to ignore it, an order meant to keep to a price would trade at any.
    if kind == Some("MARKET") && p.contains_key("price") {
        return Err(Error::Validation("a MARKET order has no price"));
    }
    if p.contains_key("priceMatch") && !matches!(kind, Some("LIMIT" | "STOP" | "TAKE_PROFIT")) {
        return Err(Error::Validation(
            "priceMatch needs a LIMIT, STOP or TAKE_PROFIT order",
        ));
    }
    if kind != Some("TRAILING_STOP_MARKET")
        && ["activatePrice", "activationPrice", "callbackRate"]
            .iter()
            .any(|name| p.contains_key(name))
    {
        return Err(Error::Validation(
            "an activation price or callback rate needs TRAILING_STOP_MARKET",
        ));
    }
    if p.contains_key("stopPrice")
        && !matches!(
            kind,
            Some("STOP" | "STOP_MARKET" | "TAKE_PROFIT" | "TAKE_PROFIT_MARKET")
        )
    {
        return Err(Error::Validation(
            "a stop price needs a stop or take-profit order",
        ));
    }
    Ok(())
}
/// Refuse `priceProtect` on a type outside `types`, those that the order's page gives it to. The
/// default, `false`, asks for nothing, so it is sent with any type.
pub(crate) fn validate_price_protection(
    p: &impl ParameterView,
    types: &[&str],
) -> Result<(), Error> {
    if truth(p, "priceProtect") && !str_field(p, "type").is_some_and(|kind| types.contains(&kind)) {
        return Err(Error::Validation("the order type has no price protection"));
    }
    Ok(())
}
/// An order that closes a whole position states no quantity. In Hedge Mode it cannot buy on the
/// `LONG` side or sell on the `SHORT` side, as the notes of both algo order pages say.
pub(crate) fn validate_close_position(p: &impl ParameterView) -> Result<(), Error> {
    if !truth(p, "closePosition") {
        return Ok(());
    }
    if p.contains_key("quantity") || p.contains_key("reduceOnly") {
        return Err(Error::Validation(
            "closePosition conflicts with quantity/reduceOnly",
        ));
    }
    if matches!(
        (str_field(p, "positionSide"), str_field(p, "side")),
        (Some("LONG"), Some("BUY")) | (Some("SHORT"), Some("SELL"))
    ) {
        return Err(Error::Validation(
            "closePosition must reduce the position side",
        ));
    }
    Ok(())
}
