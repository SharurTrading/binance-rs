// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Decoding JSON into a model without losing what the model does not name.
//!
//! serde reads the fields that no model names, and the whole of an untagged type, into a
//! buffer. Two kinds of number in a [`serde_json::Value`] do not survive that:
//!
//! - An integer that needs more than 64 and at most 128 bits comes as a 128-bit integer. The
//!   buffer refuses it, and with it the event or reply around the field.
//! - A number that no native type holds exactly, such as a wider integer or `1.10`, comes as
//!   its digits in an object with one member. The buffer keeps those, but a model without
//!   required members reads them as an object that states none of its members.
//!
//! [`Exact`] makes both come as digits that no model takes for an object.

use serde::Deserialize;
use serde::de::value::{BorrowedStrDeserializer, StringDeserializer};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::{borrow::Cow, fmt};

/// The name of the one member of an object in which `serde_json` hands over digits. The name,
/// and that this object states no size, are private there. The tests below fail if either
/// changes.
///
/// `serde_json` reserves the name: where it reads a [`serde_json::Value`], it takes an object
/// that holds the name first for a number, or refuses it. Parts that are kept whole, such as
/// the fields that no model names, are read without that by `core::whole`. The text of a message
/// is not: one that holds such an object is not valid JSON for this client, or has a number in
/// its place. Binance documents no such member.
pub(super) const DIGITS: &str = "$serde_json::private::Number";

/// JSON that a model can keep whole.
///
/// It wraps the deserializer of a [`serde_json::Value`]. While that is decoded, it also wraps
/// each part of the value and each visitor that is given one.
pub(crate) struct Exact<T>(pub(crate) T);

impl<T> Exact<T> {
    /// Hand over a number as its digits.
    ///
    /// They come as an optional value, which a JSON value accepts and an object does not.
    fn digits<'de, E: Error>(self, digits: &str) -> Result<T::Value, E>
    where
        T: Visitor<'de>,
    {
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
        self.digits(&value.to_string())
    }
    fn visit_u128<E: Error>(self, value: u128) -> Result<V::Value, E> {
        self.digits(&value.to_string())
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
    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<V::Value, A::Error> {
        // An object of a value states how many members it has, and digits come without a count.
        // Only that tells them apart when the venue sends a member of this name.
        if fields.size_hint().is_some() {
            // Its names stay with their own deserializer, which also reads one as an integer.
            return self.0.visit_map(Fields {
                first: None,
                fields,
            });
        }
        let first = fields.next_key()?;
        if let Some(Name(name)) = &first
            && name == DIGITS
        {
            return self.digits(&fields.next_value::<String>()?);
        }
        self.0.visit_map(Fields { first, fields })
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

/// The name of a member, borrowed from the value where that is borrowed.
#[derive(Deserialize)]
#[serde(transparent)]
struct Name<'a>(#[serde(borrow)] Cow<'a, str>);

/// The members of an object whose first name has been read.
struct Fields<'de, A> {
    first: Option<Name<'de>>,
    fields: A,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Fields<'de, A> {
    type Error = A::Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, A::Error> {
        match self.first.take() {
            Some(Name(Cow::Borrowed(name))) => seed.deserialize(BorrowedStrDeserializer::new(name)),
            Some(Name(Cow::Owned(name))) => seed.deserialize(StringDeserializer::new(name)),
            // A name is text, which needs no adaptor.
            None => return self.fields.next_key_seed(seed),
        }
        .map(Some)
    }
    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, A::Error> {
        self.fields.next_value_seed(Exact(seed))
    }
    fn size_hint(&self) -> Option<usize> {
        let rest = self.fields.size_hint()?;
        rest.checked_add(usize::from(self.first.is_some()))
    }
}

#[cfg(test)]
#[path = "exact_reply_tests.rs"]
#[allow(
    clippy::unwrap_used,
    reason = "the documented replies must decode for assertions"
)]
mod replies;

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
            "1e-7",
            "1e+400",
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
    fn a_number_is_kept_in_a_model_inside_any_container() {
        #[derive(Deserialize)]
        struct Newtype(Fields);
        #[derive(Deserialize)]
        struct Row(Fields, Fields);
        #[derive(Deserialize)]
        struct Plain {
            newtype: Newtype,
            row: Row,
            pair: (Fields, Fields),
        }

        let number = number("18446744073709551616");
        let sent = json!({"other": number});
        let Plain {
            newtype: Newtype(first),
            row: Row(second, third),
            pair: (fourth, fifth),
        } = Plain::deserialize(Exact(&json!({
            "newtype": sent, "row": [sent, sent], "pair": [sent, sent],
        })))
        .unwrap();
        for fields in [first, second, third, fourth, fifth] {
            assert_eq!(fields.extra["other"], number);
        }
    }

    #[test]
    fn an_object_with_a_member_named_like_a_number_is_kept_whole() {
        for other in [json!("7"), json!("text"), json!(7), json!(null)] {
            let sent = json!({"named": "caller-1", DIGITS: other});
            for decoded in [
                Fields::deserialize(Exact(&sent)),
                Fields::deserialize(Exact(sent.clone())),
            ] {
                let fields = decoded.unwrap();
                assert_eq!(fields.named, Some(json!("caller-1")));
                assert_eq!(
                    fields.extra,
                    BTreeMap::from([(DIGITS.to_owned(), other.clone())])
                );
            }
        }
    }

    #[test]
    fn a_number_is_never_taken_for_an_object_without_its_fields() {
        for digits in [
            "7",
            "0.5",
            "1.10",
            "18446744073709551616",
            "-9223372036854775809",
            "340282366920938463463374607431768211456",
        ] {
            let number = number(digits);
            assert!(Fields::deserialize(Exact(&number)).is_err());
            assert_eq!(
                Either::deserialize(Exact(&number)).unwrap(),
                Either::Other(number)
            );
        }
    }
}
