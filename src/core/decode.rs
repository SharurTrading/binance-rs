// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Field-level decode diagnostics for known stream events and API replies.
//!
//! An event or reply that fails to decode reports the path of the field that
//! failed and the type the model expected there. The wire value never appears:
//! serde's own messages quote it, so only the expected type is extracted from
//! them (BN-ERROR-01, BN-SECRET-01). A key that no model names, such
//! as an asset that keys a map, is a wire value too, and the path shows it as `*`.

use crate::{
    Error, MalformedField,
    core::{
        exact::Exact,
        zeroized::{Zeroized, zeroized},
    },
};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{
    self, Deserialize, DeserializeOwned, EnumAccess, MapAccess, SeqAccess, Unexpected,
    VariantAccess, Visitor,
};
use serde_json::Value;
use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

/// The path of a reply that is refused as a whole.
pub(crate) const REPLY: &str = "(reply)";
/// The path of an event that is refused as a whole.
const EVENT: &str = "(event)";
/// What a path shows for a key that no model names.
const UNNAMED: &str = "*";

/// How a refusal inside a part begins. serde's own messages begin otherwise.
const IN_PART: &str = "refused part at `";
/// What stands between the path inside a part and the type expected there.
const PART_EXPECTED: &str = "`, expected ";

/// Extend a path by one member of an object.
pub(crate) fn push_key(path: &mut String, key: &str) {
    if !path.is_empty() {
        path.push('.');
    }
    path.push_str(key);
}

/// Extend a path by one entry of an array.
pub(crate) fn push_index(path: &mut String, index: usize) {
    path.push('[');
    path.push_str(&index.to_string());
    path.push(']');
}

#[derive(Clone, Debug)]
enum Segment {
    /// A name that the model lists.
    Field(&'static str),
    /// A key read as a field name by a model that keeps unknown fields, and so lists none.
    /// The value of a field unknown to the model is kept whatever it is, so no path ends there.
    Claimed(String),
    /// A key that is data.
    Unnamed,
    Index(usize),
}

/// How a key was read: its text, and whether it was read as a field name.
#[derive(Clone)]
struct Key {
    text: String,
    identifier: bool,
}

/// The names a model lists for its fields or variants; `None` when it lists none.
type Names = Option<&'static [&'static str]>;

