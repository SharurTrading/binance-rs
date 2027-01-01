// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Field-level decode diagnostics for known stream events.
//!
//! A known event that fails to decode reports the event kind, the path of
//! the field that failed, and the type the model expected there. The wire
//! value never appears: serde's own messages quote it, so only the expected
//! type is extracted from them (BN-ERROR-01, BN-SECRET-01, issue #209).

use crate::{Error, core::zeroized::Zeroized};
use serde::de::{DeserializeOwned, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};
use serde_json::Value;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

#[derive(Clone, Debug)]
enum Segment {
    Key(String),
    Index(usize),
}

struct Track {
    /// What the path is called when the value itself, not a field, is refused.
    root: &'static str,
    segments: RefCell<Vec<Segment>>,
    failure: RefCell<Option<(String, String)>>,
}

impl Track {
    fn path(&self) -> String {
        let mut out = String::new();
        for segment in self.segments.borrow().iter() {
            match segment {
                Segment::Key(key) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(key);
                }
                Segment::Index(index) => {
                    out.push('[');
                    out.push_str(&index.to_string());
                    out.push(']');
                }
            }
        }
        if out.is_empty() {
            out.push_str(self.root);
        }
        out
    }
    fn record(&self, expected: Option<&str>, message: &str) {
        let mut failure = self.failure.borrow_mut();
        if failure.is_some() {
            return;
        }
        if let Some(field) = missing_field(message) {
            let base = self.path();
            let path = if base == self.root {
                field
            } else {
                format!("{base}.{field}")
            };
            *failure = Some((path, "a required field".to_owned()));
            return;
        }
        let expected = expected_type(message)
            .or_else(|| expected.map(ToOwned::to_owned))
            .unwrap_or_else(|| "the documented type for this field".to_owned());
        *failure = Some((self.path(), expected));
    }
}

/// The absent field serde names. Only a message that starts so is serde's own: other
/// messages quote the wire value, whose text could read the same.
fn missing_field(message: &str) -> Option<String> {
    let (field, _) = message.strip_prefix("missing field `")?.split_once('`')?;
    Some(field.to_owned())
}

/// The expected type from a serde message, with the offending value removed.
/// Expected descriptions name types, never wire values; a tail that could
/// quote one is refused in favour of the caller's static label. The fixed
/// sentences are compared whole, because a wire value could contain one.
fn expected_type(message: &str) -> Option<String> {
    for (needle, expected) in [
        ("invalid or unrepresentable decimal", "an exact decimal"),
        (
            "decimal must be a string or exact JSON number",
            "an exact decimal (string or JSON number)",
        ),
        ("integer outside signed 64-bit range", "a 64-bit integer"),
        ("integer or integer string required", "a 64-bit integer"),
        (
            "integer identity or string required",
            "an integer identity or string",
        ),
    ] {
        if message == needle {
            return Some(expected.to_owned());
        }
    }
    let (_, tail) = message.rsplit_once(", expected ")?;
    let tail = tail.trim().trim_end_matches('.');
    // serde reads a field that no model names into a buffer that takes "any value". The one
    // thing it refuses is an integer beyond 64 bits.
    if tail == "any value" {
        return Some("an integer within 64 bits".to_owned());
    }
    if tail.is_empty()
        || tail.len() > 120
        || tail.contains('"')
        || !tail
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " ,`'()[]|:-/".contains(c))
    {
        return None;
    }
    Some(tail.to_owned())
}

/// The field a typed model refused, and the type it expected there.
pub(crate) struct Refused {
    pub(crate) field: String,
    pub(crate) expected: String,
}

impl Refused {
    /// The failure of a known event of this kind.
    fn event(self, kind: &str) -> Error {
        Error::MalformedEvent {
            kind: kind.to_owned(),
            field: self.field,
            expected: self.expected,
        }
    }
}

