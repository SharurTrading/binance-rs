// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Decoding JSON into a model without losing what the model does not name.
//!
//! serde reads the fields that no model names, and the whole of an untagged type, into a
//! buffer. An integer that needs more than 64 and at most 128 bits comes out of a
//! [`serde_json::Value`] as a 128-bit integer, which the buffer refuses, and with it the event
//! or reply around the field. A number that no native type holds exactly, such as a wider
//! integer, comes as its digits instead, and the buffer keeps those. [`Exact`] makes an
//! integer of more than 64 bits come as its digits too.

use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::fmt;

/// JSON that a model can keep whole.
///
/// It wraps the deserializer of a [`serde_json::Value`]. While that is decoded, it also wraps
/// each part of the value and each visitor that is given one.
pub(crate) struct Exact<T>(pub(crate) T);

impl<T> Exact<T> {
    /// Hand over an integer as its digits.
    ///
    /// They come as an optional value: `serde_json` notes digits as a map, which a model that
    /// reads the buffer would take for an object without any of its fields.
    fn digits<'de, E: Error>(self, integer: &impl ToString) -> Result<T::Value, E>
    where
        T: Visitor<'de>,
    {
        let digits = integer.to_string();
        // With the `arbitrary_precision` feature, which this crate enables, the parser of JSON
        // text hands over an integer of more than 64 bits in that notation.
        self.0
            .visit_some(&mut serde_json::Deserializer::from_reader(
                digits.as_bytes(),
            ))
            .map_err(E::custom)
    }
}

