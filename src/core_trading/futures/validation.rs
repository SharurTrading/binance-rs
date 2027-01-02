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
pub(crate) fn validate_cancel_batch(p: &impl ParameterView) -> Result<(), Error> {
    let lists = (p.get("orderIdList"), p.get("origClientOrderIdList"));
    let ((Some(list), None) | (None, Some(list))) = lists else {
        return Err(Error::Validation("one batch cancellation identity list"));
    };
    if !list
        .as_array()
        .is_some_and(|members| (1..=10).contains(&members.len()))
    {
        return Err(Error::Validation(
            "documented ten-order batch cancellation limit",
        ));
    }
    Ok(())
}