impl Segment {
    fn key(key: Option<Key>, names: Names) -> Self {
        match (key, names) {
            (Some(key), Some(names)) => names
                .iter()
                .find(|name| **name == key.text)
                .map_or(Self::Unnamed, |name| Self::Field(name)),
            (Some(key), None) if key.identifier => Self::Claimed(key.text),
            (_, None) | (None, Some(_)) => Self::Unnamed,
        }
    }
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
                Segment::Field(key) => push_key(&mut out, key),
                Segment::Claimed(key) => push_key(&mut out, key),
                Segment::Unnamed => push_key(&mut out, UNNAMED),
                Segment::Index(index) => push_index(&mut out, *index),
            }
        }
        if out.is_empty() {
            out.push_str(self.root);
        }
        out
    }
    /// The path of `field`, which the current value states itself.
    fn inner_path(&self, field: &str) -> String {
        let mut path = self.path();
        if path == self.root {
            path.clear();
        }
        match field {
            REPLY => {}
            _ if field.starts_with('[') => path.push_str(field),
            _ => push_key(&mut path, field),
        }
        if path.is_empty() {
            path.push_str(self.root);
        }
        path
    }
    fn record(&self, expected: Option<&str>, message: &str) {
        let mut failure = self.failure.borrow_mut();
        if failure.is_some() {
            return;
        }
        if let Some(field) = missing_field(message) {
            *failure = Some((self.inner_path(&field), "a required field".to_owned()));
            return;
        }
        if let Some((field, expected)) = refused_in_part(message) {
            *failure = Some((self.inner_path(field), expected.to_owned()));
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

/// The path and the expected type of a refusal that [`decode_part`] reports.
fn refused_in_part(message: &str) -> Option<(&str, &str)> {
    message.strip_prefix(IN_PART)?.split_once(PART_EXPECTED)
}

/// What a serde message says it expected, which it states last.
fn expected_tail(message: &str) -> Option<&str> {
    let (_, tail) = message.rsplit_once(", expected ")?;
    Some(tail.trim().trim_end_matches('.'))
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
    let tail = expected_tail(message)?;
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
        inner: Exact(value),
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

/// Name what a model refused in a reply. The refusal is found by decoding once more, so
/// that a reply the model takes costs no tracking.
pub(crate) fn refused_reply<T: DeserializeOwned>(reply: &Value) -> MalformedField {
    match decode_named::<T>(REPLY, reply) {
        Err(Refused { field, expected }) => MalformedField { field, expected },
        // The same value and model were refused before, and decoding has no other input.
        Ok(_) => malformed_field(REPLY, "the documented reply"),
    }
}

/// Read a part of a reply or an event whole, because its content decides its model.
///
/// It can name a credential in a field that no model names, so it is zeroized on drop. The
/// functions below take nothing else.
pub(crate) fn whole_part<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Zeroized<Value>, D::Error> {
    Value::deserialize(d).map(zeroized)
}

/// Decode a part that its owner keeps as unknown evidence when no model takes it, so that a
/// refusal has nothing to name.
pub(crate) fn part_as<T: DeserializeOwned>(part: &Zeroized<Value>) -> Option<T> {
    T::deserialize(Exact(&***part)).ok()
}

/// Decode a part of a reply that was read whole first, because its content decides its model.
///
/// The model sees a part and not the reply around it, so a refusal states the path inside
/// the part, which the decoder of the whole reply extends with the path to the part.
pub(crate) fn decode_part<T: DeserializeOwned, E: de::Error>(
    part: &Zeroized<Value>,
) -> Result<T, E> {
    T::deserialize(Exact(&***part)).map_err(|_| refused_part(&refused_reply::<T>(part)))
}

/// The member that says which model a part of a reply has.
pub(crate) fn part_tag<'v, E: de::Error>(
    part: &'v Zeroized<Value>,
    tag: &'static str,
) -> Result<&'v str, E> {
    part.as_object()
        .ok_or_else(|| refused_part(&malformed_field(REPLY, "an object")))?
        .get(tag)
        .ok_or_else(|| E::missing_field(tag))?
        .as_str()
        .ok_or_else(|| refused_part(&malformed_field(tag, "a string")))
}

/// Refuse a member of a part that was read whole, by its name and what was expected there.
pub(crate) fn refused_member<E: de::Error>(member: &'static str, expected: &'static str) -> E {
    refused_part(&malformed_field(member, expected))
}

fn refused_part<E: de::Error>(MalformedField { field, expected }: &MalformedField) -> E {
    E::custom(format_args!("{IN_PART}{field}{PART_EXPECTED}{expected}"))
}

/// A reply that is one object or a list of rows, depending on what was asked for.
pub(crate) enum OneOrMany<O, M> {
    One(O),
    Many(Vec<M>),
}

impl<'de, O: DeserializeOwned, M: Deserialize<'de>> Deserialize<'de> for OneOrMany<O, M> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(OneOrManyVisitor(PhantomData))
    }
}

struct OneOrManyVisitor<O, M>(PhantomData<(O, M)>);

impl<'de, O: DeserializeOwned, M: Deserialize<'de>> Visitor<'de> for OneOrManyVisitor<O, M> {
    type Value = OneOrMany<O, M>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an object or an array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Vec::deserialize(SeqAccessDeserializer::new(seq)).map(OneOrMany::Many)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        let one = whole_part(MapAccessDeserializer::new(map))?;
        // Without `Exact`, as in a caller's own decoding, serde_json also hands over a number
        // as a map when no native type holds it exactly.
        if !one.is_object() {
            return Err(de::Error::invalid_type(Unexpected::Other("number"), &self));
        }
        decode_part(&one).map(OneOrMany::One)
    }
}

/// Name what an operation's late reply was refused for. It is decoded as an event of that
/// operation, and a path names a reply instead.
pub(crate) fn refused_late_reply(error: Error) -> MalformedField {
    match error {
        Error::MalformedEvent {
            field, expected, ..
        } if field != EVENT => MalformedField { field, expected },
        Error::MalformedEvent { expected, .. } => MalformedField {
            field: REPLY.to_owned(),
            expected,
        },
        _ => malformed_field(REPLY, "the documented reply"),
    }
}

/// Name a field of a reply, and the type expected there, without a typed model.
pub(crate) fn malformed_field(field: impl Into<String>, expected: &'static str) -> MalformedField {
    MalformedField {
        field: field.into(),
        expected: expected.to_owned(),
    }
}

/// Decode one known event, naming its kind, failing field and expected type.
///
/// # Errors
/// Returns [`Error::MalformedEvent`] when the typed model refuses the value.
pub(crate) fn decode_event<T: DeserializeOwned>(kind: &str, value: Value) -> Result<T, Error> {
    decode_named(EVENT, value).map_err(|refused| refused.event(kind))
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
    decode_named(EVENT, value).map_err(|refused| refused.event(kind))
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
                names: None,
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
            names: None,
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
                names: None,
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
                names: None,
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
                names: None,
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
                names: None,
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
                names: Some(fields),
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
                variants,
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
    names: Names,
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
            names: self.names,
            track: self.track,
        })
    }
}

