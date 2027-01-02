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

/// A batch cancellation names its orders in one of two lists. The generated bindings hold each
/// to its documented ten orders; an empty list names none:
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade#cancel-multiple-orders>,
/// <https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#cancel-multiple-orders>.
pub(crate) fn cancellation_lists(p: &impl ParameterView) -> Result<(), Error> {
    let lists = ["orderIdList", "origClientOrderIdList"].map(|name| p.get(name));
    if lists.iter().all(Option::is_none) {
        return Err(Error::Validation("batch cancellation identities"));
    }
    for list in lists.into_iter().flatten() {
        let orders = list
            .as_array()
            .ok_or(Error::Validation("batch cancellation identities"))?;
        if orders.is_empty() {
            return Err(Error::Validation("empty batch cancellation list"));
        }
    }
    Ok(())
}
