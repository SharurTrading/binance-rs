// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Reading JSON whole, with every member of an object whatever its name.

use super::{
    exact::DIGITS,
    zeroized::{Zeroized, zeroized},
};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

/// Read any JSON whole. It can name a credential, so this is the only way to get what
/// [`Whole`] reads, and it is zeroized on drop.
pub(super) fn read<'de, D: Deserializer<'de>>(json: D) -> Result<Zeroized<Value>, D::Error> {
    Whole.deserialize(json).map(zeroized)
}

/// Reads any JSON, as a [`Value`] reads itself, except for an object that holds the reserved
/// name [`DIGITS`].
///
/// A [`Value`] takes an object whose first member has that name for a number: it drops the
/// other members, or refuses the object and with it the reply around it. Here such an object
/// stays one, unless that member is alone and holds a number as text. `serde_json` hands over
/// a number in that form, so nothing tells the two apart.
struct Whole;

impl<'de> DeserializeSeed<'de> for Whole {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, value: D) -> Result<Value, D::Error> {
        value.deserialize_any(self)
    }
}

macro_rules! scalars {
    ($($method:ident: $ty:ty),+ $(,)?) => {$(
        fn $method<E: Error>(self, value: $ty) -> Result<Value, E> {
            Ok(Value::from(value))
        }
    )+};
}

impl<'de> Visitor<'de> for Whole {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any valid JSON value")
    }

    scalars! {
        visit_bool: bool,
        visit_i64: i64,
        visit_i128: i128,
        visit_u64: u64,
        visit_u128: u128,
        visit_f64: f64,
        visit_str: &str,
        visit_string: String,
    }

    fn visit_none<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, value: D) -> Result<Value, D::Error> {
        self.deserialize(value)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut kept = Vec::new();
        while let Some(entry) = entries.next_element_seed(Self)? {
            kept.push(entry);
        }
        Ok(Value::Array(kept))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Value, A::Error> {
        let mut kept = Map::new();
        while let Some(name) = members.next_key::<String>()? {
            kept.insert(name, members.next_value_seed(Self)?);
        }
        if kept.len() == 1
            && let Some(Value::String(digits)) = kept.get(DIGITS)
            && let Ok(number) = digits.parse::<Number>()
        {
            return Ok(Value::Number(number));
        }
        Ok(Value::Object(kept))
    }
}
