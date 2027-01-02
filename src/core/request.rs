// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{
    Cost, Error, Outcome,
    zeroized::{Zeroized, zeroized},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    borrow::{Borrow, Cow},
    collections::BTreeMap,
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Security {
    Public,
    Key,
    Signed,
}

/// The venue counter that [`Operation::weight`] is charged to, generated from the pinned
/// schema. Only SAPI counts by account; every other host counts weight by address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WeightScope {
    Ip,
    Uid,
    /// `weight` is the IP weight; this UID weight is charged beside it.
    IpAndUid {
        uid: u64,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct Operation {
    pub name: &'static str,
    pub path: &'static str,
    pub method: &'static str,
    pub security: Security,
    pub mutation: bool,
    pub weight: u64,
    pub scope: WeightScope,
    /// Documented per-second request cap for the rare endpoint whose provider
    /// page annotates one (for example Wallet `withdrawHistory`); admission
    /// derives its bucket from this pinned fact instead of a local constant.
    pub requests_per_second: Option<u64>,
    /// Additional documented per-IP minute request cap, independent of UID weight.
    pub requests_per_minute: Option<u64>,
    pub success_weight: Option<u64>,
    pub partial: Option<fn(u16, &Value) -> Option<super::error::PartialOperation>>,
    pub definitive: fn(u16, &Value) -> bool,
    pub validate_time: fn(&BTreeMap<String, Value>, u64) -> Result<(), Error>,
}

impl Operation {
    /// What is known of an attempt that was sent and not answered readably.
    pub(crate) const fn unconfirmed(&self) -> Outcome {
        if self.mutation {
            Outcome::Unknown
        } else {
            Outcome::ReadFailed
        }
    }
}

pub(crate) trait Request: Serialize + Send + Sync {
    type Response: DeserializeOwned + Send + 'static;
    const OP: Operation;
    /// Only explicit provider no-data contracts permit a successful empty body.
    const EMPTY_RESPONSE: bool = false;
    /// Only a documented absence contract maps an empty successful body to null.
    const EMPTY_RESPONSE_NULL: bool = false;
    /// A product-documented unsuccessful envelope, including one carried by HTTP 200.
    fn response_failed(_value: &Value) -> bool {
        false
    }
    /// Standalone builder validation; dispatch supplies its existing snapshot instead.
    fn validate(&self) -> Result<(), Error> {
        let params = parameters(self)?;
        self.validate_with_parameters(&params)
    }
    fn validate_with_parameters(&self, params: &BTreeMap<String, Value>) -> Result<(), Error>;
    fn validate_authority(&self, _now: u64) -> Result<(), Error> {
        Ok(())
    }
    fn validate_authority_with_parameters(
        &self,
        _params: &BTreeMap<String, Value>,
        now: u64,
    ) -> Result<(), Error> {
        self.validate_authority(now)
    }
    fn cost_with_parameters(&self, params: &BTreeMap<String, Value>) -> Result<Cost, Error>;
}

/// A read an exit makes to learn what it must cancel or close.
///
/// Only a product's explicit `_for_exit` method sends one through
/// [`super::HttpClient::execute_exit_read`], which admits it as cancellations
/// and reducing orders are. The ordinary method for the same request never does.
pub(crate) trait ExitRead: Request {}

/// A native account or startup-metadata read selected by an explicit recovery method.
///
/// Implementations form a closed, product-authored set. The ordinary method
/// for the same request retains its ordinary admission class.
pub(crate) trait RecoveryRead: Request {}

/// A closed set of account-event stream lifecycle controls.
///
/// These may mutate a subscription or listen key, but never financial state.
/// Their native mutation evidence and request costs remain unchanged.
pub(crate) trait ReadStreamControl: Request {}

/// A closed set of native position-mode changes explicitly admitted from reserve.
pub(crate) trait PositionModeControl: Request {}

/// Named request parameters, read where they are held.
///
/// A batch member stays in its request's JSON and an order-list leg stays in its list, so
/// validation checks the values that will be sent rather than a copy of them.
pub(crate) trait ParameterView {
    fn get(&self, name: &str) -> Option<&Value>;
    fn iter(&self) -> impl Iterator<Item = (&str, &Value)>;
    fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}
impl<V: Borrow<Value>> ParameterView for BTreeMap<String, V> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.get(name).map(Borrow::borrow)
    }
    fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.iter()
            .map(|(name, value)| (name.as_str(), value.borrow()))
    }
}
impl ParameterView for serde_json::Map<String, Value> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.get(name)
    }
    fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.iter().map(|(name, value)| (name.as_str(), value))
    }
}