/// Decode one value, naming the failing field. `root` names the value itself.
pub(crate) fn decode_named<'de, T: DeserializeOwned>(
    root: &'static str,
    value: impl serde::Deserializer<'de, Error = serde_json::Error>,
) -> Result<T, Refused> {
    let track = Rc::new(Track {
        root,
        segments: RefCell::default(),
        failure: RefCell::default(),
    });
    let deserializer = Tracked {
        inner: value,
        track: Rc::clone(&track),
    };
    T::deserialize(deserializer).map_err(|error| {
        track.record(None, &error.to_string());
        let (field, expected) = track
            .failure
            .borrow()
            .clone()
            .unwrap_or_else(|| (root.to_owned(), "the documented payload".to_owned()));
        Refused { field, expected }
    })
}

/// Decode one known event, naming its kind, failing field and expected type.
///
/// # Errors
/// Returns [`Error::MalformedEvent`] when the typed model refuses the value.
pub(crate) fn decode_event<T: DeserializeOwned>(kind: &str, value: Value) -> Result<T, Error> {
    decode_named("(event)", value).map_err(|refused| refused.event(kind))
}

/// Decode one event or answer of an account's connection, as [`decode_event`] does.
///
/// It can name a listen key, whatever else is wrong with it. It is borrowed from zeroizing
/// storage and stays whole, so its owner clears every string in it, whether the model takes
/// it or refuses it. Market data names no key and is decoded by value, which copies less.
///
/// # Errors
/// Returns [`Error::MalformedEvent`] when the typed model refuses the value.
pub(crate) fn decode_account_event<T: DeserializeOwned>(
    kind: &str,
    value: &Zeroized<Value>,
) -> Result<T, Error> {
    let value: &Value = value;
    decode_named("(event)", value).map_err(|refused| refused.event(kind))
}

/// Report a known event whose fields each decode but together lack required evidence, or
/// whose field is read without a typed model. Name the type expected, never the value.
pub(crate) fn malformed(kind: &str, field: &str, expected: &'static str) -> Error {
    Error::MalformedEvent {
        kind: kind.to_owned(),
        field: field.to_owned(),
        expected: expected.to_owned(),
    }
}

struct Tracked<D> {
    inner: D,
    track: Rc<Track>,
}

macro_rules! forward_deserialize {
    ($method:ident, $label:literal) => {
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            match self.inner.$method(TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            }) {
                Ok(value) => Ok(value),
                Err(error) => {
                    self.track.record(Some($label), &error.to_string());
                    Err(error)
                }
            }
        }
    };
}