struct TrackedEnumVisitor<V> {
    visitor: V,
    variants: &'static [&'static str],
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
            variants: self.variants,
            track: self.track,
        })
    }
}

struct TrackedEnumAccess<A> {
    inner: A,
    variants: &'static [&'static str],
    track: Rc<Track>,
}

impl<'de, A: EnumAccess<'de>> EnumAccess<'de> for TrackedEnumAccess<A> {
    type Error = A::Error;
    type Variant = TrackedVariantAccess<A::Variant>;

    fn variant_seed<Vs: serde::de::DeserializeSeed<'de>>(
        self,
        seed: Vs,
    ) -> Result<(Vs::Value, Self::Variant), Self::Error> {
        let captured = Rc::new(RefCell::new(None::<Key>));
        let (value, variant) = self.inner.variant_seed(CaptureSeed {
            seed,
            captured: Rc::clone(&captured),
        })?;
        let variant_name = Segment::key(captured.take(), Some(self.variants));
        self.track.segments.borrow_mut().push(variant_name);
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
                names: None,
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
                names: Some(fields),
                track: Rc::clone(&self.track),
            },
        );
        self.track.segments.borrow_mut().pop();
        result
    }
}

struct TrackedMapAccess<A> {
    inner: A,
    names: Names,
    track: Rc<Track>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for TrackedMapAccess<A> {
    type Error = A::Error;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let captured = Rc::new(RefCell::new(None::<Key>));
        let key = self.inner.next_key_seed(CaptureSeed {
            seed,
            captured: Rc::clone(&captured),
        })?;
        // Every key gets a segment, because reading its value takes one away.
        if key.is_some() {
            let segment = Segment::key(captured.take(), self.names);
            self.track.segments.borrow_mut().push(segment);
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
    captured: Rc<RefCell<Option<Key>>>,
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
    captured: Rc<RefCell<Option<Key>>>,
}

macro_rules! capture_key {
    ($($method:ident: $identifier:literal),+ $(,)?) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.inner.$method(CaptureVisitor {
                visitor,
                captured: self.captured,
                identifier: $identifier,
            })
        }
    )+};
}

/// Read a key that is no text as its model asks for it, such as an integer, without noting it.
macro_rules! forward_key {
    ($($method:ident($($arg:ident: $ty:ty),*)),+ $(,)?) => {$(
        fn $method<V: Visitor<'de>>(self, $($arg: $ty,)* visitor: V) -> Result<V::Value, Self::Error> {
            self.inner.$method($($arg,)* visitor)
        }
    )+};
}

