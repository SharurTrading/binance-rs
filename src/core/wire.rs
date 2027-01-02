// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Product-neutral exact JSON values and retained future evidence.

use crate::{
    Asset, Decimal, SensitiveString, StatedIdentity, Symbol,
    core::{
        decode::whole_part,
        identity::SYMBOL,
        zeroized::{Zeroized, zeroized},
    },
};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::borrow::Cow;

pub(crate) fn parse_decimal(value: &Value) -> Result<Decimal, &'static str> {
    let text = match value {
        Value::String(value) => Cow::Borrowed(value.as_str()),
        Value::Number(value) => Cow::Owned(value.to_string()),
        _ => return Err("decimal must be a string or exact JSON number"),
    };
    parse_decimal_text(&text)
}

/// Read a number with every digit of its text, which may have an exponent, or refuse it.
pub(crate) fn parse_decimal_text(text: &str) -> Result<Decimal, &'static str> {
    Decimal::from_str_exact(text)
        .or_else(|_| {
            let (base, _) = text
                .split_once(['e', 'E'])
                .ok_or(rust_decimal::Error::ErrorString(
                    "scientific exponent missing".into(),
                ))?;
            Decimal::from_str_exact(base)?;
            Decimal::from_scientific(text)
        })
        .map_err(|_| "invalid or unrepresentable decimal")
}

/// Refuse a value, saying only what its type expected: never the value itself.
pub(crate) fn refused<E: serde::de::Error>(expected: &'static str) -> E {
    E::invalid_value(serde::de::Unexpected::Other("wire value"), &expected)
}

/// What [`IntegerIdentity`] expects, for refusals.
pub(crate) const INTEGER_IDENTITY: &str = "an integer or decimal text identity";

/// An integer identity as the venue sent it: a JSON integer, or text with its spelling.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum IntegerIdentity {
    Number(i64),
    Text(String),
}
// Not derived: serde refuses untagged data without saying what was expected.
impl<'de> Deserialize<'de> for IntegerIdentity {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::Number(value) => value.as_i64().map(Self::Number),
            Value::String(value) => Some(Self::Text(value)),
            _ => None,
        }
        .ok_or_else(|| refused(INTEGER_IDENTITY))
    }
}

/// One amount of a row or a map, decoded in place so that a refusal names its place.
#[derive(Deserialize)]
pub(crate) struct Amount(#[serde(deserialize_with = "decimal")] pub(crate) Decimal);

/// A book level's price and quantity, decoded in place so that a refusal names the column.
#[derive(Deserialize)]
#[serde(expecting = "a price and quantity pair")]
pub(crate) struct PriceRow(
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
);

/// A candlestick's documented twelve columns, decoded in place so that a refusal names the
/// column. Each product says what its volumes count.
#[derive(Deserialize)]
#[serde(expecting = "twelve kline columns")]
pub(crate) struct KlineRow(
    pub(crate) i64,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    pub(crate) i64,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    pub(crate) i64,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    #[serde(deserialize_with = "decimal")] pub(crate) Decimal,
    pub(crate) Value,
);

pub(crate) fn decimal<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
    parse_decimal(&Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

pub(crate) fn decimal_option<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
    Option::<Value>::deserialize(d)?
        .map(|v| parse_decimal(&v).map_err(serde::de::Error::custom))
        .transpose()
}

// Only fields with an explicitly documented unavailable sentinel use this parser.
pub(crate) fn decimal_option_empty<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Decimal>, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(value) => parse_decimal(&value)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// The text that some pages print for a value the reply does not have. Only a field whose own page
/// prints it may read it as absent: `NULL` is a possible asset, and so is any other spelling.
const PRINTED_NULL: &str = "null";

pub(crate) fn decimal_option_null_string<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Decimal>, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None => Ok(None),
        Some(Value::String(value)) if value == PRINTED_NULL => Ok(None),
        Some(value) => parse_decimal(&value)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

// Required COIN-M mark-stream funding evidence uses only the documented empty
// string for delivery contracts. Missing fields and JSON null are malformed.
pub(crate) fn decimal_empty<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
    match Value::deserialize(d)? {
        Value::String(value) if value.is_empty() => Ok(None),
        value => parse_decimal(&value)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// Unknown future payloads are retained, with redacted Debug output. One can name a listen
/// key, so its text is zeroized on drop.
///
/// `serde_json` reserves the member name `$serde_json::private::Number`. An object whose only
/// member has that name and holds a number as text is kept as that number.
#[derive(Clone, PartialEq, Eq)]
pub struct UnknownMessage(Zeroized<Value>);
impl UnknownMessage {
    /// Explicit provider payload access; do not log sensitive account data.
    #[must_use]
    pub fn as_value(&self) -> &Value {
        &self.0
    }
    /// Keep `value` in the zeroizing storage it already has.
    pub(crate) fn kept(value: Zeroized<Value>) -> Self {
        Self(value)
    }
}
impl std::fmt::Debug for UnknownMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnknownMessage([REDACTED])")
    }
}
impl From<Value> for UnknownMessage {
    fn from(v: Value) -> Self {
        Self(zeroized(v))
    }
}
impl serde::Serialize for UnknownMessage {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.as_value().serialize(s)
    }
}
impl<'de> Deserialize<'de> for UnknownMessage {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        whole_part(d).map(Self)
    }
}

