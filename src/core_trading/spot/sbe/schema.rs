// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Offline schema interpreter. It reads the pinned version of a schema, and the part of a
//! newer version that the pinned one describes.
use super::extension::Version;
use crate::core::decode::{REPLY, malformed_field, push_index, push_key, refused_reply};
use crate::core::zeroized::{Zeroized, zeroized};
use crate::{Decimal, Error, MalformedField};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
struct Snapshot {
    schema: Node,
}
#[derive(Clone, Deserialize)]
pub(crate) struct Node {
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub children: Vec<Node>,
    #[serde(flatten)]
    pub attrs: BTreeMap<String, String>,
}
impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }
}
pub(crate) struct Schema {
    pub id: u16,
    pub version: u16,
    pub types: BTreeMap<String, Node>,
    pub messages: BTreeMap<u16, Node>,
}
impl Schema {
    fn load(raw: &str) -> Result<Self, Error> {
        let root = serde_json::from_str::<Snapshot>(raw)
            .map_err(|_| Error::Configuration("binary schema snapshot"))?
            .schema;
        let id = root
            .attr("id")
            .and_then(|s| s.parse().ok())
            .ok_or(Error::Configuration("schema ID"))?;
        let version = root
            .attr("version")
            .and_then(|s| s.parse().ok())
            .ok_or(Error::Configuration("schema version"))?;
        let mut types = BTreeMap::new();
        let mut messages = BTreeMap::new();
        for n in root.children {
            if n.kind == "types" {
                types.extend(n.children.into_iter().map(|t| (t.name.clone(), t)));
            } else if n.kind == "message" {
                let id = n
                    .attr("id")
                    .and_then(|s| s.parse().ok())
                    .ok_or(Error::Configuration("template ID"))?;
                messages.insert(id, n);
            }
        }
        for name in [
            "char", "int8", "uint8", "int16", "uint16", "int32", "uint32", "float", "int64",
            "uint64",
        ] {
            types.entry(name.into()).or_insert_with(|| Node {
                name: name.into(),
                kind: "type".into(),
                children: vec![],
                attrs: BTreeMap::from([("primitiveType".into(), name.into())]),
            });
        }
        Ok(Self {
            id,
            version,
            types,
            messages,
        })
    }
    pub(crate) fn type_node(&self, name: &str) -> Result<&Node, Error> {
        self.types
            .get(name)
            .ok_or(Error::Configuration("unresolved binary type"))
    }
    pub(crate) fn size(&self, name: &str) -> Result<usize, Error> {
        let n = self.type_node(name)?;
        match n.kind.as_str() {
            "type" => {
                let width = primitive_size(
                    n.attr("primitiveType")
                        .ok_or(Error::Configuration("primitive type"))?,
                )
                .ok_or(Error::Configuration("primitive width"))?;
                width
                    .checked_mul(elements(n)?)
                    .ok_or(Error::Configuration("primitive width"))
            }
            "enum" | "set" => self.size(
                n.attr("encodingType")
                    .ok_or(Error::Configuration("encoding type"))?,
            ),
            "composite" => n.children.iter().try_fold(0_usize, |total, c| {
                let size = if c.kind == "ref" {
                    self.size(
                        c.attr("type")
                            .ok_or(Error::Configuration("reference type"))?,
                    )?
                } else {
                    {
                        let width = primitive_size(
                            c.attr("primitiveType")
                                .ok_or(Error::Configuration("composite type"))?,
                        )
                        .ok_or(Error::Configuration("composite width"))?;
                        width
                            .checked_mul(elements(c)?)
                            .ok_or(Error::Configuration("composite width"))?
                    }
                };
                total
                    .checked_add(size)
                    .ok_or(Error::Configuration("composite overflow"))
            }),
            _ => Err(Error::Configuration("binary type kind")),
        }
    }
}
/// A declared array width. A present but unreadable width is refused rather than
/// read as one element, which would silently desynchronise every later field.
fn elements(node: &Node) -> Result<usize, Error> {
    match node.attr("length") {
        None => Ok(1),
        Some(length) => length
            .parse()
            .map_err(|_| Error::Configuration("declared array width")),
    }
}

fn primitive_size(name: &str) -> Option<usize> {
    match name {
        "char" | "int8" | "uint8" => Some(1),
        "int16" | "uint16" => Some(2),
        "int32" | "uint32" | "float" => Some(4),
        "int64" | "uint64" => Some(8),
        _ => None,
    }
}
/// The pinned API schema as `X-MBX-SBE` names it: `<ID>:<VERSION>`.
pub(crate) const API_SCHEMA_PIN: &str = "3:6";
/// The pinned API schema ID as the WebSocket API connection query names it.
pub(crate) const API_SCHEMA_ID: &str = "3";
/// The pinned API schema version as the WebSocket API connection query names it.
pub(crate) const API_SCHEMA_VERSION: &str = "6";
static API_SCHEMA: OnceLock<Result<Schema, Error>> = OnceLock::new();
static FIX_SCHEMA: OnceLock<Result<Schema, Error>> = OnceLock::new();
pub(super) fn api_schema() -> Result<&'static Schema, Error> {
    API_SCHEMA
        .get_or_init(|| Schema::load(include_str!("../../../../schema/spot/api-sbe.json")))
        .as_ref()
        .map_err(|_| Error::Configuration("API binary schema"))
}
pub(crate) fn fix_schema() -> Result<&'static Schema, Error> {
    FIX_SCHEMA
        .get_or_init(|| Schema::load(include_str!("../../../../schema/spot/fix-sbe.json")))
        .as_ref()
        .map_err(|_| Error::Configuration("FIX binary schema"))
}

/// One step from a message to a part of it.
#[derive(Clone, Copy)]
enum Step<'a> {
    Member(&'a str),
    Entry(usize),
}