impl<'de, D: serde::Deserializer<'de>> serde::Deserializer<'de> for Tracked<D> {
    type Error = D::Error;

    forward_deserialize!(deserialize_any, "a documented value");
    forward_deserialize!(deserialize_bool, "a boolean");
    forward_deserialize!(deserialize_i8, "an 8-bit integer");
    forward_deserialize!(deserialize_i16, "a 16-bit integer");
    forward_deserialize!(deserialize_i32, "a 32-bit integer");
    forward_deserialize!(deserialize_i64, "a 64-bit integer");
    forward_deserialize!(deserialize_i128, "a 128-bit integer");
    forward_deserialize!(deserialize_u8, "an 8-bit unsigned integer");
    forward_deserialize!(deserialize_u16, "a 16-bit unsigned integer");
    forward_deserialize!(deserialize_u32, "a 32-bit unsigned integer");
    forward_deserialize!(deserialize_u64, "a 64-bit unsigned integer");
    forward_deserialize!(deserialize_u128, "a 128-bit unsigned integer");
    forward_deserialize!(deserialize_f32, "a 32-bit number");
    forward_deserialize!(deserialize_f64, "a 64-bit number");
    forward_deserialize!(deserialize_char, "a character");
    forward_deserialize!(deserialize_str, "a string");
    forward_deserialize!(deserialize_string, "a string");
    forward_deserialize!(deserialize_bytes, "bytes");
    forward_deserialize!(deserialize_byte_buf, "bytes");
    forward_deserialize!(deserialize_unit, "a unit value");
    forward_deserialize!(deserialize_seq, "a sequence");
    forward_deserialize!(deserialize_map, "a map");
    forward_deserialize!(deserialize_identifier, "a field name");

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_option(TrackedVisitor {
            visitor,
            track: Rc::clone(&self.track),
        }) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track
                    .record(Some("an optional value"), &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_unit_struct(
            name,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        ) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track.record(Some("a unit value"), &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_newtype_struct(
            name,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        ) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track.record(None, &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_tuple(
            len,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        ) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track.record(Some("a sequence"), &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_tuple_struct(
            name,
            len,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        ) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track.record(Some("a sequence"), &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_struct(
            name,
            fields,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        ) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track.record(Some("an object"), &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.inner.deserialize_enum(
            name,
            variants,
            TrackedEnumVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        ) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.track
                    .record(Some("a documented variant"), &error.to_string());
                Err(error)
            }
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_ignored_any(visitor)
    }
}

struct TrackedVisitor<V> {
    visitor: V,
    track: Rc<Track>,
}

macro_rules! forward_visit {
    ($method:ident, $ty:ty) => {
        fn $method<E: serde::de::Error>(self, value: $ty) -> Result<V::Value, E> {
            self.visitor.$method(value)
        }
    };
}

impl<'de, V: Visitor<'de>> Visitor<'de> for TrackedVisitor<V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.visitor.expecting(formatter)
    }

    forward_visit!(visit_bool, bool);
    forward_visit!(visit_i8, i8);
    forward_visit!(visit_i16, i16);
    forward_visit!(visit_i32, i32);
    forward_visit!(visit_i64, i64);
    forward_visit!(visit_i128, i128);
    forward_visit!(visit_u8, u8);
    forward_visit!(visit_u16, u16);
    forward_visit!(visit_u32, u32);
    forward_visit!(visit_u64, u64);
    forward_visit!(visit_u128, u128);
    forward_visit!(visit_f32, f32);
    forward_visit!(visit_f64, f64);
    forward_visit!(visit_char, char);
    forward_visit!(visit_borrowed_str, &'de str);
    forward_visit!(visit_borrowed_bytes, &'de [u8]);

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<V::Value, E> {
        self.visitor.visit_str(value)
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<V::Value, E> {
        self.visitor.visit_string(value)
    }

    fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> Result<V::Value, E> {
        self.visitor.visit_bytes(value)
    }

    fn visit_byte_buf<E: serde::de::Error>(self, value: Vec<u8>) -> Result<V::Value, E> {
        self.visitor.visit_byte_buf(value)
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<V::Value, E> {
        self.visitor.visit_none()
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<V::Value, E> {
        self.visitor.visit_unit()
    }

    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<V::Value, D::Error> {
        self.visitor.visit_some(Tracked {
            inner: deserializer,
            track: self.track,
        })
    }

    fn visit_newtype_struct<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<V::Value, D::Error> {
        self.visitor.visit_newtype_struct(Tracked {
            inner: deserializer,
            track: self.track,
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_seq(TrackedSeqAccess {
            inner: seq,
            track: self.track,
            next: 0,
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_map(TrackedMapAccess {
            inner: map,
            track: self.track,
        })
    }
}

struct TrackedEnumVisitor<V> {
    visitor: V,
    track: Rc<Track>,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for TrackedEnumVisitor<V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.visitor.expecting(formatter)
    }

    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_enum(TrackedEnumAccess {
            inner: data,
            track: self.track,
        })
    }
}

struct TrackedEnumAccess<A> {
    inner: A,
    track: Rc<Track>,
}

impl<'de, A: EnumAccess<'de>> EnumAccess<'de> for TrackedEnumAccess<A> {
    type Error = A::Error;
    type Variant = TrackedVariantAccess<A::Variant>;

    fn variant_seed<Vs: serde::de::DeserializeSeed<'de>>(
        self,
        seed: Vs,
    ) -> Result<(Vs::Value, Self::Variant), Self::Error> {
        let captured = Rc::new(RefCell::new(None::<String>));
        let (value, variant) = self.inner.variant_seed(CaptureSeed {
            seed,
            captured: Rc::clone(&captured),
        })?;
        if let Some(key) = captured.borrow().clone() {
            self.track.segments.borrow_mut().push(Segment::Key(key));
        }
        Ok((
            value,
            TrackedVariantAccess {
                inner: variant,
                track: self.track,
            },
        ))
    }
}

struct TrackedVariantAccess<A> {
    inner: A,
    track: Rc<Track>,
}

impl<'de, A: VariantAccess<'de>> VariantAccess<'de> for TrackedVariantAccess<A> {
    type Error = A::Error;

    fn unit_variant(self) -> Result<(), Self::Error> {
        let result = self.inner.unit_variant();
        self.track.segments.borrow_mut().pop();
        result
    }

    fn newtype_variant_seed<T: serde::de::DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, Self::Error> {
        let result = self.inner.newtype_variant_seed(TrackedSeed {
            seed,
            track: Rc::clone(&self.track),
        });
        self.track.segments.borrow_mut().pop();
        result
    }

    fn tuple_variant<V: Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let result = self.inner.tuple_variant(
            len,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        );
        self.track.segments.borrow_mut().pop();
        result
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let result = self.inner.struct_variant(
            fields,
            TrackedVisitor {
                visitor,
                track: Rc::clone(&self.track),
            },
        );
        self.track.segments.borrow_mut().pop();
        result
    }
}

struct TrackedMapAccess<A> {
    inner: A,
    track: Rc<Track>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for TrackedMapAccess<A> {
    type Error = A::Error;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let captured = Rc::new(RefCell::new(None::<String>));
        let key = self.inner.next_key_seed(CaptureSeed {
            seed,
            captured: Rc::clone(&captured),
        })?;
        if let Some(name) = captured.borrow().clone() {
            self.track.segments.borrow_mut().push(Segment::Key(name));
        }
        Ok(key)
    }

    fn next_value_seed<Vs: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: Vs,
    ) -> Result<Vs::Value, Self::Error> {
        let result = self
            .inner
            .next_value_seed(TrackedSeed {
                seed,
                track: Rc::clone(&self.track),
            })
            .inspect_err(|error| {
                self.track.record(None, &error.to_string());
            });
        self.track.segments.borrow_mut().pop();
        result
    }
}

struct TrackedSeed<S> {
    seed: S,
    track: Rc<Track>,
}

impl<'de, S: serde::de::DeserializeSeed<'de>> serde::de::DeserializeSeed<'de> for TrackedSeed<S> {
    type Value = S::Value;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        self.seed.deserialize(Tracked {
            inner: deserializer,
            track: self.track,
        })
    }
}

struct TrackedSeqAccess<A> {
    inner: A,
    track: Rc<Track>,
    next: usize,
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for TrackedSeqAccess<A> {
    type Error = A::Error;

    fn next_element_seed<T: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        self.track
            .segments
            .borrow_mut()
            .push(Segment::Index(self.next));
        self.next += 1;
        let result = self
            .inner
            .next_element_seed(TrackedSeed {
                seed,
                track: Rc::clone(&self.track),
            })
            .inspect_err(|error| {
                self.track.record(None, &error.to_string());
            });
        self.track.segments.borrow_mut().pop();
        result
    }
}

struct CaptureSeed<S> {
    seed: S,
    captured: Rc<RefCell<Option<String>>>,
}

impl<'de, S: serde::de::DeserializeSeed<'de>> serde::de::DeserializeSeed<'de> for CaptureSeed<S> {
    type Value = S::Value;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        self.seed.deserialize(CaptureDeserializer {
            inner: deserializer,
            captured: self.captured,
        })
    }
}