impl<'de, D: serde::Deserializer<'de>> serde::Deserializer<'de> for CaptureDeserializer<D> {
    type Error = D::Error;

    capture_key!(
        deserialize_any: false,
        deserialize_identifier: true,
        deserialize_str: false,
        deserialize_string: false,
    );
    forward_key!(
        deserialize_bool(),
        deserialize_i8(),
        deserialize_i16(),
        deserialize_i32(),
        deserialize_i64(),
        deserialize_i128(),
        deserialize_u8(),
        deserialize_u16(),
        deserialize_u32(),
        deserialize_u64(),
        deserialize_u128(),
        deserialize_f32(),
        deserialize_f64(),
        deserialize_char(),
        deserialize_bytes(),
        deserialize_byte_buf(),
        deserialize_option(),
        deserialize_unit(),
        deserialize_unit_struct(name: &'static str),
        deserialize_newtype_struct(name: &'static str),
        deserialize_seq(),
        deserialize_tuple(len: usize),
        deserialize_tuple_struct(name: &'static str, len: usize),
        deserialize_map(),
        deserialize_struct(name: &'static str, fields: &'static [&'static str]),
        deserialize_enum(name: &'static str, variants: &'static [&'static str]),
        deserialize_ignored_any(),
    );
}

struct CaptureVisitor<V> {
    visitor: V,
    captured: Rc<RefCell<Option<Key>>>,
    identifier: bool,
}

impl<V> CaptureVisitor<V> {
    fn capture(&self, text: &str) {
        *self.captured.borrow_mut() = Some(Key {
            text: text.to_owned(),
            identifier: self.identifier,
        });
    }
}

impl<'de, V: Visitor<'de>> Visitor<'de> for CaptureVisitor<V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.visitor.expecting(formatter)
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<V::Value, E> {
        self.capture(value);
        self.visitor.visit_str(value)
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, value: &'de str) -> Result<V::Value, E> {
        self.capture(value);
        self.visitor.visit_str(value)
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<V::Value, E> {
        self.capture(&value);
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
#[path = "decode_reply_tests.rs"]
#[allow(
    clippy::unwrap_used,
    reason = "the synthetic corpus must decode for assertions"
)]
mod replies;

#[cfg(test)]
#[allow(
    dead_code,
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic decode fixtures must assert diagnostics"
)]
mod tests {
    use super::*;
    use crate::core::zeroized::assert_zeroized_on_drop;
    use serde::Deserialize;
    use zeroize::Zeroize as _;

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

    /// Every model that reads a part whole does it here: `decode_part`, `part_tag` and `part_as`
    /// take nothing else, and `tests/ci/test_whole_parts.py` refuses another reader.
    #[test]
    fn a_part_read_whole_is_zeroized_on_drop() {
        let sent = serde_json::json!({"code": -1, "futureField": ["synthetic-secret"]});
        let mut part = whole_part(&sent).unwrap();
        assert_zeroized_on_drop(&part);
        assert_eq!(**part, sent);
        part.zeroize();
        assert_eq!(**part, serde_json::json!({"code": -1, "futureField": [""]}));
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

    fn refusal<T: DeserializeOwned>(reply: &Value) -> (String, String) {
        assert!(T::deserialize(Exact(reply)).is_err(), "{reply}");
        let MalformedField { field, expected } = refused_reply::<T>(reply);
        (field, expected)
    }

    #[test]
    fn a_key_that_is_data_is_never_part_of_the_path() {
        use std::collections::BTreeMap;
        #[derive(Debug, Deserialize)]
        struct Listed {
            #[serde(rename = "byAsset")]
            by_asset: BTreeMap<String, Inner>,
        }
        #[derive(Debug, Deserialize)]
        struct Open {
            #[serde(rename = "byAsset")]
            by_asset: BTreeMap<String, Inner>,
            #[serde(flatten)]
            rest: BTreeMap<String, Value>,
        }
        #[derive(Debug, Deserialize)]
        struct Levels {
            outer: BTreeMap<String, BTreeMap<u64, Inner>>,
        }
        let secret = "SECRET-KEY";
        let reply = serde_json::json!({"byAsset": {secret: {"E": "late"}}});
        let expected = ("byAsset.*.E".to_owned(), "i64".to_owned());
        assert_eq!(refusal::<Listed>(&reply), expected);
        assert_eq!(refusal::<Open>(&reply), expected);
        // An integer key is read as one, and takes its own place in the path.
        let reply = serde_json::json!({"outer": {secret: {"7": {"E": "late"}}}});
        assert_eq!(refusal::<Levels>(&reply).0, "outer.*.*.E");
        // A field that the model keeps without naming it is never refused.
        let wide: Value = serde_json::from_str("18446744073709551616").unwrap();
        for unnamed in [wide.clone(), serde_json::json!({secret: [wide]})] {
            let reply = serde_json::json!({"byAsset": {}, secret: &unnamed});
            assert_eq!(
                Open::deserialize(Exact(&reply)).unwrap().rest,
                BTreeMap::from([(secret.to_owned(), unnamed)])
            );
        }
    }

    #[test]
    fn a_variant_is_named_only_when_the_model_lists_it() {
        #[derive(Debug, Deserialize)]
        enum Kind {
            Known(Inner),
            #[serde(other)]
            Other,
        }
        let reply = serde_json::json!({"Known": {"E": "late"}});
        assert_eq!(refusal::<Kind>(&reply).0, "Known.E");
        let reply = serde_json::json!({"SECRET-KEY": {"E": 1}});
        assert!(!refusal::<Kind>(&reply).0.contains("SECRET"));
    }

    #[test]
    fn a_reply_refused_as_a_whole_is_called_the_reply() {
        let whole = |expected: &str| ("(reply)".to_owned(), expected.to_owned());
        let reply = serde_json::json!("SECRET");
        assert_eq!(refusal::<Inner>(&reply), whole("struct Inner"));
        let reply = serde_json::json!({});
        assert_eq!(
            refusal::<Inner>(&reply),
            ("E".to_owned(), "a required field".to_owned())
        );
    }

    #[test]
    fn well_formed_value_still_decodes() {
        let value = zeroized(serde_json::json!({"E": 42}));
        let decoded: Inner = decode_account_event("listenKeyExpired", &value).unwrap();
        assert_eq!(decoded.event_time, 42);
    }
}