/// What the reader needs next, put into words only if it is not there.
#[derive(Clone, Copy)]
enum Expecting<'a> {
    Part(&'static str),
    Scalar { field: &'a Node, ty: &'a Node },
}
impl Expecting<'_> {
    fn words(self) -> &'static str {
        let (field, ty) = match self {
            Self::Part(words) => return words,
            Self::Scalar { field, ty } => (field, ty),
        };
        if ty.name == "boolEnum" {
            return "a boolean";
        }
        if field.attr("exponent").is_some() {
            return "an exact decimal";
        }
        match (ty.kind.as_str(), ty.attr("primitiveType")) {
            ("enum", _) => "a documented value",
            ("set", _) => "a set of documented flags",
            (_, Some("float")) => "an exact decimal",
            (_, Some("char")) => "a character",
            (_, Some("int8")) => "an 8-bit integer",
            (_, Some("int16")) => "a 16-bit integer",
            (_, Some("int32")) => "a 32-bit integer",
            (_, Some("int64")) => "a 64-bit integer",
            (_, Some("uint8")) => "an 8-bit unsigned integer",
            (_, Some("uint16")) => "a 16-bit unsigned integer",
            (_, Some("uint32")) => "a 32-bit unsigned integer",
            (_, Some("uint64")) => "a 64-bit unsigned integer",
            _ => "the type its schema states",
        }
    }
}

/// The member of a [`RESPONSE`] that holds the operation's own response.
const RESULT: &str = "result";
/// The message that answers one WebSocket API request.
pub(super) const RESPONSE: &str = "WebSocketResponse";

pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
    /// Where in the message the reader is.
    path: Vec<Step<'a>>,
    expecting: Expecting<'a>,
    schema: &'a Schema,
    /// The schema version the message states, once its header is read.
    stated: u16,
    version: Version,
    /// The first variable data of a block is empty. Either the venue sent it so, or it was
    /// read from the header of a group that this schema does not know.
    displaced: bool,
    template: Option<u16>,
    ancestors: Vec<u16>,
    /// The message is a [`RESPONSE`].
    responds: bool,
    /// Where each field stood when the reader came to it, if the caller wants to know.
    starts: Option<Vec<usize>>,
}
impl<'a> Reader<'a> {
    /// Step into a field. One that the JSON form merges into its parent has no name there,
    /// and an operation's response is named from its own top.
    fn enter(&mut self, field: &'a Node) {
        if let Some(starts) = &mut self.starts {
            starts.push(self.offset);
        }
        let name = match field.attr("jsonPath") {
            Some("..") => return,
            Some("[]") | None => &field.name,
            Some(path) => path,
        };
        if !(self.responds && name == RESULT) {
            self.path.push(Step::Member(name));
        }
    }
    fn malformed(&self) -> MalformedField {
        let mut path = String::new();
        for step in &self.path {
            match step {
                Step::Member(name) => push_key(&mut path, name),
                Step::Entry(index) => push_index(&mut path, *index),
            }
        }
        if path.is_empty() {
            path.push_str(REPLY);
        }
        malformed_field(path, self.expecting.words())
    }
    /// Place the failure of an embedded message in this one.
    fn within(&self, mut error: Error) -> Error {
        if let Error::BinaryDecode {
            malformed: Some(inner),
            ..
        } = &mut error
            && !self.path.is_empty()
        {
            let mut field = self.malformed().field;
            if inner.field.starts_with('[') {
                field.push_str(&inner.field);
            } else if inner.field != REPLY {
                push_key(&mut field, &inner.field);
            }
            inner.field = field;
        }
        error
    }
    /// Pass over bytes that the caller does not need read.
    pub(super) fn skip(&mut self, n: usize) -> Result<(), Error> {
        self.take(n).map(|_| ())
    }
    /// The bytes after the part read so far.
    pub(super) fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.offset..).unwrap_or_default()
    }
    fn error(&self, reason: &'static str) -> Error {
        Error::BinaryDecode {
            schema_id: Some(self.schema.id),
            version: Some(self.stated),
            template_id: self.template,
            offset: self.offset,
            reason,
            malformed: Some(Box::new(self.malformed())),
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self
            .offset
            .checked_add(n)
            .ok_or_else(|| self.error("offset overflow"))?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| self.error("truncated binary field"))?;
        self.offset = end;
        Ok(bytes)
    }
    fn integer(&mut self, primitive: &str, width: usize) -> Result<i128, Error> {
        let mut bytes = [0; 16];
        let input = self.take(width)?;
        let signed = primitive.starts_with("int");
        if signed && input.last().is_some_and(|b| b & 0x80 != 0) {
            bytes.fill(0xff);
        }
        bytes
            .get_mut(..width)
            .ok_or(Error::Configuration("integer width"))?
            .copy_from_slice(input);
        Ok(i128::from_le_bytes(bytes))
    }
    fn value(&mut self, node: &'a Node, scope: &[(&str, Option<i8>)]) -> Result<Value, Error> {
        let name = node
            .attr("type")
            .ok_or(Error::Configuration("field type"))?;
        let schema = self.schema;
        let ty = schema.type_node(name)?;
        self.expecting = Expecting::Scalar { field: node, ty };
        if node.attr("presence") == Some("constant") {
            let reference = node
                .attr("valueRef")
                .ok_or(Error::Configuration("constant reference"))?;
            let (_, label) = reference
                .split_once('.')
                .ok_or(Error::Configuration("constant name"))?;
            let v = ty
                .children
                .iter()
                .find(|v| v.name == label)
                .ok_or(Error::Configuration("constant value"))?;
            return enum_value(name, v).ok_or(Error::Configuration("constant encoding"));
        }
        let primitive = ty
            .attr("primitiveType")
            .or_else(|| ty.attr("encodingType"))
            .ok_or(Error::Configuration("scalar encoding"))?;
        if primitive == "float" {
            return self.binary_float(node);
        }
        let width = self.schema.size(name)?;
        let value = self.integer(
            if name == "mantissa128" {
                "int128"
            } else {
                primitive
            },
            width,
        )?;
        let null = if primitive == "char" {
            0
        } else if primitive.starts_with("int") || name == "mantissa128" {
            if width == 16 {
                i128::MIN
            } else {
                -(1_i128 << (width * 8 - 1))
            }
        } else {
            (1_i128 << (width * 8)) - 1
        };
        if value == null {
            if node.attr("presence") == Some("optional") {
                return Ok(Value::Null);
            }
            return Err(self.error("null required binary field"));
        }
        if ty.kind == "enum" {
            let listed = ty.children.iter().find(|n| {
                n.attr("value").is_some_and(|s| {
                    if primitive == "char" {
                        s.as_bytes()
                            .first()
                            .is_some_and(|b| i128::from(*b) == value)
                    } else {
                        s.parse::<i128>().ok() == Some(value)
                    }
                })
            });
            let Some(v) = listed else {
                return unlisted_value(name, primitive, value)
                    .ok_or_else(|| self.error("unknown binary enum value"));
            };
            if self.schema.id == 1 && name != "boolEnum" {
                return v
                    .attr("value")
                    .map(|v| Value::String(v.into()))
                    .ok_or_else(|| self.error("FIX enum code"));
            }
            return enum_value(name, v).ok_or_else(|| self.error("enum representation"));
        }
        if ty.kind == "set" {
            return Self::set_value(ty, value);
        }
        if let Some(exponent) = node.attr("exponent") {
            let exponent = scope
                .iter()
                .rev()
                .find_map(|(name, value)| (*name == exponent).then_some(*value))
                .flatten()
                .ok_or_else(|| self.error("missing mantissa exponent"))?;
            return exact_decimal(value, exponent)
                .map(|v| Value::String(v.to_string()))
                .ok_or_else(|| self.error("decimal cannot be represented exactly"));
        }
        if primitive.starts_with("uint") {
            u64::try_from(value)
                .map(Value::from)
                .map_err(|_| self.error("unsigned integer range"))
        } else {
            i64::try_from(value)
                .map(Value::from)
                .map_err(|_| self.error("signed integer range"))
        }
    }
    fn binary_float(&mut self, node: &Node) -> Result<Value, Error> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| Error::Configuration("binary float width"))?;
        let bits = u32::from_le_bytes(bytes);
        let nan = bits & 0x7f80_0000 == 0x7f80_0000 && bits & 0x007f_ffff != 0;
        if nan && node.attr("presence") == Some("optional") {
            return Ok(Value::Null);
        }
        super::float::exact(bits)
            .map(|decimal| Value::String(decimal.to_string()))
            .ok_or_else(|| self.error("binary float cannot be represented exactly"))
    }
    fn set_value(ty: &Node, value: i128) -> Result<Value, Error> {
        let mut names = Vec::new();
        let mut known = 0_i128;
        for choice in &ty.children {
            let bit = choice
                .attr("value")
                .and_then(|v| v.parse::<u32>().ok())
                .ok_or(Error::Configuration("set bit"))?;
            let mask = 1_i128
                .checked_shl(bit)
                .ok_or(Error::Configuration("set mask"))?;
            known |= mask;
            if value & mask != 0 {
                names.push(Value::String(
                    choice.attr("jsonValue").unwrap_or(&choice.name).into(),
                ));
            }
        }
        // A bit the schema does not list is reported by its number, as `value` states it.
        let unlisted = value & !known;
        names.extend(
            (0..i128::BITS)
                .filter(|bit| (unlisted >> bit) & 1 == 1)
                .map(|bit| Value::String(bit.to_string())),
        );
        Ok(Value::Array(names))
    }
    /// Read one message or group entry. A session logon reply names the API key, so what was
    /// read is zeroized when the rest is refused.
    pub(super) fn body(
        &mut self,
        nodes: &'a [Node],
        block: usize,
        scope: &mut Vec<(&'a str, Option<i8>)>,
        entry: bool,
    ) -> Result<Zeroized<Value>, Error> {
        let start = self.offset;
        let inherited = scope.len();
        let depth = self.path.len();
        let mut output = zeroized(Value::Object(Map::new()));
        for field in nodes.iter().filter(|n| n.kind == "field") {
            self.enter(field);
            let value = self.value(field, scope)?;
            if field.attr("type") == Some("exponent8") {
                let exponent = if value.is_null() {
                    None
                } else {
                    Some(
                        value
                            .as_i64()
                            .and_then(|value| i8::try_from(value).ok())
                            .ok_or_else(|| self.error("exponent range"))?,
                    )
                };
                scope.push((&field.name, exponent));
            } else {
                insert(self.schema, &mut output, field, value)?;
            }
            self.path.truncate(depth);
        }
        self.expecting = Expecting::Part("the block length of this schema version");
        let surplus = self
            .version
            .surplus(self.offset - start, block)
            .ok_or_else(|| self.error("unexpected fixed block length"))?;
        self.take(surplus)?;
        // Groups stand before all variable data, so the message does not say that one was
        // added, and its header is read as the first data. An empty optional element of a
        // group entry is common, and does not count as a sign of it.
        let mut first = true;
        for field in nodes.iter().filter(|n| n.kind != "field") {
            self.enter(field);
            let value = match field.kind.as_str() {
                "group" => self.group(field, scope)?,
                "data" => {
                    let value = self.data(field)?;
                    let empty = value.as_str() == Some("") || (value.is_null() && !entry);
                    self.displaced |= std::mem::take(&mut first) && empty;
                    value
                }
                _ => return Err(self.error("unknown schema field kind")),
            };
            insert(self.schema, &mut output, field, value)?;
            self.path.truncate(depth);
        }
        scope.truncate(inherited);
        Ok(output)
    }
    fn group(
        &mut self,
        field: &'a Node,
        scope: &mut Vec<(&'a str, Option<i8>)>,
    ) -> Result<Value, Error> {
        let dimensions = self
            .schema
            // SBE's XSD declares groupSizeEncoding as the default dimensionType.
            // See docs/invariant-audit.md for the protocol and venue schema citations.
            .type_node(field.attr("dimensionType").unwrap_or("groupSizeEncoding"))?;
        self.expecting = Expecting::Part("the length and count of its entries");
        let mut values = BTreeMap::new();
        for d in &dimensions.children {
            let primitive = d
                .attr("primitiveType")
                .ok_or(Error::Configuration("group dimension"))?;
            let width = primitive_size(primitive).ok_or(Error::Configuration("dimension width"))?;
            values.insert(d.name.as_str(), self.integer(primitive, width)?);
        }
        let block = values
            .get("blockLength")
            .and_then(|v| usize::try_from(*v).ok())
            .ok_or_else(|| self.error("group block width"))?;
        let count = values
            .get("numInGroup")
            .and_then(|v| usize::try_from(*v).ok())
            .ok_or_else(|| self.error("group count"))?;
        // blockLength covers fixed fields only. Binance declares groups made
        // entirely of nested groups or variable data, whose fixed width is zero.
        // Verify the declared width even for empty groups, then bound the count
        // using the fixed fields plus the variable fields' length headers.
        let mut expected_block = 0_usize;
        let mut minimum_entry = 0_usize;
        for node in &field.children {
            if node.attr("presence") == Some("constant") {
                continue;
            }
            let width = match node.kind.as_str() {
                "field" | "data" => self.schema.size(
                    node.attr("type")
                        .ok_or(Error::Configuration("group entry type"))?,
                )?,
                "group" => self
                    .schema
                    .size(node.attr("dimensionType").unwrap_or("groupSizeEncoding"))?,
                _ => return Err(Error::Configuration("group entry kind")),
            };
            if node.kind == "field" {
                expected_block = expected_block
                    .checked_add(width)
                    .ok_or(Error::Configuration("group fixed width overflow"))?;
            }
            minimum_entry = minimum_entry
                .checked_add(width)
                .ok_or(Error::Configuration("group entry width overflow"))?;
        }
        let surplus = self
            .version
            .surplus(expected_block, block)
            .ok_or_else(|| self.error("group block width"))?;
        let minimum_entry = minimum_entry
            .checked_add(surplus)
            .ok_or_else(|| self.error("group entry width overflow"))?;
        if minimum_entry == 0 {
            return Err(Error::Configuration("group entry has no encoded evidence"));
        }
        self.expecting = Expecting::Part("every entry that its count states");
        if count > (self.bytes.len() - self.offset) / minimum_entry {
            return Err(self.error("truncated group entries"));
        }
        (0..count)
            .map(|index| {
                self.path.push(Step::Entry(index));
                let mut entry = self.body(&field.children, block, scope, true)?;
                self.path.pop();
                Ok(entry.take())
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array)
    }
    fn data(&mut self, field: &Node) -> Result<Value, Error> {
        let name = field
            .attr("type")
            .ok_or(Error::Configuration("data type"))?;
        let embedded = name.to_ascii_lowercase().contains("messagedata");
        self.expecting = Expecting::Part(if embedded {
            "a complete message"
        } else {
            "complete UTF-8 text"
        });
        let ty = self.schema.type_node(name)?;
        let primitive = ty
            .children
            .first()
            .and_then(|n| n.attr("primitiveType"))
            .ok_or(Error::Configuration("data length type"))?;
        let width = primitive_size(primitive).ok_or(Error::Configuration("length width"))?;
        let length = self.integer(primitive, width)?;
        let length = usize::try_from(length).map_err(|_| self.error("data length range"))?;
        // Above the `id` of `WebSocketResponse`, Binance's schema file states that an integer
        // ID is converted to a string and a null ID to the empty string:
        // https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_6.xml
        let null_id = self.responds && field.name == "id";
        if length == 0 && (null_id || name.starts_with("optional")) {
            return Ok(Value::Null);
        }
        let bytes = self.take(length)?;
        if embedded {
            return match unlisted_filter(field, bytes, self.schema) {
                Some(value) => Ok(value),
                None => decode_nested(bytes, self.schema, None, self.ancestors.clone())
                    .map(|mut message| message.take())
                    .map_err(|error| self.within(error)),
            };
        }
        let text = std::str::from_utf8(bytes).map_err(|_| self.error("data UTF-8"))?;
        // A NUL is never venue text. It is a zero byte in the header of an unknown group that
        // was read as this text. A header without one, such as FIX's one-byte block length
        // and count, is not told from a text here.
        if self.version == Version::Newer && text.contains('\0') {
            return Err(self.error("unknown element before known data"));
        }
        Ok(Value::String(text.into()))
    }
}
/// An enumerated value this schema does not list, as the number or character the venue
/// sent, which is how a schema states its values. A boolean has no third value to report.
fn unlisted_value(name: &str, primitive: &str, value: i128) -> Option<Value> {
    if name == "boolEnum" {
        return None;
    }
    if primitive == "char" {
        return u8::try_from(value)
            .ok()
            .filter(u8::is_ascii_graphic)
            .map(|byte| Value::String(char::from(byte).into()));
    }
    Some(Value::String(value.to_string()))
}
/// The message a schema version sends in place of one that only a later schema has.
const NON_REPRESENTABLE: &str = "NonRepresentableMessage";

/// A filter or execution rule of a kind this schema does not have: a template that a newer
/// version added, or, in any version, the message that
/// [stands in for it](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support)
/// when only a later schema ID has it. It is one of a list of independent facts, so it is
/// reported under the name the schemas give a value they cannot represent, with its
/// template, and the rest of the list stays readable. Either one anywhere else, such as in
/// place of an order reply, is refused.
fn unlisted_filter(field: &Node, bytes: &[u8], schema: &Schema) -> Option<Value> {
    let kind = match field.name.as_str() {
        "filter" => "filterType",
        "rule" => "ruleType",
        _ => return None,
    };
    let (header, body) = bytes.split_first_chunk::<8>()?;
    let [block, template, id, version] =
        [0, 2, 4, 6].map(|at| u16::from_le_bytes([header[at], header[at + 1]]));
    let compatible = Version::compatible((schema.id, schema.version), (id, version))?;
    let unlisted = match schema.messages.get(&template) {
        None => compatible == Version::Newer,
        Some(node) => node.name == NON_REPRESENTABLE,
    };
    let whole = match compatible {
        Version::Newer => body.len() >= usize::from(block),
        // Only the stand-in gets here, and the pinned schema gives it no content.
        Version::Pinned => block == 0 && body.is_empty(),
    };
    (unlisted && whole)
        .then(|| serde_json::json!({kind: "NON_REPRESENTABLE", "templateId": template}))
}
fn enum_value(name: &str, value: &Node) -> Option<Value> {
    if name == "boolEnum" {
        match value.attr("value")? {
            "0" => Some(Value::Bool(false)),
            "1" => Some(Value::Bool(true)),
            _ => None,
        }
    } else {
        Some(Value::String(
            value.attr("jsonValue").unwrap_or(&value.name).into(),
        ))
    }
}
pub(super) fn exact_decimal(mantissa: i128, exponent: i8) -> Option<Decimal> {
    if mantissa == 0 {
        return Some(Decimal::ZERO);
    }
    let mut mantissa = mantissa;
    let mut scale = u32::from(exponent.unsigned_abs());
    if exponent > 0 {
        return Decimal::try_from_i128_with_scale(mantissa, 0)
            .ok()?
            .checked_mul(Decimal::try_from_i128_with_scale(10_i128.checked_pow(scale)?, 0).ok()?);
    }
    while scale > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        scale -= 1;
    }
    Decimal::try_from_i128_with_scale(mantissa, scale).ok()
}
fn insert(schema: &Schema, output: &mut Value, node: &Node, mut value: Value) -> Result<(), Error> {
    if value.is_null()
        && let Some(default) = node.attr("jsonDefaultValue")
    {
        let ty = schema.type_node(
            node.attr("type")
                .ok_or(Error::Configuration("default field type"))?,
        )?;
        // jsonDefaultValue is a schema attribute in the field's vocabulary,
        // including unquoted NONE and empty optional strings. Its type decides
        // the projection; a failed numeric parse never becomes text.
        value = if node.kind == "data"
            && ty
                .children
                .iter()
                .any(|child| child.attr("characterEncoding") == Some("UTF-8"))
        {
            Value::String(default.into())
        } else if node.attr("exponent").is_some() {
            Decimal::from_str_exact(default)
                .map_err(|_| Error::Configuration("declared decimal default"))?;
            Value::String(default.into())
        } else {
            serde_json::from_str(default)
                .map_err(|_| Error::Configuration("declared default value"))?
        };
    }
    let path = node.attr("jsonPath").unwrap_or(&node.name);
    if path == ".." {
        *output = value;
        return Ok(());
    }
    if path == "[]" {
        if output.is_object() {
            *output = Value::Array(Vec::new());
        }
        output
            .as_array_mut()
            .ok_or(Error::Configuration("schema array projection"))?
            .push(value);
        return Ok(());
    }
    let mut object = output;
    let components: Vec<_> = path.split('.').collect();
    for (i, key) in components.iter().enumerate() {
        let map = object
            .as_object_mut()
            .ok_or(Error::Configuration("schema object projection"))?;
        if i == components.len() - 1 {
            map.insert((*key).into(), value);
            return Ok(());
        }
        object = map
            .entry((*key).to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    Ok(())
}
pub(super) fn decode_value(bytes: &[u8], schema: &Schema) -> Result<Zeroized<Value>, Error> {
    decode_nested(bytes, schema, None, vec![])
}
/// Read a message's header: the reader behind it, the stated block length and the message's
/// description.
pub(super) fn open<'a>(
    bytes: &'a [u8],
    schema: &'a Schema,
    ancestors: Vec<u16>,
) -> Result<(Reader<'a>, usize, &'a Node), Error> {
    let mut r = Reader {
        bytes,
        offset: 0,
        path: Vec::new(),
        expecting: Expecting::Part("a message header"),
        schema,
        stated: schema.version,
        version: Version::Pinned,
        displaced: false,
        template: None,
        ancestors,
        responds: false,
        starts: None,
    };
    let block = usize::try_from(r.integer("uint16", 2)?).map_err(|_| r.error("root width"))?;
    let template = u16::try_from(r.integer("uint16", 2)?).map_err(|_| r.error("template range"))?;
    let id = u16::try_from(r.integer("uint16", 2)?).map_err(|_| r.error("schema range"))?;
    let version = u16::try_from(r.integer("uint16", 2)?).map_err(|_| r.error("version range"))?;
    r.template = Some(template);
    // API ErrorResponse100.data may contain CancelReplace307, whose failure
    // legs may themselves contain ErrorResponse100 (official schema comments).
    // Permit that finite repetition once; every other repeated template is a
    // cycle. The pinned finite template set bounds nesting without a depth guess.
    let partial_error_leg = schema.id == 3
        && template == 100
        && r.ancestors.last() == Some(&307)
        && r.ancestors.iter().filter(|id| **id == 100).count() == 1;
    if r.ancestors.contains(&template) && !partial_error_leg {
        r.expecting = Expecting::Part("a message that does not contain itself");
        return Err(r.error("recursive binary envelope"));
    }
    r.ancestors.push(template);
    let pinned = (schema.id, schema.version);
    let Some(compatible) = Version::compatible(pinned, (id, version)) else {
        return Err(Error::BinaryDecode {
            schema_id: Some(id),
            version: Some(version),
            template_id: Some(template),
            offset: 0,
            reason: "unsupported binary schema",
            malformed: Some(Box::new(malformed_field(
                REPLY,
                "the pinned schema, in its pinned version or a newer one",
            ))),
        });
    };
    r.version = compatible;
    r.stated = version;
    r.expecting = Expecting::Part("a message that the pinned schema describes");
    let node = schema
        .messages
        .get(&template)
        .ok_or_else(|| r.error("unknown binary template"))?;
    if node.name == NON_REPRESENTABLE {
        return Err(r.error("venue non-representable response"));
    }
    r.responds = node.name == RESPONSE;
    Ok((r, block, node))
}
/// Decode a message. `starts` is given for a FIX message, and takes the offset of each field.
fn decode_nested(
    bytes: &[u8],
    schema: &Schema,
    starts: Option<&mut Vec<usize>>,
    ancestors: Vec<u16>,
) -> Result<Zeroized<Value>, Error> {
    let (mut r, block, node) = open(bytes, schema, ancestors)?;
    let fix = starts.is_some();
    let (seq, time) = if fix {
        r.expecting = Expecting::Part("a message header");
        (Some(r.integer("uint32", 4)?), Some(r.integer("int64", 8)?))
    } else {
        (None, None)
    };
    r.starts = fix.then(Vec::new);
    let mut value = r.body(&node.children, block, &mut Vec::new(), false)?;
    if let (Some(starts), Some(read)) = (starts, r.starts.take()) {
        *starts = read;
    }
    r.expecting = Expecting::Part("the end of the message");
    // What a newer version appends after the known elements stays unread.
    if r.offset != bytes.len() {
        if r.version == Version::Pinned {
            return Err(r.error("trailing binary bytes"));
        }
        if r.displaced {
            return Err(r.error("unknown element before known data"));
        }
    }
    if fix {
        let map = value
            .as_object_mut()
            .ok_or_else(|| r.error("FIX message shape"))?;
        map.insert(
            "MsgSeqNum".into(),
            Value::from(
                u32::try_from(seq.ok_or_else(|| r.error("missing sequence"))?)
                    .map_err(|_| r.error("sequence range"))?,
            ),
        );
        map.insert(
            "SendingTime".into(),
            Value::from(
                i64::try_from(time.ok_or_else(|| r.error("missing timestamp"))?)
                    .map_err(|_| r.error("timestamp range"))?,
            ),
        );
        map.insert(
            "MsgType".into(),
            Value::String(
                node.attr("semanticType")
                    .ok_or(Error::Configuration("FIX message kind"))?
                    .into(),
            ),
        );
    } else if node.name == RESPONSE
        && value
            .get("status")
            .and_then(Value::as_u64)
            .is_some_and(|s| s >= 400)
    {
        let map = value
            .as_object_mut()
            .ok_or_else(|| r.error("WebSocket response shape"))?;
        if let Some(error) = map.remove(RESULT) {
            map.insert("error".into(), error);
        }
    }
    if !fix {
        api_projection(&node.name, &mut value, |reason, field, expected| {
            let mut error = r.error(reason);
            if let Error::BinaryDecode { malformed, .. } = &mut error {
                *malformed = Some(Box::new(malformed_field(field, expected)));
            }
            error
        })?;
    }
    Ok(value)
}
/// Give a decoded message the shape its documented JSON has. `refuse` builds the error for
/// a message that does not fit that shape, from a reason, the field at fault and what it had
/// to be: the message is lost, and its socket is not.
fn api_projection(
    name: &str,
    value: &mut Value,
    refuse: impl Fn(&'static str, &'static str, &'static str) -> Error,
) -> Result<(), Error> {
    match name {
        "WebSocketSessionSubscriptionsResponse" => {
            *value = value
                .get_mut("subscriptions")
                .filter(|v| v.is_array())
                .ok_or_else(|| refuse("subscription list shape", "subscriptions", "an array"))?
                .take();
        }
        "CancelOpenOrdersResponse" => {
            for row in value
                .as_array_mut()
                .ok_or_else(|| refuse("cancel-all array", REPLY, "an array"))?
            {
                *row = row
                    .get_mut("response")
                    .ok_or_else(|| refuse("cancel-all member", "response", "a required field"))?
                    .take();
            }
        }
        "OrderAmendKeepPriorityResponse" => project_amend(value, &refuse)?,
        _ => {}
    }
    if name == "KlinesResponse" {
        let rows = value
            .as_array_mut()
            .ok_or_else(|| refuse("kline shape", REPLY, "an array"))?;
        for row in rows {
            row.as_array_mut()
                .ok_or_else(|| refuse("kline row", REPLY, "an array of arrays"))?
                .push(Value::Null);
        }
    }
    let event = match name {
        "AllocationReportEvent" => "allocationReport",
        "BalanceUpdateEvent" => "balanceUpdate",
        "EventStreamTerminatedEvent" => "eventStreamTerminated",
        "ExecutionReportEvent" => "executionReport",
        "ExternalLockUpdateEvent" => "externalLockUpdate",
        "ListStatusEvent" => "listStatus",
        "OutboundAccountPositionEvent" => "outboundAccountPosition",
        "ServerShutdownEvent" => "serverShutdown",
        _ => return Ok(()),
    };
    let map = value
        .as_object_mut()
        .ok_or_else(|| refuse("event shape", REPLY, "an object"))?;
    map.insert("e".into(), Value::String(event.into()));
    if let Some(subscription) = map.remove("subscriptionId") {
        *value = serde_json::json!({"subscriptionId":subscription,"event":value.take()});
    }
    Ok(())
}
// Template317 encodes order fields flat and an optional list-status group,
// while both documented JSON APIs use amendedOrder and one listStatus object.
fn project_amend(
    value: &mut Value,
    refuse: impl Fn(&'static str, &'static str, &'static str) -> Error,
) -> Result<(), Error> {
    let Value::Object(mut fields) = value.take() else {
        return Err(refuse("amend shape", REPLY, "an object"));
    };
    let statuses = fields
        .remove("listStatus")
        .ok_or_else(|| refuse("amend list-status group", "listStatus", "a required field"))?;
    let Value::Array(mut statuses) = statuses else {
        return Err(refuse("amend list-status array", "listStatus", "an array"));
    };
    if statuses.len() > 1 {
        return Err(refuse(
            "amend list-status cardinality",
            "listStatus",
            "at most one entry",
        ));
    }
    let mut result = Map::new();
    for key in ["transactTime", "executionId"] {
        result.insert(
            key.into(),
            fields
                .remove(key)
                .ok_or_else(|| refuse("amend root identity", key, "a required field"))?,
        );
    }
    // Only this template defines relatedOrders, so the reply model types it beside the order.
    if let Some(related) = fields.remove("relatedOrders") {
        result.insert("relatedOrders".into(), related);
    }
    result.insert("amendedOrder".into(), Value::Object(fields));
    if let Some(status) = statuses.pop() {
        result.insert("listStatus".into(), status);
    }
    *value = Value::Object(result);
    Ok(())
}
pub(crate) fn decode_api_value(bytes: &[u8]) -> Result<Value, Error> {
    decode_value(bytes, api_schema()?).map(|mut value| value.take())
}
/// Decode a FIX message, and say where each of its fields starts. The offsets stand in the
/// order of the schema, group entry by group entry, and count from the message header.
pub(crate) fn decode_fix_value(bytes: &[u8]) -> Result<(Zeroized<Value>, Vec<usize>), Error> {
    let mut starts = Vec::new();
    let value = decode_nested(bytes, fix_schema()?, Some(&mut starts), vec![])?;
    Ok((value, starts))
}
pub(crate) fn fix_node(template: u16) -> Result<&'static Node, Error> {
    fix_schema()?
        .messages
        .get(&template)
        .ok_or(Error::Configuration("FIX binary template"))
}

/// Decode production Spot API schema 3:6, or a newer version of schema 3, into a native
/// response model. All wire decimals are projected as exact decimal strings before model
/// deserialization; timestamps retain the SBE schema's microseconds. No float is used.
///
/// What a newer version appends to a block or a message is skipped; `docs/core-protocols.md`
/// lists the changes that cannot be detected. An enumerated value or set bit that 3:6 does
/// not list arrives as its number in decimal text, such as `OrderStatus::Unknown("12")`, and
/// a filter of a kind that 3:6 does not have as the filter's `Unknown`.
///
/// # Errors
/// Returns [`Error::BinaryDecode`], which names the field at fault and the type expected
/// there. Refuses malformed/truncated records, another schema, an older version, unknown
/// templates, a newer message whose first variable data is empty while unread bytes remain,
/// because an unknown group may have been read as that data, a non-representable message
/// other than a filter or execution rule, numeric overflow, and native model mismatch.
pub fn decode_api<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let schema = api_schema()?;
    let value = decode_value(bytes, schema)?;
    T::deserialize(&**value).or_else(|_| {
        let (mut reader, ..) = open(bytes, schema, Vec::new())?;
        reader.offset = bytes.len();
        let mut error = reader.error("native API model mismatch");
        if let Error::BinaryDecode { malformed, .. } = &mut error {
            *malformed = Some(Box::new(refused_reply::<T>(&value)));
        }
        Err(error)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "synthetic parser invariant assertions")]
mod tests {
    use super::*;

    #[test]
    fn requests_ask_for_the_schema_the_decoder_reads() {
        let schema = api_schema().unwrap();
        assert_eq!(API_SCHEMA_ID, schema.id.to_string());
        assert_eq!(API_SCHEMA_VERSION, schema.version.to_string());
        assert_eq!(
            API_SCHEMA_PIN,
            format!("{API_SCHEMA_ID}:{API_SCHEMA_VERSION}")
        );
    }

    /// The key is the last field, so bytes that do not belong there refuse the reply once the key
    /// is read.
    #[test]
    fn a_session_logon_reply_is_held_in_zeroizing_storage() {
        use crate::core::zeroized::assert_zeroized_on_drop;
        use zeroize::Zeroize as _;
        let schema = api_schema().unwrap();
        let mut bytes: Vec<u8> = [26_u16, 51, 3, 6]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        bytes.extend_from_slice(&1_i64.to_le_bytes());
        bytes.extend_from_slice(&1_i64.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&1_i64.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&7_u16.to_le_bytes());
        bytes.extend_from_slice(b"api-key");
        let mut reply = decode_value(&bytes, schema).unwrap();
        assert_eq!(reply["apiKey"], "api-key");
        assert_zeroized_on_drop(&reply);
        reply.zeroize();
        assert_eq!(reply["apiKey"], "");
        let (mut reader, block, node) = open(&bytes, schema, Vec::new()).unwrap();
        let read = reader.body(&node.children, block, &mut Vec::new(), false);
        assert_zeroized_on_drop(&read.unwrap());
        bytes.push(0);
        assert!(matches!(
            decode_value(&bytes, schema),
            Err(Error::BinaryDecode {
                reason: "trailing binary bytes",
                ..
            })
        ));
    }

    #[test]
    fn nested_exponents_shadow_without_leaking_into_sibling_groups() {
        let schema = Schema::load(
            r#"{"schema":{"kind":"schema","id":"3","version":"6","children":[
            {"kind":"types","children":[
                {"kind":"type","name":"exponent8","primitiveType":"int8"},
                {"kind":"type","name":"mantissa64","primitiveType":"int64"},
                {"kind":"composite","name":"groupSizeEncoding","children":[
                    {"kind":"type","name":"blockLength","primitiveType":"uint16"},
                    {"kind":"type","name":"numInGroup","primitiveType":"uint16"}
                ]}
            ]},
            {"kind":"message","name":"Scope","id":"1","children":[
                {"kind":"field","name":"priceExponent","type":"exponent8"},
                {"kind":"group","name":"children","children":[
                    {"kind":"field","name":"priceExponent","type":"exponent8"},
                    {"kind":"field","name":"price","type":"mantissa64","exponent":"priceExponent"}
                ]},
                {"kind":"group","name":"siblings","children":[
                    {"kind":"field","name":"price","type":"mantissa64","exponent":"priceExponent"}
                ]}
            ]}
        ]}}"#,
        )
        .unwrap();
        let mut bytes = [1_u16, 1, 3, 6]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        bytes.push((-2_i8).cast_unsigned());
        bytes.extend_from_slice(&9_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        for exponent in [-3_i8, -1] {
            bytes.push(exponent.cast_unsigned());
            bytes.extend_from_slice(&1234_i64.to_le_bytes());
        }
        bytes.extend_from_slice(&8_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1234_i64.to_le_bytes());
        assert_eq!(
            **decode_value(&bytes, &schema).unwrap(),
            serde_json::json!({
                "children": [{"price":"1.234"}, {"price":"123.4"}],
                "siblings": [{"price":"12.34"}]
            })
        );
    }

    #[test]
    fn absent_optional_exponents_remain_absent_when_the_mantissa_is_null() {
        let schema = Schema::load(r#"{"schema":{"kind":"schema","id":"3","version":"6","children":[
            {"kind":"types","children":[
                {"kind":"type","name":"exponent8","primitiveType":"int8"},
                {"kind":"type","name":"mantissa64","primitiveType":"int64"}
            ]},
            {"kind":"message","name":"Optional","id":"1","children":[
                {"kind":"field","name":"exponent","type":"exponent8","presence":"optional"},
                {"kind":"field","name":"price","type":"mantissa64","exponent":"exponent","presence":"optional"}
            ]}
        ]}}"#).unwrap();
        let mut bytes = [9_u16, 1, 3, 6]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        bytes.push(i8::MIN.cast_unsigned());
        bytes.extend_from_slice(&i64::MIN.to_le_bytes());
        assert_eq!(
            **decode_value(&bytes, &schema).unwrap(),
            serde_json::json!({"price":null})
        );
        bytes[9..].copy_from_slice(&1_i64.to_le_bytes());
        assert!(matches!(
            decode_value(&bytes, &schema),
            Err(Error::BinaryDecode {
                reason: "missing mantissa exponent",
                ..
            })
        ));
    }

    #[test]
    fn values_the_schema_does_not_list_are_reported_as_the_venue_sent_them() {
        let schema = Schema::load(
            r#"{"schema":{"kind":"schema","id":"3","version":"6","children":[
            {"kind":"types","children":[
                {"kind":"enum","name":"status","encodingType":"uint8","children":[
                    {"kind":"validValue","name":"New","jsonValue":"NEW","value":"0"}
                ]},
                {"kind":"enum","name":"side","encodingType":"char","children":[
                    {"kind":"validValue","name":"Buy","jsonValue":"BUY","value":"1"}
                ]},
                {"kind":"enum","name":"boolEnum","encodingType":"uint8","children":[
                    {"kind":"validValue","name":"False","value":"0"},
                    {"kind":"validValue","name":"True","value":"1"}
                ]},
                {"kind":"set","name":"modes","encodingType":"uint64","children":[
                    {"kind":"choice","name":"Maker","jsonValue":"MAKER","value":"1"}
                ]}
            ]},
            {"kind":"message","name":"Values","id":"1","children":[
                {"kind":"field","name":"status","type":"status"},
                {"kind":"field","name":"side","type":"side"},
                {"kind":"field","name":"flag","type":"boolEnum"},
                {"kind":"field","name":"modes","type":"modes"}
            ]}
        ]}}"#,
        )
        .unwrap();
        let decode = |status: u8, side: u8, flag: u8, modes: u64| {
            let mut bytes = [11_u16, 1, 3, 7].map(u16::to_le_bytes).concat();
            bytes.extend([status, side, flag]);
            bytes.extend(modes.to_le_bytes());
            decode_value(&bytes, &schema).map(|mut value| value.take())
        };
        assert_eq!(
            decode(0, b'1', 1, 0b10).unwrap(),
            serde_json::json!({"status":"NEW","side":"BUY","flag":true,"modes":["MAKER"]})
        );
        assert_eq!(
            decode(12, b'Z', 0, 1 << 63 | 0b110).unwrap(),
            serde_json::json!({"status":"12","side":"Z","flag":false,"modes":["MAKER","2","63"]})
        );
        for refused in [decode(0, 0xe9, 0, 0), decode(0, b'1', 2, 0)] {
            assert!(matches!(
                refused,
                Err(Error::BinaryDecode {
                    version: Some(7),
                    reason: "unknown binary enum value",
                    ..
                })
            ));
        }
    }

    #[test]
    fn amend_projection_moves_the_owned_order_and_single_list_status() {
        let mut value = serde_json::json!({
            "transactTime": 123,
            "executionId": 42,
            "symbol": "BTCUSDT",
            "listStatus": [{"listClientOrderId":"list-1"}],
            "relatedOrders": [{"orderId":9}]
        });
        let symbol = value["symbol"].as_str().unwrap().as_ptr();
        let list = value["listStatus"][0]["listClientOrderId"]
            .as_str()
            .unwrap()
            .as_ptr();
        let refuse = |reason, _: &'static str, _: &'static str| Error::BinaryDecode {
            schema_id: None,
            version: None,
            template_id: None,
            offset: 0,
            reason,
            malformed: None,
        };
        project_amend(&mut value, refuse).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "transactTime":123,
                "executionId":42,
                "amendedOrder":{"symbol":"BTCUSDT"},
                "listStatus":{"listClientOrderId":"list-1"},
                "relatedOrders":[{"orderId":9}]
            })
        );
        assert_eq!(
            value["amendedOrder"]["symbol"].as_str().unwrap().as_ptr(),
            symbol
        );
        assert_eq!(
            value["listStatus"]["listClientOrderId"]
                .as_str()
                .unwrap()
                .as_ptr(),
            list
        );
        let mut invalid = serde_json::json!({"listStatus":[{},{}]});
        assert!(matches!(
            project_amend(&mut invalid, refuse),
            Err(Error::BinaryDecode {
                reason: "amend list-status cardinality",
                ..
            })
        ));
    }

    #[test]
    fn schema_defaults_preserve_text_and_refuse_malformed_numbers() {
        let schema = api_schema().unwrap();
        let report = schema.messages.get(&603).unwrap();
        let original = report
            .children
            .iter()
            .find(|node| node.name == "origClientOrderId")
            .unwrap();
        let mut output = serde_json::json!({});
        insert(schema, &mut output, original, Value::Null).unwrap();
        assert_eq!(output["C"], "");

        let mut timestamp = report
            .children
            .iter()
            .find(|node| node.name == "orderCreationTime")
            .unwrap()
            .clone();
        insert(schema, &mut output, &timestamp, Value::Null).unwrap();
        assert_eq!(output["O"], -1);
        timestamp
            .attrs
            .insert("jsonDefaultValue".into(), "NONE".into());
        assert!(matches!(
            insert(schema, &mut output, &timestamp, Value::Null),
            Err(Error::Configuration("declared default value"))
        ));
        let mut quantity = report
            .children
            .iter()
            .find(|node| node.name == "origQty")
            .unwrap()
            .clone();
        quantity.attrs.insert(
            "jsonDefaultValue".into(),
            "0.00000000000000000000000000001".into(),
        );
        assert!(matches!(
            insert(schema, &mut output, &quantity, Value::Null),
            Err(Error::Configuration("declared decimal default"))
        ));
    }
}
