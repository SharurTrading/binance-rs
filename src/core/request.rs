// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{
    Cost, Credentials, Error, Outcome,
    zeroized::{Zeroized, append, written, zeroized},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    borrow::{Borrow, Cow},
    collections::BTreeMap,
    io::{self, Write},
};
use url::form_urlencoded::byte_serialize;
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
    /// What a successful reply costs, from the weight charged for the request and the reply's
    /// result; `None` where that is the weight charged.
    pub success_weight: Option<fn(u64, &Value) -> u64>,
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

/// Write the text [`text`] gives for `value`, without a copy of it in between.
fn write_text(out: &mut dyn Write, value: &Value) -> io::Result<()> {
    match value {
        Value::String(text) => out.write_all(text.as_bytes()),
        _ => Ok(serde_json::to_writer(out, value)?),
    }
}

/// Writes each byte as the value of an HTTP form field holds it.
struct FormEncoded<'a>(&'a mut dyn Write);
impl Write for FormEncoded<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for piece in byte_serialize(bytes) {
            self.0.write_all(piece.as_bytes())?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Write `params` in order as `name=value`, joined by `&`.
fn write_pairs(
    out: &mut dyn Write,
    params: &BTreeMap<String, Value>,
    write_value: fn(&mut dyn Write, &Value) -> io::Result<()>,
) -> Result<(), Error> {
    for (index, (name, value)) in params.iter().enumerate() {
        let separator: &[u8] = if index == 0 { b"" } else { b"&" };
        out.write_all(separator)
            .and_then(|()| out.write_all(name.as_bytes()))
            .and_then(|()| out.write_all(b"="))
            .and_then(|()| write_value(out, value))
            .map_err(|_| Error::Validation("parameter encoding"))?;
    }
    Ok(())
}

const SIGNATURE: &[u8] = b"&signature=";

/// Room for the signature of a 4096-bit RSA key, which is 684 characters of Base64, with every
/// one escaped. HMAC and Ed25519 signatures are shorter.
const SIGNATURE_ROOM: usize = SIGNATURE.len() + 3 * 684;

/// The form encoding of `params`, zeroized on drop.
pub(crate) fn encode(params: &BTreeMap<String, Value>) -> Result<Zeroizing<Vec<u8>>, Error> {
    encode_with_room(params, 0)
}

/// The form encoding of `params` followed by its signature, zeroized on drop.
///
/// The signer sees the same buffer that is sent, and room for the signature is reserved before
/// anything is written to it, so a signature that fits leaves no second copy.
pub(crate) fn encode_signed(
    params: &BTreeMap<String, Value>,
    credentials: &Credentials,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut query = encode_with_room(params, SIGNATURE_ROOM)?;
    let signature = credentials.sign(&query)?;
    drop(append_signature(&mut query, &signature)?);
    Ok(query)
}

fn encode_with_room(
    params: &BTreeMap<String, Value>,
    spare: usize,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    written(spare, |out| {
        write_pairs(out, params, |out, value| {
            write_text(&mut FormEncoded(out), value)
        })
    })
}

/// Put `signature` last in the form encoding it signs, which always holds a timestamp.
///
/// Returns the buffer that a signature longer than the room left for it made the text outgrow.
fn append_signature(
    query: &mut Zeroizing<Vec<u8>>,
    signature: &str,
) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
    let field = written(0, |out| {
        out.write_all(SIGNATURE)?;
        FormEncoded(out).write_all(signature.as_bytes())
    })
    .map_err(|_: io::Error| Error::Signing)?;
    Ok(append(query, &field))
}