struct CaptureDeserializer<D> {
    inner: D,
    captured: Rc<RefCell<Option<String>>>,
}

impl<'de, D: serde::Deserializer<'de>> serde::Deserializer<'de> for CaptureDeserializer<D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_any(CaptureVisitor {
            visitor,
            captured: self.captured,
        })
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_identifier(CaptureVisitor {
            visitor,
            captured: self.captured,
        })
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_str(CaptureVisitor {
            visitor,
            captured: self.captured,
        })
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_string(CaptureVisitor {
            visitor,
            captured: self.captured,
        })
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map struct enum ignored_any
    }
}

struct CaptureVisitor<V> {
    visitor: V,
    captured: Rc<RefCell<Option<String>>>,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for CaptureVisitor<V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.visitor.expecting(formatter)
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<V::Value, E> {
        *self.captured.borrow_mut() = Some(value.to_owned());
        self.visitor.visit_str(value)
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, value: &'de str) -> Result<V::Value, E> {
        *self.captured.borrow_mut() = Some(value.to_owned());
        self.visitor.visit_str(value)
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<V::Value, E> {
        *self.captured.borrow_mut() = Some(value.clone());
        self.visitor.visit_string(value)
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<V::Value, E> {
        self.visitor.visit_u64(value)
    }

    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<V::Value, E> {
        self.visitor.visit_i64(value)
    }

    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<V::Value, E> {
        self.visitor.visit_bool(value)
    }
}

#[cfg(test)]
#[path = "decode_tests.rs"]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "the synthetic corpus must decode for assertions"
)]
mod corpus;