/// Deserialize with the parts wrapped, or without where there are none to wrap.
macro_rules! forward_deserialize {
    ($wrap:expr; $($method:ident($($arg:ident: $ty:ty),*))+) => {$(
        fn $method<V: Visitor<'de>>(self, $($arg: $ty,)* visitor: V) -> Result<V::Value, D::Error> {
            self.0.$method($($arg,)* $wrap(visitor))
        }
    )+};
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Exact<D> {
    type Error = D::Error;

    forward_deserialize! { Exact;
        deserialize_any()
        deserialize_option()
        deserialize_newtype_struct(name: &'static str)
        deserialize_seq()
        deserialize_tuple(len: usize)
        deserialize_tuple_struct(name: &'static str, len: usize)
        deserialize_map()
        deserialize_struct(name: &'static str, fields: &'static [&'static str])
    }
    // No wire model is a tagged enum that holds data.
    forward_deserialize! { std::convert::identity;
        deserialize_bool()
        deserialize_i8()
        deserialize_i16()
        deserialize_i32()
        deserialize_i64()
        deserialize_i128()
        deserialize_u8()
        deserialize_u16()
        deserialize_u32()
        deserialize_u64()
        deserialize_u128()
        deserialize_f32()
        deserialize_f64()
        deserialize_char()
        deserialize_str()
        deserialize_string()
        deserialize_bytes()
        deserialize_byte_buf()
        deserialize_unit()
        deserialize_unit_struct(name: &'static str)
        deserialize_enum(name: &'static str, variants: &'static [&'static str])
        deserialize_identifier()
        deserialize_ignored_any()
    }
    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

macro_rules! forward_visit {
    ($($method:ident($($value:ident: $ty:ty)?))+) => {$(
        fn $method<E: Error>(self, $($value: $ty)?) -> Result<V::Value, E> {
            self.0.$method($($value)?)
        }
    )+};
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Exact<V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.expecting(formatter)
    }

    fn visit_i128<E: Error>(self, value: i128) -> Result<V::Value, E> {
        self.digits(&value)
    }
    fn visit_u128<E: Error>(self, value: u128) -> Result<V::Value, E> {
        self.digits(&value)
    }

    forward_visit! {
        visit_bool(value: bool)
        visit_i8(value: i8)
        visit_i16(value: i16)
        visit_i32(value: i32)
        visit_i64(value: i64)
        visit_u8(value: u8)
        visit_u16(value: u16)
        visit_u32(value: u32)
        visit_u64(value: u64)
        visit_f32(value: f32)
        visit_f64(value: f64)
        visit_char(value: char)
        visit_str(value: &str)
        visit_borrowed_str(value: &'de str)
        visit_string(value: String)
        visit_bytes(value: &[u8])
        visit_borrowed_bytes(value: &'de [u8])
        visit_byte_buf(value: Vec<u8>)
        visit_none()
        visit_unit()
    }

    fn visit_some<D: Deserializer<'de>>(self, value: D) -> Result<V::Value, D::Error> {
        self.0.visit_some(Exact(value))
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, value: D) -> Result<V::Value, D::Error> {
        self.0.visit_newtype_struct(Exact(value))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, entries: A) -> Result<V::Value, A::Error> {
        self.0.visit_seq(Exact(entries))
    }
    fn visit_map<A: MapAccess<'de>>(self, fields: A) -> Result<V::Value, A::Error> {
        self.0.visit_map(Exact(fields))
    }
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for Exact<S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, value: D) -> Result<S::Value, D::Error> {
        self.0.deserialize(Exact(value))
    }
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for Exact<A> {
    type Error = A::Error;

    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, A::Error> {
        self.0.next_element_seed(Exact(seed))
    }
    fn size_hint(&self) -> Option<usize> {
        self.0.size_hint()
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Exact<A> {
    type Error = A::Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, A::Error> {
        // A key is text.
        self.0.next_key_seed(seed)
    }
    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, A::Error> {
        self.0.next_value_seed(Exact(seed))
    }
    fn size_hint(&self) -> Option<usize> {
        self.0.size_hint()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "synthetic JSON must decode for assertions"
)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    #[derive(Debug, PartialEq, Deserialize)]
    struct Model {
        named: Option<u128>,
        either: Either,
        pair: (Value, Value),
        #[serde(flatten)]
        extra: BTreeMap<String, Value>,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(untagged)]
    enum Either {
        Object(Box<Fields>),
        Other(Value),
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct Fields {
        named: Option<Value>,
        #[serde(flatten)]
        extra: BTreeMap<String, Value>,
    }

    fn number(digits: &str) -> Value {
        let number: Value = serde_json::from_str(digits).unwrap();
        assert_eq!(number.to_string(), digits);
        number
    }

    #[test]
    fn a_number_of_any_size_is_kept_wherever_it_stands() {
        for digits in [
            "18446744073709551615",
            "18446744073709551616",
            "-9223372036854775808",
            "-9223372036854775809",
            "340282366920938463463374607431768211455",
            "340282366920938463463374607431768211456",
            "-170141183460469231731687303715884105728",
            "-170141183460469231731687303715884105729",
            "0.1234567890123456789012345678901234567890",
            "1.10",
        ] {
            let number = number(digits);
            let nested = json!({"rows": [[number], {"id": number}]});
            let value = json!({
                "named": u128::MAX,
                "either": {"named": number, "other": number},
                "pair": [number, [number]],
                "other": number,
                "nested": nested,
            });
            let other = BTreeMap::from([("other".to_owned(), number.clone())]);
            let mut extra = other.clone();
            extra.insert("nested".to_owned(), nested);
            let model = Model {
                named: Some(u128::MAX),
                either: Either::Object(Box::new(Fields {
                    named: Some(number.clone()),
                    extra: other,
                })),
                pair: (number.clone(), json!([number])),
                extra,
            };
            assert_eq!(Model::deserialize(Exact(&value)).unwrap(), model);
            assert_eq!(Model::deserialize(Exact(value)).unwrap(), model);
        }
    }

    #[test]
    fn a_wide_integer_is_never_taken_for_an_object_without_its_fields() {
        for digits in ["18446744073709551616", "-9223372036854775809"] {
            let number = number(digits);
            assert!(Fields::deserialize(Exact(&number)).is_err());
            assert_eq!(
                Either::deserialize(Exact(&number)).unwrap(),
                Either::Other(number)
            );
        }
    }
}