pub(crate) fn identity_string_option<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    Option::<Value>::deserialize(d)?
        .map(|v| match v {
            Value::String(s) => Ok(s),
            Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
            _ => Err(serde::de::Error::custom(
                "integer identity or string required",
            )),
        })
        .transpose()
}

// For a field the documentation shows as a JSON number and a venue environment
// sends as a string; both encodings that overflow name the same refusal.
pub(crate) fn integer_value(value: Value) -> Result<i64, &'static str> {
    match value {
        Value::Number(value) => value.as_i64().ok_or("integer outside signed 64-bit range"),
        Value::String(value) => match value.parse::<i64>() {
            Ok(parsed) => Ok(parsed),
            Err(error) => match error.kind() {
                std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => {
                    Err("integer outside signed 64-bit range")
                }
                _ => Err("integer or integer string required"),
            },
        },
        _ => Err("integer or integer string required"),
    }
}

pub(crate) fn integer_option<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Option::<Value>::deserialize(d)?
        .map(|v| integer_value(v).map_err(serde::de::Error::custom))
        .transpose()
}

/// Only a field whose page prints the text "null" for an absent integer uses this parser.
pub(crate) fn integer_option_null_string<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<i64>, D::Error> {
    Option::<Value>::deserialize(d)?
        .filter(|value| value != PRINTED_NULL)
        .map(|value| integer_value(value).map_err(serde::de::Error::custom))
        .transpose()
}

/// Only a field whose page prints the text "null" for no asset uses this parser.
pub(crate) fn asset_option_null_string<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<StatedIdentity<Asset>>, D::Error> {
    let stated = Option::<StatedIdentity<Asset>>::deserialize(d)?;
    Ok(stated.filter(|stated| stated.named().map(Asset::as_str) != Some(PRINTED_NULL)))
}

/// Only a field whose page prints the text "null" for no link uses this parser.
pub(crate) fn sensitive_option_null_string<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<SensitiveString>, D::Error> {
    let stated = Option::<SensitiveString>::deserialize(d)?;
    Ok(stated.filter(|stated| stated.as_str() != PRINTED_NULL))
}

/// Only a yes-or-no field that its page declares as text, and prints as the text "null", uses this
/// parser. What text says yes is not documented, so any text is kept, and a boolean as its text.
pub(crate) fn flag_text_option_null_string<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text).filter(|text| text != PRINTED_NULL)),
        Some(Value::Bool(flag)) => Ok(Some(flag.to_string())),
        Some(_) => Err(refused("text or a boolean")),
    }
}

pub(crate) fn integer<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    integer_value(Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

pub(crate) fn symbol_option_empty<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Symbol>, D::Error> {
    Option::<String>::deserialize(d)?
        .filter(|s| !s.is_empty())
        .map(|s| Symbol::new(s).map_err(|_| refused(SYMBOL)))
        .transpose()
}

/// Only a field whose page shows an empty value for an absent identity uses this parser.
pub(crate) fn stated_option_empty<'de, D, T>(d: D) -> Result<Option<StatedIdentity<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let stated = Option::<StatedIdentity<T>>::deserialize(d)?;
    Ok(stated.filter(|stated| {
        !matches!(stated, StatedIdentity::Unreadable(value) if value.as_value().as_str() == Some(""))
    }))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "synthetic wire fixtures must decode for assertions"
)]
mod tests {
    use super::*;
    use crate::core::exact::{DIGITS, Exact};

    #[test]
    fn an_unknown_payload_is_kept_as_received_and_zeroized_on_drop() {
        use zeroize::Zeroize as _;
        let text = r#"{"amount":1.50,"e":"futureEvent","listenKey":"synthetic-listen-key"}"#;
        let mut message: UnknownMessage = serde_json::from_str(text).unwrap();
        assert_eq!(serde_json::to_string(&message).unwrap(), text);
        assert_eq!(message, UnknownMessage::from(message.as_value().clone()));
        crate::core::zeroized::assert_zeroized_on_drop(&message.0);
        message.0.zeroize();
        assert_eq!(message.as_value()["listenKey"], "");
    }

    #[derive(Debug, Deserialize)]
    struct Order {
        #[serde(rename = "orderId")]
        order_id: i64,
        #[serde(flatten)]
        extra: UnknownMessage,
    }