#[cfg(test)]
#[allow(
    dead_code,
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic decode fixtures must assert diagnostics"
)]
mod tests {
    use super::*;
    use crate::core::zeroized::zeroized;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    struct Inner {
        #[serde(rename = "E")]
        event_time: i64,
    }
    #[derive(Debug, Deserialize)]
    struct Outer {
        #[serde(rename = "a")]
        a: Nested,
    }
    #[derive(Debug, Deserialize)]
    struct Nested {
        #[serde(rename = "P")]
        positions: Vec<Position>,
    }
    #[derive(Debug, Deserialize)]
    struct Position {
        #[serde(
            rename = "iw",
            deserialize_with = "crate::core::wire::decimal_option",
            default
        )]
        iw: Option<crate::Decimal>,
    }

    #[test]
    fn failing_field_is_named_with_path_and_expected_type_without_its_value() {
        let secret = "SECRET-LISTEN-KEY-VALUE";
        let value = zeroized(serde_json::json!({"a":{"P":[{"iw":secret}]}}));
        let error = decode_account_event::<Outer>("ACCOUNT_UPDATE", &value).unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(shown.contains("ACCOUNT_UPDATE"), "{shown}");
        assert!(shown.contains("a.P[0].iw"), "{shown}");
        assert!(shown.contains("decimal"), "{shown}");
        assert!(!shown.contains(secret), "{shown}");
    }

    #[test]
    fn scalar_type_failure_names_the_field_and_expected_integer() {
        let value = zeroized(serde_json::json!({"E":"not-a-time"}));
        let error = decode_account_event::<Inner>("listenKeyExpired", &value).unwrap_err();
        let shown = format!("{error}");
        assert!(shown.contains("listenKeyExpired"), "{shown}");
        assert!(shown.contains('E'), "{shown}");
        assert!(shown.contains("i64"), "{shown}");
        assert!(!shown.contains("not-a-time"), "{shown}");
    }

    #[test]
    fn missing_field_is_named_without_inventing_a_value() {
        let value = zeroized(serde_json::json!({}));
        let error = decode_account_event::<Inner>("listenKeyExpired", &value).unwrap_err();
        let shown = format!("{error}");
        assert!(shown.contains('E'), "{shown}");
        assert!(shown.contains("required"), "{shown}");
    }

    #[test]
    fn a_refused_account_event_stays_whole_for_its_owner_to_clear() {
        use zeroize::Zeroize as _;
        let event = serde_json::json!({"E": "late", "listenKey": "synthetic-listen-key"});
        let mut value = zeroized(event.clone());
        // Named in full: it takes nothing but zeroizing storage.
        let decode: fn(&str, &Zeroized<Value>) -> Result<Inner, Error> = decode_account_event;
        assert!(decode("listenKeyExpired", &value).is_err());
        assert_eq!(**value, event);
        value.zeroize();
        assert_eq!(**value, serde_json::json!({"E": "", "listenKey": ""}));
    }

    #[test]
    fn well_formed_value_still_decodes() {
        let value = zeroized(serde_json::json!({"E": 42}));
        let decoded: Inner = decode_account_event("listenKeyExpired", &value).unwrap();
        assert_eq!(decoded.event_time, 42);
    }
}