/// One request's parameters by name, zeroized on drop.
pub(crate) type Parameters = Zeroized<BTreeMap<String, Value>>;

impl ParameterView for Parameters {
    fn get(&self, name: &str) -> Option<&Value> {
        BTreeMap::get(self, name)
    }
    fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        let parameters: &BTreeMap<String, Value> = self;
        ParameterView::iter(parameters)
    }
}

pub(crate) fn parameters<T: Serialize + ?Sized>(request: &T) -> Result<Parameters, Error> {
    let value = serde_json::to_value(request).map_err(|_| Error::Validation("request encoding"))?;
    let Value::Object(map) = value else {
        return Err(Error::Validation("request must be an object"));
    };
    Ok(zeroized(
        map.into_iter().filter(|(_, v)| !v.is_null()).collect(),
    ))
}

pub(crate) fn order_ids(p: &BTreeMap<String, Value>) -> BTreeMap<String, String> {
    fn collect(path: &str, value: &Value, ids: &mut BTreeMap<String, String>) {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    let path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    collect(&path, value, ids);
                }
            }
            Value::Array(array) => {
                for (index, value) in array.iter().enumerate() {
                    collect(&format!("{path}[{index}]"), value, ids);
                }
            }
            Value::String(id) => {
                let field = path.rsplit('.').next().unwrap_or(path);
                if field.ends_with("ClientOrderId")
                    || field.ends_with("ClientAlgoId")
                    || field == "clientAlgoId"
                    || field.ends_with("ClientStrategyId")
                    || matches!(field, "algoId" | "strategyId" | "issuerRequestId")
                    || field == "withdrawOrderId"
                    || field == "clientId"
                    || field == "clientTranId"
                    || field == "clientOrderId"
                    || field.starts_with("clientOrderIds[")
                    || field == "blockOrderMatchingKey"
                    || field == "quoteId"
                    || field == "orderId"
                    || field.starts_with("orderIds[")
                    || field.starts_with("origClientOrderIdList[")
                {
                    ids.insert(path.to_owned(), id.clone());
                }
            }
            Value::Number(id)
                if path.rsplit('.').next().is_some_and(|field| {
                    matches!(
                        field,
                        "orderId" | "cancelOrderId" | "orderListId" | "algoId" | "strategyId"
                    ) || field.starts_with("orderIds[")
                        || field.starts_with("orderIdList[")
                }) =>
            {
                ids.insert(path.to_owned(), id.to_string());
            }
            _ => (),
        }
    }
    let mut ids = BTreeMap::new();
    for (key, value) in p {
        collect(key, value, &mut ids);
    }
    ids
}

pub(crate) fn text(value: &Value) -> Result<Cow<'_, str>, Error> {
    match value {
        Value::String(s) => Ok(Cow::Borrowed(s)),
        _ => serde_json::to_string(value)
            .map(Cow::Owned)
            .map_err(|_| Error::Validation("parameter encoding")),
    }
}