    fn order(reply: &Value) -> Order {
        Order::deserialize(Exact(reply)).unwrap()
    }

    #[test]
    fn a_member_named_like_a_number_costs_no_other_unmodelled_field() {
        for reserved in [
            serde_json::json!("7"),
            serde_json::json!("text"),
            serde_json::json!(7),
            serde_json::json!({"deep": [1.5]}),
        ] {
            let extra = serde_json::json!({DIGITS: reserved, "futureField": {"a": [1, null]}});
            let mut reply = extra.clone();
            reply["orderId"] = 7.into();
            let order = order(&reply);
            assert_eq!(order.order_id, 7);
            assert_eq!(*order.extra.as_value(), extra);
            // A part that is kept whole is no different, at any depth.
            let rows = serde_json::json!([extra, [extra]]);
            let kept = UnknownMessage::deserialize(&rows).unwrap();
            assert_eq!(*kept.as_value(), rows);
        }
        // Alone, it is kept unless it holds a number as text.
        let order = order(&serde_json::json!({"orderId": 7, DIGITS: 7}));
        assert_eq!(*order.extra.as_value(), serde_json::json!({DIGITS: 7}));
    }

    #[test]
    fn the_reserved_member_alone_with_a_number_as_text_is_read_as_that_number() {
        let order = order(&serde_json::json!({"orderId": 7, DIGITS: "1.10"}));
        assert_eq!(order.order_id, 7);
        assert_eq!(order.extra.as_value().to_string(), "1.10");
        // The text of a message is read by `serde_json`, which looks at the first member only.
        let text = |members: &str| serde_json::from_str::<Value>(&format!("{{{members}}}"));
        assert!(text(&format!(r#""{DIGITS}":"7","orderId":7"#)).is_err());
        assert!(text(&format!(r#""orderId":7,"{DIGITS}":"7""#)).is_ok());
        let nested = text(&format!(r#""future":{{"{DIGITS}":"7"}}"#)).unwrap();
        assert_eq!(nested, serde_json::json!({"future": 7}));
    }

    #[derive(Debug, Deserialize)]
    struct Ordinary {
        #[serde(default, deserialize_with = "decimal_option")]
        amount: Option<Decimal>,
    }
    #[derive(Debug, Deserialize)]
    struct EmptySentinel {
        #[serde(default, deserialize_with = "decimal_option_empty")]
        amount: Option<Decimal>,
    }
    #[derive(Debug, Deserialize)]
    struct NullSentinel {
        #[serde(default, deserialize_with = "decimal_option_null_string")]
        amount: Option<Decimal>,
    }
    #[derive(Debug, Deserialize)]
    struct RequiredEmptySentinel {
        #[serde(deserialize_with = "decimal_empty")]
        amount: Option<Decimal>,
    }
    #[derive(Debug, Deserialize)]
    struct RequiredInteger {
        #[serde(deserialize_with = "integer")]
        amount: i64,
    }
    #[derive(Debug, Deserialize)]
    struct OptionalInteger {
        #[serde(default, deserialize_with = "integer_option")]
        amount: Option<i64>,
    }
    #[derive(Debug, Deserialize)]
    struct NullSentinelInteger {
        #[serde(default, deserialize_with = "integer_option_null_string")]
        amount: Option<i64>,
    }

    #[test]
    fn exact_decimal_rejects_unrepresentable_values_without_rounding() {
        let exact = "0.0000000000000000000000000001";
        let from_string = parse_decimal(&Value::String(exact.into())).unwrap();
        let from_number = parse_decimal(&serde_json::from_str::<Value>(exact).unwrap()).unwrap();
        assert_eq!(from_string, from_number);
        assert_eq!(from_string.to_string(), exact);
        assert!(parse_decimal(&Value::String("0.00000000000000000000000000001".into())).is_err());
        assert!(parse_decimal(&Value::String("1.00000000000000000000000000001e1".into())).is_err());
        assert_eq!(
            parse_decimal(&Value::String("1e-28".into())).unwrap(),
            from_string
        );
        assert!(parse_decimal(&Value::Bool(false)).is_err());
    }

    #[test]
    fn unavailable_sentinels_remain_field_specific() {
        for text in ["{}", r#"{"amount":null}"#] {
            assert_eq!(serde_json::from_str::<Ordinary>(text).unwrap().amount, None);
            assert_eq!(
                serde_json::from_str::<EmptySentinel>(text).unwrap().amount,
                None
            );
            assert_eq!(
                serde_json::from_str::<NullSentinel>(text).unwrap().amount,
                None
            );
        }
        assert_eq!(
            serde_json::from_str::<EmptySentinel>(r#"{"amount":""}"#)
                .unwrap()
                .amount,
            None
        );
        assert_eq!(
            serde_json::from_str::<NullSentinel>(r#"{"amount":"null"}"#)
                .unwrap()
                .amount,
            None
        );
        assert_eq!(
            serde_json::from_str::<RequiredEmptySentinel>(r#"{"amount":""}"#)
                .unwrap()
                .amount,
            None
        );
        for text in [r#"{"amount":""}"#, r#"{"amount":"null"}"#] {
            assert!(serde_json::from_str::<Ordinary>(text).is_err());
        }
        assert!(serde_json::from_str::<NullSentinel>(r#"{"amount":""}"#).is_err());
        assert!(serde_json::from_str::<EmptySentinel>(r#"{"amount":"null"}"#).is_err());
        assert!(serde_json::from_str::<RequiredEmptySentinel>("{}").is_err());
        assert!(serde_json::from_str::<RequiredEmptySentinel>(r#"{"amount":null}"#).is_err());
    }

    #[test]
    fn an_integer_printed_as_the_text_null_is_absent_only_where_a_page_prints_it() {
        let read = |text| serde_json::from_str::<NullSentinelInteger>(text).map(|row| row.amount);
        for text in ["{}", r#"{"amount":null}"#, r#"{"amount":"null"}"#] {
            assert_eq!(read(text).unwrap(), None, "{text}");
        }
        for text in [r#"{"amount":3}"#, r#"{"amount":"3"}"#] {
            assert_eq!(read(text).unwrap(), Some(3), "{text}");
        }
        for text in [
            r#"{"amount":""}"#,
            r#"{"amount":"NULL"}"#,
            r#"{"amount":"garbage"}"#,
            r#"{"amount":1.5}"#,
            r#"{"amount":true}"#,
            r#"{"amount":["null"]}"#,
        ] {
            assert!(read(text).is_err(), "{text}");
        }
        assert!(serde_json::from_str::<OptionalInteger>(r#"{"amount":"null"}"#).is_err());
        assert!(serde_json::from_str::<RequiredInteger>(r#"{"amount":"null"}"#).is_err());
    }

    #[test]
    fn required_integer_accepts_json_number_and_integer_string() {
        for (text, expected) in [
            (r#"{"amount":1736996475556}"#, 1_736_996_475_556),
            (r#"{"amount":"1736996475556"}"#, 1_736_996_475_556),
            (r#"{"amount":-9223372036854775808}"#, i64::MIN),
            (r#"{"amount":"-9223372036854775808"}"#, i64::MIN),
        ] {
            assert_eq!(
                serde_json::from_str::<RequiredInteger>(text)
                    .unwrap()
                    .amount,
                expected
            );
        }
    }

    #[test]
    fn required_integer_refuses_non_integer_evidence() {
        for text in [
            r#"{"amount":"not-a-time"}"#,
            r#"{"amount":"1.5"}"#,
            r#"{"amount":1.5}"#,
            r#"{"amount":true}"#,
            r#"{"amount":null}"#,
            r#"{"amount":9223372036854775808}"#,
            r#"{"amount":""}"#,
        ] {
            assert!(
                serde_json::from_str::<RequiredInteger>(text).is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn overflowing_strings_report_the_range_sentence_on_both_parsers() {
        for text in [
            r#"{"amount":"9223372036854775808"}"#,
            r#"{"amount":"-9223372036854775809"}"#,
        ] {
            let required = serde_json::from_str::<RequiredInteger>(text)
                .unwrap_err()
                .to_string();
            assert!(
                required.contains("integer outside signed 64-bit range"),
                "required parser: {required}"
            );
            let optional = serde_json::from_str::<OptionalInteger>(text)
                .unwrap_err()
                .to_string();
            assert!(
                optional.contains("integer outside signed 64-bit range"),
                "optional parser: {optional}"
            );
        }
    }

    #[test]
    fn integer_strings_keep_i64_from_str_semantics_on_both_parsers() {
        for (text, expected) in [
            (r#"{"amount":"+5"}"#, Some(5)),
            (r#"{"amount":"007"}"#, Some(7)),
        ] {
            assert_eq!(
                serde_json::from_str::<RequiredInteger>(text)
                    .unwrap()
                    .amount,
                expected.unwrap()
            );
            assert_eq!(
                serde_json::from_str::<OptionalInteger>(text)
                    .unwrap()
                    .amount,
                expected
            );
        }
        for text in [
            r#"{"amount":" 5"}"#,
            r#"{"amount":1.0}"#,
            r#"{"amount":[]}"#,
        ] {
            assert!(
                serde_json::from_str::<RequiredInteger>(text).is_err(),
                "required parser: {text}"
            );
            assert!(
                serde_json::from_str::<OptionalInteger>(text).is_err(),
                "optional parser: {text}"
            );
        }
    }
}