/// The text a WebSocket API request signs, zeroized on drop: its parameters sorted by name,
/// without form encoding.
pub(crate) fn signing_payload(
    params: &BTreeMap<String, Value>,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    written(0, |out| write_pairs(out, params, write_text))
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
    use crate::core::{Signer, zeroized::assert_zeroized_on_drop};
    use std::sync::{
        Arc,
        atomic::{AtomicPtr, Ordering},
    };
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
            assert_eq!(*query, format!("count=7&listenKey={sent}").into_bytes());
            assert_zeroized_on_drop(&query);
            assert_eq!(query.capacity(), query.len());
        }
        Ok(())
    }

    #[test]
    fn a_form_is_what_the_url_standard_serializer_writes() -> Result<(), Error> {
        let every_character: String = (0..=u8::MAX).map(char::from).collect();
        let params = BTreeMap::from([
            (
                "batchOrders".to_owned(),
                serde_json::json!([{"price": "1.50", "symbol": "\u{20ac}"}]),
            ),
            ("flag".to_owned(), serde_json::json!(true)),
            ("text".to_owned(), serde_json::json!(every_character)),
        ]);
        let expected = url::form_urlencoded::Serializer::new(String::new())
            .append_pair(
                "batchOrders",
                "[{\"price\":\"1.50\",\"symbol\":\"\u{20ac}\"}]",
            )
            .append_pair("flag", "true")
            .append_pair("text", &every_character)
            .append_pair("signature", "a+/=")
            .finish();
        let (query, _) = signed(&params, "a+/=")?;
        assert_eq!(*query, expected.into_bytes());
        Ok(())
    }

    /// Returns `signature`, and records where the text it was asked to sign is held.
    struct Recorder {
        signature: String,
        address: AtomicPtr<u8>,
    }
    impl Signer for Recorder {
        fn sign(&self, payload: &[u8]) -> Result<String, Error> {
            self.address
                .store(payload.as_ptr().cast_mut(), Ordering::Relaxed);
            Ok(self.signature.clone())
        }
    }

    /// The signed form of `params`, and the address at which its text was signed.
    fn signed(
        params: &BTreeMap<String, Value>,
        signature: &str,
    ) -> Result<(Zeroizing<Vec<u8>>, *const u8), Error> {
        let signer = Arc::new(Recorder {
            signature: signature.to_owned(),
            address: AtomicPtr::default(),
        });
        let credentials = Credentials::external("synthetic", Arc::<Recorder>::clone(&signer))?;
        let query = encode_signed(params, &credentials)?;
        Ok((query, signer.address.load(Ordering::Relaxed).cast_const()))
    }

    /// An HMAC, Ed25519 or 4096-bit RSA signature fits in the room left for it, so the text that
    /// was signed is sent from where it is.
    #[test]
    fn a_signed_form_is_written_without_moving() -> Result<(), Error> {
        let params = BTreeMap::from([("apiKey".to_owned(), serde_json::json!("synthetic"))]);
        for signature in ["0".repeat(64), "+".repeat(88), "+".repeat(684)] {
            let (query, address) = signed(&params, &signature)?;
            assert_eq!(query.as_ptr(), address);
            assert_eq!(query.capacity(), "apiKey=synthetic".len() + SIGNATURE_ROOM);
            assert_zeroized_on_drop(&query);
            assert!(query.starts_with(b"apiKey=synthetic&signature="));
        }
        Ok(())
    }

    /// A longer signature moves the text, and its old buffer comes back to be cleared.
    #[test]
    fn a_signature_that_does_not_fit_hands_over_the_buffer_it_leaves() -> Result<(), Error> {
        let params = BTreeMap::from([("apiKey".to_owned(), serde_json::json!("synthetic"))]);
        let signature = "+".repeat(685);
        let mut query = encode_with_room(&params, SIGNATURE_ROOM)?;
        let (address, unsigned) = (query.as_ptr(), query.clone());
        let outgrown = append_signature(&mut query, &signature)?
            .ok_or(Error::Validation("the signature fitted"))?;
        assert_zeroized_on_drop(&outgrown);
        assert_eq!((outgrown.as_ptr(), &outgrown), (address, &unsigned));
        let (query, address) = signed(&params, &signature)?;
        assert_ne!(query.as_ptr(), address);
        assert!(query.starts_with(b"apiKey=synthetic&signature=%2B"));
        assert!(query.ends_with(b"%2B"));
        Ok(())
    }

    #[test]
    fn a_signing_payload_is_written_without_moving() -> Result<(), Error> {
        let params = BTreeMap::from([
            ("apiKey".to_owned(), serde_json::json!("synthetic&key")),
            ("recvWindow".to_owned(), serde_json::json!(5_000)),
            (
                "timestamp".to_owned(),
                serde_json::json!(1_790_471_000_123_456_u64),
            ),
        ]);
        let payload = signing_payload(&params)?;
        assert_eq!(
            *payload,
            b"apiKey=synthetic&key&recvWindow=5000&timestamp=1790471000123456"
        );
        assert_zeroized_on_drop(&payload);
        assert_eq!(payload.capacity(), payload.len());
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