/// The form encoding of `params`, zeroized on drop.
pub(crate) fn encode(params: &BTreeMap<String, Value>) -> Result<Zeroizing<String>, Error> {
    let pairs = params
        .iter()
        .map(|(name, value)| Ok((name.as_str(), text(value)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    // Room for every byte to be escaped, so the text never moves and leaves a copy behind.
    let capacity = pairs
        .iter()
        .flat_map(|(name, value)| [name.len(), value.len()])
        .fold(0_usize, |total, size| {
            total.saturating_add(size.saturating_mul(3).saturating_add(1))
        });
    let mut query = Zeroizing::new(String::with_capacity(capacity));
    url::form_urlencoded::Serializer::new(&mut *query).extend_pairs(pairs);
    Ok(query)
}

fn exact_decimal(value: &Value) -> Result<rust_decimal::Decimal, Error> {
    super::wire::parse_decimal(value).map_err(|_| Error::Validation("decimal parameter"))
}

pub(crate) fn validate_parameters(
    p: &impl ParameterView,
    required: &[&str],
    enums: &[(&str, &[&str])],
    bounds: &[(&str, i64, i64)],
) -> Result<(), Error> {
    for name in required {
        if !p.contains_key(name) {
            return Err(Error::Validation("required request parameter"));
        }
    }
    for (name, choices) in enums {
        if let Some(value) = p.get(name) {
            let value = text(value)?;
            if !choices.contains(&value.as_ref()) {
                return Err(Error::Validation("request enum"));
            }
        }
    }
    for (name, min, max) in bounds {
        if let Some(value) = p.get(name) {
            let value = text(value)?
                .parse::<i64>()
                .map_err(|_| Error::Validation("integer parameter"))?;
            if value < *min || value > *max {
                return Err(Error::Validation("integer range"));
            }
        }
    }
    if let Some(value) = p.get("recvWindow") {
        let n = exact_decimal(value).map_err(|_| Error::Validation("recvWindow"))?;
        if n <= rust_decimal::Decimal::ZERO
            || n > rust_decimal::Decimal::new(60_000, 0)
            || n.scale() > 3
        {
            return Err(Error::Validation("recvWindow"));
        }
    }
    for name in [
        "quantity",
        "price",
        "triggerPrice",
        "stopPrice",
        "activationPrice",
        "activatePrice",
        "callbackRate",
        "fromAmount",
        "toAmount",
        "amount",
    ] {
        if let Some(value) = p.get(name) {
            let value = exact_decimal(value)?;
            // Price filters belong to the venue; no fixed sign floor is inferred.
            // https://github.com/binance/binance-spot-api-docs/blob/master/filters.md#price_filter
            if !matches!(
                name,
                "price" | "triggerPrice" | "stopPrice" | "activationPrice" | "activatePrice"
            ) && value <= rust_decimal::Decimal::ZERO
            {
                return Err(Error::Validation("positive financial magnitude"));
            }
        }
    }
    Ok(())
}

/// Refuse a list of more members than its page allows in one request.
pub(crate) fn validate_list(
    p: &impl ParameterView,
    name: &str,
    longest: usize,
) -> Result<(), Error> {
    let Some(value) = p.get(name) else {
        return Ok(());
    };
    let members = value
        .as_array()
        .ok_or(Error::Validation("request list parameter"))?;
    if members.len() > longest {
        return Err(Error::Validation("documented request list maximum"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::zeroized::assert_zeroized_on_drop;
    use zeroize::Zeroize as _;

    #[test]
    fn request_parameters_are_cleared_on_drop() -> Result<(), Error> {
        let key = crate::SensitiveString::new("synthetic-listen-key");
        let mut params = parameters(&BTreeMap::from([("listenKey", key)]))?;
        assert_eq!(params["listenKey"], "synthetic-listen-key");
        assert_zeroized_on_drop(&params);
        params.zeroize();
        assert_eq!(params["listenKey"], "");
        Ok(())
    }

    /// A reallocation would leave an uncleared copy behind.
    #[test]
    fn encoded_parameters_are_written_without_moving() -> Result<(), Error> {
        for (key, sent) in [
            ("synthetic-Key_0", "synthetic-Key_0"),
            ("&&&&&&&&", "%26%26%26%26%26%26%26%26"),
        ] {
            let params = BTreeMap::from([
                ("count".to_owned(), serde_json::json!(7)),
                ("listenKey".to_owned(), serde_json::json!(key)),
            ]);
            let query = encode(&params)?;
            assert_eq!(query.as_str(), format!("count=7&listenKey={sent}"));
            let written = "count".len() + "7".len() + "listenKey".len() + key.len();
            assert_eq!(query.capacity(), 3 * written + 4);
        }
        Ok(())
    }

    #[test]
    fn precision_overflow_financial_strings_are_refused_without_rounding() {
        for name in [
            "price",
            "triggerPrice",
            "stopPrice",
            "activationPrice",
            "activatePrice",
            "quantity",
            "amount",
            "fromAmount",
            "toAmount",
            "callbackRate",
        ] {
            for value in [
                "0.00000000000000000000000000001",
                "1.00000000000000000000000000001",
                "-1.00000000000000000000000000001",
                "1e-29",
                "1.00000000000000000000000000001e0",
            ] {
                let parameters = BTreeMap::from([(name.into(), serde_json::json!(value))]);
                assert!(
                    validate_parameters(&parameters, &[], &[], &[]).is_err(),
                    "{name}={value}"
                );
                assert_eq!(parameters[name], serde_json::json!(value));
            }
        }
    }

    #[test]
    fn representable_scientific_prices_preserve_original_parameter_evidence() {
        for value in ["0e0", "-1.25e0", "1e-28", "1.25e3"] {
            let parameters = BTreeMap::from([("price".into(), serde_json::json!(value))]);
            assert!(validate_parameters(&parameters, &[], &[], &[]).is_ok());
            assert_eq!(parameters["price"], serde_json::json!(value));
        }
    }

    #[test]
    fn decimal_prices_have_no_invented_floor_but_magnitudes_stay_positive() {
        for name in [
            "price",
            "triggerPrice",
            "stopPrice",
            "activationPrice",
            "activatePrice",
        ] {
            for value in ["0", "-1.25"] {
                let p = BTreeMap::from([(name.into(), serde_json::json!(value))]);
                assert!(
                    validate_parameters(&p, &[], &[], &[]).is_ok(),
                    "{name}={value}"
                );
            }
            for value in ["NaN", "", "private-invalid"] {
                let p = BTreeMap::from([(name.into(), serde_json::json!(value))]);
                assert!(validate_parameters(&p, &[], &[], &[]).is_err());
            }
        }
        for name in [
            "quantity",
            "amount",
            "fromAmount",
            "toAmount",
            "callbackRate",
        ] {
            for value in ["0", "-1.25"] {
                let p = BTreeMap::from([(name.into(), serde_json::json!(value))]);
                assert!(validate_parameters(&p, &[], &[], &[]).is_err());
            }
        }
    }

    #[test]
    fn reconciliation_ids_include_nested_orders_and_cancellation_lists() {
        let p = BTreeMap::from([
            (
                "batchOrders".into(),
                serde_json::json!([{ "newClientOrderId":"a" }, { "origClientOrderId":"b" }]),
            ),
            (
                "origClientOrderIdList".into(),
                serde_json::json!(["c", "d"]),
            ),
            ("apiKey".into(), serde_json::json!("synthetic-secret")),
        ]);
        assert_eq!(
            order_ids(&p),
            BTreeMap::from([
                ("batchOrders[0].newClientOrderId".into(), "a".into()),
                ("batchOrders[1].origClientOrderId".into(), "b".into()),
                ("origClientOrderIdList[0]".into(), "c".into()),
                ("origClientOrderIdList[1]".into(), "d".into()),
            ])
        );
    }

    #[test]
    fn options_reconciliation_preserves_native_client_ids_and_cancel_lists() {
        let p = BTreeMap::from([
            ("clientOrderId".into(), serde_json::json!("options-caller")),
            (
                "clientOrderIds".into(),
                serde_json::json!(["first", "second"]),
            ),
            (
                "blockOrderMatchingKey".into(),
                serde_json::json!("matching-key"),
            ),
            (
                "orderIds".into(),
                serde_json::json!([9_007_199_254_740_993_i64, "0007"]),
            ),
        ]);
        assert_eq!(
            order_ids(&p),
            BTreeMap::from([
                ("clientOrderId".into(), "options-caller".into()),
                ("clientOrderIds[0]".into(), "first".into()),
                ("clientOrderIds[1]".into(), "second".into()),
                ("blockOrderMatchingKey".into(), "matching-key".into()),
                ("orderIds[0]".into(), "9007199254740993".into()),
                ("orderIds[1]".into(), "0007".into()),
            ])
        );
    }
}
