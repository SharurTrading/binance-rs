// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{ClientId, CompId, Timestamp, WireId};
use crate::core_trading::spot::sbe::schema::Node;
use crate::{Asset, Decimal, Error, Outcome, SensitiveString, Symbol};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

/// Provider session role, with separate messages and limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Role {
    /// Order entry and execution delivery.
    OrderEntry,
    /// Execution delivery, delayed one second at the venue.
    DropCopy,
    /// Market subscriptions and instrument metadata.
    MarketData,
}
/// Native FIX value; financial meanings remain separate and unrounded.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// Price in quote asset units.
    Price(Decimal),
    /// Quantity in the field's documented asset units.
    Quantity(Decimal),
    /// Native amount (including commission).
    Amount(Decimal),
    /// Other exact fixed-point provider value.
    Decimal(Decimal),
    /// Signed provider integer.
    Integer(i64),
    /// Unsigned count or sequence.
    Unsigned(u64),
    /// Native FIX SBE receive-window duration; ASCII FIX uses decimal milliseconds.
    DurationMicros(u64),
    /// Native boolean.
    Boolean(bool),
    /// Provider UTC timestamp.
    Timestamp(Timestamp),
    /// Caller-owned client/list/subscription ID.
    ClientId(ClientId),
    /// Provider-assigned opaque identity.
    Id(WireId),
    /// Native symbol; assets come from instrument definitions.
    Symbol(Symbol),
    /// Native asset, including commission currency.
    Asset(Asset),
    /// Native enumeration wire code, including future response codes.
    Code(String),
    /// Free-form text is redacted and zeroized.
    Text(SensitiveString),
    /// An identity that a received message states in a form its type refuses, exactly as sent,
    /// like [`StatedIdentity::Unreadable`](crate::StatedIdentity::Unreadable) on the user
    /// streams. The text can be empty, which is not the same as an absent field.
    /// `docs/core-protocols.md` lists the fields. A request refuses this value.
    Unreadable(SensitiveString),
    /// Repeating group entries in source order.
    Group(Vec<Fields>),
}
/// A native tag and decoded value, preserving original field order.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Field {
    /// Exact native tag number, including future tags.
    pub tag: u32,
    /// Official field name, absent for unknown tags.
    pub name: Option<String>,
    /// Typed value. Unknown future field text remains redacted.
    pub value: Value,
}
/// Validated fields; callers cannot bypass dictionary/type validation.
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    pub(super) role: Role,
    pub(super) values: Vec<Field>,
}
impl Fields {
    /// Start an empty set for the intended native session role.
    #[must_use]
    pub fn new(role: Role) -> Self {
        Self {
            role,
            values: Vec::new(),
        }
    }
    /// Set a known native field. Groups own their entries and preserve order.
    ///
    /// # Errors
    /// Refuses unknown names, duplicate tags, wrong types, invalid enums and
    /// characters that would alter framing. A refused value is an [`Error::FixField`] with
    /// its tag. Required fields are checked by `build`.
    pub fn with(mut self, name: &str, value: Value) -> Result<Self, Error> {
        let dict = dictionary(self.role)?;
        let meta = dict
            .fields
            .get(name)
            .ok_or(Error::Validation("unknown FIX field"))?;
        let tag = tag(meta)?;
        if self.values.iter().any(|f| f.tag == tag) {
            return Err(Error::Validation("duplicate FIX field"));
        }
        validate_value(meta, &value, true)?;
        self.values.push(Field {
            tag,
            name: Some(name.into()),
            value,
        });
        Ok(self)
    }
    /// Inspect a named native value without converting quantities or assets. A field that the
    /// dictionary does not know has no name; [`Self::fields`] holds it.
    #[must_use]
    pub fn field_value(&self, name: &str) -> Option<&Value> {
        self.values
            .iter()
            .find(|f| f.name.as_deref() == Some(name))
            .map(|f| &f.value)
    }
    /// Alias for response/group lookup.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.field_value(name)
    }
    /// Lookup a named native response field.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.get(name)
    }
    /// All accepted fields in original source order. A tag that the dictionary does not know
    /// stands here as often as it was sent.
    #[must_use]
    pub fn fields(&self) -> &[Field] {
        &self.values
    }
}
/// Native header; sequence numbers roll over to zero at the documented maximum.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Header {
    /// Source session component.
    pub sender: Option<CompId>,
    /// Destination session component.
    pub target: Option<CompId>,
    /// Exact native sequence.
    pub sequence: u32,
    /// Sending timestamp in microseconds.
    pub sending_time: Timestamp,
}
impl Header {
    /// Build a native client header targeting the Spot FIX service.
    ///
    /// # Errors
    /// Returns an error if the fixed provider target cannot be validated.
    pub fn request(sender: CompId, sequence: u32, sending_time: Timestamp) -> Result<Self, Error> {
        Ok(Self {
            sender: Some(sender),
            target: Some(CompId::new("SPOT")?),
            sequence,
            sending_time,
        })
    }
}
/// Native decoded response and its exact header.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Message {
    /// Provider session header.
    pub header: Header,
    /// Native message kind (35), including future kinds.
    pub kind: WireId,
    /// Source-ordered fields. Free-form unknown evidence is redacted.
    pub body: Fields,
}
impl Message {
    /// Lookup a native field.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.body.get(name)
    }
    /// Execution evidence from this record only. Partial cancel/replace operations
    /// still require both legs; no single receipt completes the other leg.
    ///
    /// A venue error code is never overruled by an accept-shaped status pair. A
    /// documented definitive code is a rejection the venue did send; any other
    /// non-zero code leaves the outcome unknown, and an undocumented value is
    /// never read as acceptance.
    #[must_use]
    pub fn outcome(&self) -> Outcome {
        let code = match self.field("ErrorCode") {
            Some(Value::Integer(v)) => Some(*v),
            _ => None,
        };
        if let Some(code) = code
            && code != 0
        {
            return if crate::core_trading::spot::validation::definitive_code(code) {
                Outcome::Rejected
            } else {
                Outcome::Unknown
            };
        }
        if self.kind.as_str() == "8" {
            let status = match self.field("OrdStatus") {
                Some(Value::Code(s)) => s.as_str(),
                _ => return Outcome::Unknown,
            };
            let execution = match self.field("ExecType") {
                Some(Value::Code(s)) => s.as_str(),
                _ => return Outcome::Unknown,
            };
            return match (execution, status) {
                ("0", "0") | ("4", "4") | ("5", "0" | "1") | ("F", "1" | "2") => Outcome::Accepted,
                ("8", "8") => Outcome::Rejected,
                _ => Outcome::Unknown,
            };
        }
        // Only an ExecutionReport carries execution evidence; other kinds have none.
        Outcome::Unknown
    }
}
#[derive(Deserialize)]
struct Snapshot {
    schema: Node,
}
/// Message type of `ListStatus <N>`.
const LIST_STATUS: &str = "N";
/// `Text`, `OrdRejReason` and `ErrorCode`, which the
/// [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#liststatus) lists
/// for the message itself. The dictionary and the binary schema list them only for its orders.
/// None is required of an order, so taking them in either place hides no wrong count.
const LIST_STATUS_REJECTION: [u32; 3] = [58, 103, 25016];
/// Dictionary rules compiled once, including nested repeating-group boundaries.
#[derive(Default)]
pub(super) struct Rules {
    pub entries: Vec<Rule>,
    allowed: BTreeSet<u32>,
    /// Every field of the repeating groups at this level, those of nested groups included.
    grouped: BTreeSet<u32>,
}
impl Rules {
    /// Whether the field belongs to a repeating group here and not to this level itself.
    fn only_in_group(&self, tag: u32) -> bool {
        self.grouped.contains(&tag) && !self.allowed.contains(&tag)
    }
    /// Whether the field belongs to this level or to a repeating group in it.
    fn holds(&self, tag: u32) -> bool {
        self.allowed.contains(&tag) || self.grouped.contains(&tag)
    }
    /// The tags of the fields that a message, or every entry of a group, has to hold.
    fn required(&self) -> impl Iterator<Item = u32> {
        self.entries.iter().filter(|r| r.required).map(|r| r.tag)
    }
}
pub(super) struct Rule {
    pub name: String,
    tag: u32,
    pub required: bool,
    pub group: Option<Rules>,
}
pub(super) struct Dictionary {
    pub fields: BTreeMap<String, Node>,
    pub by_tag: BTreeMap<u32, String>,
    pub messages: BTreeMap<String, Rules>,
}
impl Dictionary {
    fn load(raw: &str) -> Result<Self, Error> {
        let root = serde_json::from_str::<Snapshot>(raw)
            .map_err(|_| Error::Configuration("FIX dictionary"))?
            .schema;
        let mut d = Self {
            fields: BTreeMap::new(),
            by_tag: BTreeMap::new(),
            messages: BTreeMap::new(),
        };
        let mut components = BTreeMap::new();
        let mut messages = BTreeMap::new();
        for n in root.children {
            for child in n.children {
                match n.kind.as_str() {
                    "fields" => {
                        d.by_tag.insert(tag(&child)?, child.name.clone());
                        d.fields.insert(child.name.clone(), child);
                    }
                    "messages" => {
                        messages.insert(
                            child
                                .attr("msgtype")
                                .ok_or(Error::Configuration("FIX kind"))?
                                .to_owned(),
                            child,
                        );
                    }
                    "components" => {
                        components.insert(child.name.clone(), child);
                    }
                    _ => (),
                }
            }
        }
        for (kind, message) in messages {
            let mut rules = d.compile(&message.children, &components, true)?;
            if kind == LIST_STATUS {
                rules.allowed.extend(LIST_STATUS_REJECTION);
            }
            d.messages.insert(kind, rules);
        }
        Ok(d)
    }
    fn compile(
        &self,
        nodes: &[Node],
        components: &BTreeMap<String, Node>,
        required: bool,
    ) -> Result<Rules, Error> {
        let mut result = Rules::default();
        for node in nodes {
            let required = required && node.attr("required") == Some("Y");
            if node.kind == "component" {
                let component = components
                    .get(&node.name)
                    .ok_or(Error::Configuration("FIX component"))?;
                let nested = self.compile(&component.children, components, required)?;
                result.entries.extend(nested.entries);
                result.allowed.extend(nested.allowed);
                result.grouped.extend(nested.grouped);
            } else {
                let meta = self
                    .fields
                    .get(&node.name)
                    .ok_or(Error::Configuration("FIX rule field"))?;
                let tag = tag(meta)?;
                result.allowed.insert(tag);
                let group = if node.kind == "group" {
                    let group = self.compile(&node.children, components, true)?;
                    result.grouped.extend(&group.allowed);
                    result.grouped.extend(&group.grouped);
                    Some(group)
                } else {
                    None
                };
                result.entries.push(Rule {
                    name: node.name.clone(),
                    tag,
                    required,
                    group,
                });
            }
        }
        Ok(result)
    }
}
static OE: OnceLock<Result<Dictionary, Error>> = OnceLock::new();
static MD: OnceLock<Result<Dictionary, Error>> = OnceLock::new();
pub(super) fn dictionary(role: Role) -> Result<&'static Dictionary, Error> {
    let (owner, raw) = if role == Role::MarketData {
        (&MD, include_str!("../../../../schema/spot/fix-md.json"))
    } else {
        (&OE, include_str!("../../../../schema/spot/fix-oe.json"))
    };
    owner
        .get_or_init(|| Dictionary::load(raw))
        .as_ref()
        .map_err(|_| Error::Configuration("FIX dictionary snapshot"))
}
/// The tag of a field that this client names itself.
pub(super) fn native_tag(role: Role, name: &str) -> Result<u32, Error> {
    let meta = dictionary(role)?.fields.get(name);
    tag(meta.ok_or(Error::Configuration("FIX field definition"))?)
}
fn tag(n: &Node) -> Result<u32, Error> {
    n.attr("number")
        .and_then(|v| v.parse().ok())
        .ok_or(Error::Configuration("FIX tag"))
}
fn failure(tag: Option<u32>, offset: usize, reason: &'static str) -> Error {
    Error::FixDecode {
        tag,
        offset,
        reason,
    }
}

const MALFORMED: &str = "malformed native FIX value";
const VALUE_TYPE: &str = "FIX field value type";
/// The typed value, or `None` when `text` is not one of the field's type.
fn scalar(meta: &Node, text: &str) -> Option<Value> {
    let number = || {
        let digits = text
            .strip_prefix('-')
            .or_else(|| text.strip_prefix('+'))
            .unwrap_or(text);
        if digits.is_empty()
            || digits.bytes().filter(|b| *b == b'.').count() > 1
            || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            return None;
        }
        Decimal::from_str_exact(text).ok()
    };
    // Quote-asset amounts, whatever numeric type the dictionary gives their tags.
    if matches!(
        meta.name.as_str(),
        "MiscFeeAmt" | "CashOrderQty" | "QuoteNotionalLimit"
    ) {
        return number().map(Value::Amount);
    }
    if matches!(
        meta.name.as_str(),
        "ClOrdID" | "OrigClOrdID" | "MDReqID" | "ClListID" | "OrigClListID" | "CancelClOrdID"
    ) {
        return ClientId::new(text).map(Value::ClientId).ok();
    }
    if meta.name == "Symbol" || meta.name == "CounterSymbol" {
        return Symbol::new(text).map(Value::Symbol).ok();
    }
    if meta.attr("type") == Some("CURRENCY") || meta.name == "MiscFeeCurr" {
        return Asset::new(text).map(Value::Asset).ok();
    }
    if meta.attr("type") == Some("BOOLEAN") {
        return match text {
            "Y" => Some(Value::Boolean(true)),
            "N" => Some(Value::Boolean(false)),
            _ => None,
        };
    }
    if !meta.children.is_empty() {
        if meta.attr("type") == Some("CHAR") && (text.len() != 1 || !text.is_ascii()) {
            return None;
        }
        if meta.attr("type") == Some("INT") && text.parse::<i64>().is_err() {
            return None;
        }
        return Some(Value::Code(text.into()));
    }
    match meta.attr("type").unwrap_or("STRING") {
        "PRICE" => number().map(Value::Price),
        "QTY" => number().map(Value::Quantity),
        "AMT" => number().map(Value::Amount),
        "FLOAT" => number().map(Value::Decimal),
        "INT" => text.parse().map(Value::Integer).ok(),
        "LENGTH" | "SEQNUM" | "NUMINGROUP" => text.parse().map(Value::Unsigned).ok(),
        "BOOLEAN" => match text {
            "Y" => Some(Value::Boolean(true)),
            "N" => Some(Value::Boolean(false)),
            _ => None,
        },
        "UTCTIMESTAMP" => Timestamp::parse(text).map(Value::Timestamp).ok(),
        _ if meta.name.ends_with("ID")
            && !matches!(meta.name.as_str(), "SenderCompID" | "TargetCompID") =>
        {
            WireId::new(text).map(Value::Id).ok()
        }
        _ => Some(Value::Text(SensitiveString::new(text))),
    }
}
/// Whether the field names an order, a list, a request, a trade, a market or an asset.
///
/// The dictionary types `ExecID`, `ListID` and `TradeID` as integers. The
/// [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#executionreport)
/// types them as strings, so one that is no integer is not known to be malformed.
fn is_identity(meta: &Node) -> bool {
    match meta.name.as_str() {
        "SenderCompID" | "TargetCompID" => false,
        "Symbol" | "CounterSymbol" | "MiscFeeCurr" | "ExecID" | "ListID" | "TradeID" => true,
        name => name.ends_with("ID") && meta.attr("type") == Some("STRING"),
    }
}
/// The typed value of a received field. An identity that its type refuses is kept as sent: the
/// message can be the only one that reports a fill.
fn received(meta: &Node, text: &str) -> Option<Value> {
    scalar(meta, text)
        .or_else(|| is_identity(meta).then(|| Value::Unreadable(SensitiveString::new(text))))
}
pub(super) fn validate_value(meta: &Node, value: &Value, outbound: bool) -> Result<(), Error> {
    let tag = tag(meta)?;
    let refusal = |reason| Error::FixField { tag, reason };
    if meta.attr("type") == Some("NUMINGROUP") {
        // The entries state their count. A count alone would be sent without its entries.
        return match value {
            Value::Group(_) => Ok(()),
            _ => Err(refusal(VALUE_TYPE)),
        };
    }
    let text = zeroize::Zeroizing::new(wire_value(value)?);
    if text.contains('\x01') || text.chars().any(char::is_control) {
        return Err(refusal("FIX field framing"));
    }
    let parsed = scalar(meta, &text).ok_or_else(|| refusal(MALFORMED))?;
    if std::mem::discriminant(&parsed) != std::mem::discriminant(value) {
        return Err(refusal(VALUE_TYPE));
    }
    if outbound
        && !meta.children.is_empty()
        && !meta
            .children
            .iter()
            .any(|v| v.attr("enum") == Some(text.as_str()))
    {
        return Err(refusal("FIX enum value"));
    }
    Ok(())
}
pub(super) fn wire_value(v: &Value) -> Result<String, Error> {
    match v {
        Value::Price(v) | Value::Quantity(v) | Value::Amount(v) | Value::Decimal(v) => {
            Ok(v.to_string())
        }
        Value::Integer(v) => Ok(v.to_string()),
        Value::Unsigned(v) | Value::DurationMicros(v) => Ok(v.to_string()),
        Value::Boolean(v) => Ok(if *v { "Y" } else { "N" }.into()),
        Value::Timestamp(v) => v.wire(),
        Value::ClientId(v) => Ok(v.as_str().into()),
        Value::Id(v) => Ok(v.as_str().into()),
        Value::Symbol(v) => Ok(v.as_str().into()),
        Value::Asset(v) => Ok(v.as_str().into()),
        Value::Code(v) => Ok(v.clone()),
        Value::Text(v) | Value::Unreadable(v) => Ok(v.as_str().into()),
        Value::Group(v) => Ok(v.len().to_string()),
    }
}
#[derive(Clone, Copy)]
struct Token<'a> {
    tag: u32,
    text: &'a str,
    offset: usize,
}
fn tokens(bytes: &[u8]) -> Result<Vec<Token<'_>>, Error> {
    let mut output = Vec::new();
    let mut offset = 0;
    for raw in bytes
        .strip_suffix(b"\x01")
        .unwrap_or(bytes)
        .split(|b| *b == 1)
    {
        let separator = raw
            .iter()
            .position(|b| *b == b'=')
            .ok_or_else(|| failure(None, offset, "FIX field separator"))?;
        let (digits, text) = (&raw[..separator], &raw[separator + 1..]);
        let tag = std::str::from_utf8(digits)
            .ok()
            .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| failure(None, offset, "FIX tag digits"))?;
        let text =
            std::str::from_utf8(text).map_err(|_| failure(Some(tag), offset, "FIX UTF-8"))?;
        output.push(Token { tag, text, offset });
        offset += raw.len() + 1;
    }
    Ok(output)
}
/// The fields behind the header, and how far they are read.
struct Body<'a> {
    tokens: Vec<Token<'a>>,
    next: usize,
    /// Byte offset at which the fields end.
    end: usize,
}
impl<'a> Body<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.next).copied()
    }
    /// Where the part read so far ends: at the next field, or behind the last one.
    fn offset(&self) -> usize {
        self.peek().map_or(self.end, |next| next.offset)
    }
    fn rest(&self) -> impl Iterator<Item = &Token<'a>> {
        self.tokens.iter().skip(self.next)
    }
    fn remaining(&self) -> usize {
        self.rest().count()
    }
    /// How often a field of this group still stands in the rest of the group, which ends at
    /// the first known field that belongs to none of its entries.
    fn ahead(&self, dict: &Dictionary, group: &Rules, tag: u32) -> usize {
        self.rest()
            .take_while(|t| group.holds(t.tag) || !dict.by_tag.contains_key(&t.tag))
            .filter(|t| t.tag == tag)
            .count()
    }
}
/// The entry of a repeating group that is being read.
#[derive(Clone, Copy)]
struct Entry {
    /// The field that opens every entry of the group.
    delimiter: u32,
    /// The number of entries that the group still has to hold behind this one.
    to_come: usize,
}
/// Byte offset of `BodyLength (9)`, which follows a fixed `BeginString (8)`.
const BODY_LENGTH: usize = b"8=FIX.4.4\x01".len();
/// Determine complete frame length without a fixed buffer capacity.
pub(super) fn frame_length(bytes: &[u8]) -> Result<Option<usize>, Error> {
    let prefix = b"8=FIX.4.4\x019=";
    let compare = bytes.len().min(prefix.len());
    if bytes[..compare] != prefix[..compare] {
        let (tag, offset) = if bytes.starts_with(&prefix[..BODY_LENGTH]) {
            (9, BODY_LENGTH)
        } else {
            (8, 0)
        };
        return Err(failure(Some(tag), offset, "FIX begin/header order"));
    }
    if bytes.len() < prefix.len() {
        return Ok(None);
    }
    let Some(end) = bytes[prefix.len()..]
        .iter()
        .position(|b| *b == 1)
        .map(|n| n + prefix.len())
    else {
        return Ok(None);
    };
    let count = std::str::from_utf8(&bytes[prefix.len()..end])
        .ok()
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<usize>().ok())
        .ok_or_else(|| failure(Some(9), BODY_LENGTH, "FIX body length"))?;
    let total = end
        .checked_add(1)
        .and_then(|v| v.checked_add(count))
        .and_then(|v| v.checked_add(7))
        .ok_or_else(|| failure(Some(9), BODY_LENGTH, "FIX frame overflow"))?;
    Ok(Some(total))
}
/// Bytes of the framing header of a FIX SBE message: its length, then its encoding.
const FRAMING: usize = 6;
/// Bytes of the framing header and the message header, which every message has:
/// <https://developers.binance.com/en/docs/products/spot/fix-api#fix-sbe-encoding-layout>.
const SBE_HEADERS: usize = FRAMING + 20;
/// Byte offset of the sequence number in the message header of a FIX SBE message.
const SEQUENCE: usize = 14;
/// Determine complete binary frame length from its framing header, once that has arrived.
pub(super) fn sbe_frame_length(bytes: &[u8]) -> Result<Option<usize>, Error> {
    let Some((length, rest)) = bytes.split_first_chunk() else {
        return Ok(None);
    };
    let Some(encoding) = rest.first_chunk() else {
        return Ok(None);
    };
    let length = usize::try_from(u32::from_le_bytes(*length))
        .ok()
        .filter(|length| *length >= SBE_HEADERS)
        .ok_or_else(|| failure(None, 0, "SOFH length"))?;
    if u16::from_le_bytes(*encoding) != 0xeb50 {
        return Err(failure(None, 4, "SOFH encoding"));
    }
    Ok(Some(length))
}
/// Who sent a message to whom, and its place in the sequence, as far as its header says so. In a
/// message that does not decode, a part that does not stand there exactly once is `None`, and so
/// is a sequence that is no number.
pub(super) struct Stated<'a> {
    pub(super) sender: Option<&'a [u8]>,
    pub(super) target: Option<&'a [u8]>,
    pub(super) sequence: Option<u32>,
}
impl<'a> Stated<'a> {
    /// Read what a frame that has passed [`verify_frame`] states, whatever else is wrong with it.
    pub(super) fn read(frame: &'a [u8]) -> Self {
        let once = |prefix: &[u8]| {
            let mut found = frame
                .split(|b| *b == 1)
                .filter_map(|field| field.strip_prefix(prefix));
            found.next().filter(|_| found.next().is_none())
        };
        Self {
            sender: once(b"49="),
            target: once(b"56="),
            sequence: once(b"34=")
                .filter(|digits| digits.iter().all(u8::is_ascii_digit))
                .and_then(|digits| std::str::from_utf8(digits).ok()?.parse().ok()),
        }
    }
    /// Read what a whole binary frame states. Its header has no component IDs. Every message of the
    /// pinned schema has the same header, and another schema may have another one.
    pub(super) fn read_sbe(frame: &'a [u8]) -> Self {
        const SCHEMA: usize = 10;
        let schema = frame.get(SCHEMA..).and_then(|rest| rest.first_chunk());
        let pinned = crate::core_trading::spot::sbe::schema::fix_schema().ok();
        let known = schema
            .zip(pinned)
            .is_some_and(|(id, pinned)| u16::from_le_bytes(*id) == pinned.id);
        let sequence = frame.get(SEQUENCE..).and_then(|rest| rest.first_chunk());
        Self {
            sender: None,
            target: None,
            sequence: sequence
                .filter(|_| known)
                .map(|bytes| u32::from_le_bytes(*bytes)),
        }
    }
}
impl<'a> From<&'a Header> for Stated<'a> {
    fn from(header: &'a Header) -> Self {
        let bytes = |id: &'a Option<CompId>| id.as_ref().map(|id| id.as_str().as_bytes());
        Self {
            sender: bytes(&header.sender),
            target: bytes(&header.target),
            sequence: Some(header.sequence),
        }
    }
}
/// Decode exactly one FIX 4.4 frame using the role's official dictionary.
///
/// # Errors
/// Returns [`Error::FixDecode`], which says where the fault is and names the field's tag.
/// Refuses incorrect body length/checksum/header order, a second field with a tag that the
/// dictionary knows, two separators with no field between them, malformed fields, and missing
/// required evidence. A text field with a tag and no value, such as `58=`, is not refused: it
/// decodes as empty text. Neither is an identity that its type refuses, which is a
/// [`Value::Unreadable`].
///
/// Refuses a repeating group with fewer or more entries than it states, an entry that does
/// not open with a field required of it, and a field that the dictionary places only in a
/// repeating group of the message when it stands outside that group. `OrdRejReason`,
/// `ErrorCode` and `Text` of `ListStatus <N>` are the exception: the
/// [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#liststatus) lists
/// them for the message itself, so they are accepted there too.
///
/// The first entry of a group shows which field opens each one, so a later entry that lacks
/// this field is told from one that repeats a field.
///
/// Unknown future tags remain redacted fields, each as often as it was sent, so a repeating
/// group of them is kept in source order without its structure. Unknown outcome codes never
/// become success.
pub fn decode(role: Role, bytes: &[u8]) -> Result<Message, Error> {
    verify_frame(bytes)?;
    decode_verified(role, bytes)
}
/// Check that `bytes` are one text frame with the length and the checksum that it states. Then
/// it arrived as it was sent, and the next frame starts right behind it.
pub(super) fn verify_frame(bytes: &[u8]) -> Result<(), Error> {
    let total =
        frame_length(bytes)?.ok_or_else(|| failure(None, bytes.len(), "truncated FIX header"))?;
    // A whole header is longer than the separator and the trailer checked below.
    if bytes.len() != total || total < 8 {
        return Err(failure(Some(9), BODY_LENGTH, "FIX frame length mismatch"));
    }
    let end = total - 7;
    let checksum = bytes[..end]
        .iter()
        .fold(0_u8, |sum, b| sum.wrapping_add(*b));
    // The separator before the trailer belongs to the last field. Without it the trailer
    // would be read as part of that field's value.
    if bytes[end - 1..] != *format!("\x0110={checksum:03}\x01").as_bytes() {
        return Err(failure(Some(10), end, "FIX checksum"));
    }
    Ok(())
}
/// Decode a frame that has passed [`verify_frame`].
pub(super) fn decode_verified(role: Role, bytes: &[u8]) -> Result<Message, Error> {
    // Where the trailer `10=000|` starts.
    let end = bytes.len().saturating_sub(7);
    let fields = tokens(bytes)?;
    if let Some(third) = fields.get(2).filter(|f| f.tag != 35) {
        return Err(failure(Some(35), third.offset, "FIX message type order"));
    }
    let mut header = BTreeMap::new();
    let mut body = Vec::new();
    for t in fields {
        if matches!(t.tag, 8 | 9 | 10 | 35 | 49 | 56 | 34 | 52 | 25000) {
            if header.insert(t.tag, t).is_some() {
                return Err(failure(Some(t.tag), t.offset, "duplicate FIX header"));
            }
        } else {
            body.push(t);
        }
    }
    let h = |tag| {
        header
            .get(&tag)
            .ok_or_else(|| failure(Some(tag), end, "missing FIX header"))
    };
    let malformed = |t: &Token<'_>, reason| failure(Some(t.tag), t.offset, reason);
    let component = |t: &Token<'_>| {
        CompId::new(t.text).map_err(|_| malformed(t, "malformed FIX session component"))
    };
    let (kind, sequence, time) = (h(35)?, h(34)?, h(52)?);
    if !sequence.text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(malformed(sequence, "FIX sequence digits"));
    }
    let header = Header {
        sender: Some(component(h(49)?)?),
        target: Some(component(h(56)?)?),
        sequence: sequence
            .text
            .parse()
            .map_err(|_| malformed(sequence, "FIX sequence range"))?,
        sending_time: Timestamp::parse(time.text)
            .map_err(|_| malformed(time, "malformed FIX sending time"))?,
    };
    let kind = WireId::new(kind.text).map_err(|_| malformed(kind, "malformed FIX message type"))?;
    let dict = dictionary(role)?;
    let empty = Rules::default();
    let rules = dict.messages.get(kind.as_str()).unwrap_or(&empty);
    let mut body = Body {
        tokens: body,
        next: 0,
        end,
    };
    let fields = parse_fields(role, dict, rules, &mut body, None)?;
    Ok(Message {
        header,
        kind,
        body: fields,
    })
}
/// An entry beyond the stated count, or a field that lost its group.
fn outside_group(t: &Token<'_>) -> Error {
    failure(Some(t.tag), t.offset, "FIX group field outside its group")
}
/// Read the entries of a repeating group. `stated` is the field before them, which states
/// how many there are.
fn parse_group(
    role: Role,
    dict: &Dictionary,
    group: &Rules,
    body: &mut Body<'_>,
    stated: &Token<'_>,
) -> Result<Vec<Fields>, Error> {
    let miscounted = |reason| failure(Some(stated.tag), stated.offset, reason);
    let count = stated
        .text
        .parse::<usize>()
        .map_err(|_| miscounted("FIX group count"))?;
    if count > body.remaining() {
        return Err(miscounted("truncated FIX group"));
    }
    // The FIX page and the dictionary order the fields of an entry differently, so the first
    // entry shows which field opens each one. It has to be a required field: an entry could
    // lack any other, and its start would be unknown.
    let mut delimiter = None;
    let mut entries = Vec::new();
    for to_come in (0..count).rev() {
        let next = body.peek();
        if let Some(next) = next.filter(|next| group.only_in_group(next.tag)) {
            return Err(outside_group(&next));
        }
        let first = next
            .map(|next| next.tag)
            .filter(|next| match delimiter {
                Some(delimiter) => *next == delimiter,
                None => group.required().any(|tag| tag == *next),
            })
            .ok_or_else(|| {
                // An entry does stand here if the field is one of the group. It opens with an
                // optional field because a required one is missing, or only follows later.
                next.filter(|next| group.allowed.contains(&next.tag))
                    .and_then(|next| {
                        let missing = group
                            .required()
                            .find(|tag| body.ahead(dict, group, *tag) <= to_come);
                        missing.map(|tag| failure(Some(tag), next.offset, MISSING))
                    })
                    .unwrap_or_else(|| miscounted("missing FIX group delimiter"))
            })?;
        delimiter = Some(first);
        let entry = Entry {
            delimiter: first,
            to_come,
        };
        entries.push(parse_fields(role, dict, group, body, Some(entry))?);
    }
    Ok(entries)
}
/// Read one message, or one entry of a group, and check that no required field is missing.
fn parse_fields(
    role: Role,
    dict: &Dictionary,
    rules: &Rules,
    body: &mut Body<'_>,
    entry: Option<Entry>,
) -> Result<Fields, Error> {
    let mut fields = Fields::new(role);
    while let Some(t) = body.peek() {
        // Checked before the entry can end: a field spilled from a nested group would end it
        // too, and a required field behind the spill would then be reported as missing.
        if rules.only_in_group(t.tag) {
            // A required count that the message has nowhere is what is missing.
            let uncounted = rules.entries.iter().find(|r| {
                r.required
                    && r.group.as_ref().is_some_and(|g| g.holds(t.tag))
                    && fields.get(&r.name).is_none()
                    && body.rest().all(|later| later.tag != r.tag)
            });
            return Err(match uncounted {
                Some(count) => failure(Some(count.tag), t.offset, MISSING),
                None => outside_group(&t),
            });
        }
        if let Some(entry) = entry
            && !fields.values.is_empty()
            && (entry.delimiter == t.tag
                || (dict.by_tag.contains_key(&t.tag) && !rules.allowed.contains(&t.tag)))
        {
            break;
        }
        // A tag that the dictionary does not know can belong to a repeating group it does not
        // know either, so its repetition is no fault.
        if dict.by_tag.contains_key(&t.tag) && fields.values.iter().any(|f| f.tag == t.tag) {
            // Behind a whole entry, this can also be the next entry without the field that
            // opens it. Then that field stands less often ahead than there are entries.
            let unopened = entry.filter(|entry| {
                missing_required(rules, &fields).is_none()
                    && body.ahead(dict, rules, entry.delimiter) < entry.to_come
            });
            return Err(match unopened {
                Some(entry) => failure(Some(entry.delimiter), t.offset, MISSING),
                None => failure(Some(t.tag), t.offset, "duplicate FIX field"),
            });
        }
        body.next += 1;
        let name = dict.by_tag.get(&t.tag).cloned();
        let meta = name.as_ref().and_then(|n| dict.fields.get(n));
        let group = rules
            .entries
            .iter()
            .find(|r| Some(&r.name) == name.as_ref())
            .and_then(|r| r.group.as_ref());
        let value = if let Some(group) = group {
            Value::Group(parse_group(role, dict, group, body, &t)?)
        } else if let Some(meta) = meta {
            received(meta, t.text).ok_or_else(|| failure(Some(t.tag), t.offset, MALFORMED))?
        } else {
            Value::Text(SensitiveString::new(t.text))
        };
        fields.values.push(Field {
            tag: t.tag,
            name,
            value,
        });
    }
    match missing_required(rules, &fields) {
        Some(tag) => Err(failure(Some(tag), body.offset(), MISSING)),
        None => Ok(fields),
    }
}
pub(super) const MISSING: &str = "missing required FIX field";
/// The tag of the first required field that `fields` lacks.
pub(super) fn missing_required(rules: &Rules, fields: &Fields) -> Option<u32> {
    let mut required = rules.entries.iter().filter(|rule| rule.required);
    required
        .find(|rule| fields.get(&rule.name).is_none())
        .map(|rule| rule.tag)
}
/// Decode one little-endian SOFH-framed FIX SBE response in schema 1:2, or in a newer
/// version of schema 1. What that version appends to a block or a message is skipped;
/// `docs/core-protocols.md` lists the changes that cannot be detected. An
/// enumerated value other than a boolean arrives as [`Value::Code`], listed in 1:2 or not.
///
/// # Errors
/// Returns [`Error::BinaryDecode`] for a message that does not follow its schema, and
/// [`Error::FixDecode`] for a wrong SOFH or a value that its FIX field cannot hold.
/// Refuses wrong SOFH length/encoding, another schema, an older version, unknown templates,
/// truncation, malformed native field values and financial overflow. An identity that its type
/// refuses is a [`Value::Unreadable`]. In a newer version, one with a control character is
/// refused, and so is an empty first variable data element with unread bytes at the end: the
/// header of a group that this schema does not know can have been read as that text. No
/// checksum is invented.
pub fn decode_sbe(role: Role, bytes: &[u8]) -> Result<Message, Error> {
    /// Byte offsets of the message header fields that stand for FIX fields.
    const TEMPLATE: usize = 8;
    const VERSION: usize = 12;
    const SENDING_TIME: usize = 18;
    let length =
        sbe_frame_length(bytes)?.ok_or_else(|| failure(None, bytes.len(), "truncated SOFH"))?;
    if length != bytes.len() {
        return Err(failure(None, 0, "SOFH length"));
    }
    // A binary Logon contains API key and signature fields, so the projection is zeroized as
    // well as the raw framing buffer, including on an early error while projecting it. The
    // offsets that the schema reader gives do not count the framing header.
    let (mut value, starts) =
        crate::core_trading::spot::sbe::schema::decode_fix_value(&bytes[FRAMING..])?;
    let map = value
        .as_object_mut()
        .ok_or_else(|| failure(None, FRAMING, "FIX SBE body"))?;
    let sequence = map
        .remove("MsgSeqNum")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| failure(Some(34), SEQUENCE, "FIX SBE sequence"))?;
    let sending_time = map
        .remove("SendingTime")
        .and_then(|v| v.as_i64())
        .and_then(|v| Timestamp::from_micros(v).ok())
        .ok_or_else(|| failure(Some(52), SENDING_TIME, "FIX SBE sending time"))?;
    let kind = map
        .remove("MsgType")
        .and_then(|v| WireId::new(v.as_str()?).ok())
        .ok_or_else(|| failure(Some(35), TEMPLATE, "FIX SBE message type"))?;
    let word = |at: usize| {
        let value = bytes.get(at..).and_then(|header| header.first_chunk());
        value.map(|value| u16::from_le_bytes(*value))
    };
    let template = word(TEMPLATE).ok_or_else(|| failure(Some(35), TEMPLATE, "FIX SBE template"))?;
    let version = word(VERSION).ok_or_else(|| failure(None, VERSION, "FIX SBE version"))?;
    let newer = version > crate::core_trading::spot::sbe::schema::fix_schema()?.version;
    let node = crate::core_trading::spot::sbe::schema::fix_node(template)?;
    let mut starts = starts.into_iter().map(|start| start + FRAMING);
    let body = project_sbe(role, &node.children, map, &mut starts, newer)?;
    // SBE headers omit component IDs. Their authority comes from the authenticated
    // session; standalone decoding explicitly records this omission as None later.
    let header = Header {
        sender: None,
        target: None,
        sequence,
        sending_time,
    };
    Ok(Message { header, kind, body })
}
/// Whether the binary schema declares this field as an enumeration, which the FIX
/// dictionary need not define: `OrderCapacity (528)` is only in the binary schema.
fn is_enumeration(field: &Node) -> Result<bool, Error> {
    let name = field
        .attr("type")
        .ok_or(Error::Configuration("FIX SBE field type"))?;
    let schema = crate::core_trading::spot::sbe::schema::fix_schema()?;
    Ok(schema.type_node(name)?.kind == "enum")
}
/// Give decoded binary fields their FIX types. `starts` holds the byte offset of every field
/// the reader came to, in this order and with those that have no value. In a `newer` version
/// than the pinned one, an unknown group can have been read as a text.
fn project_sbe(
    role: Role,
    nodes: &[Node],
    map: &serde_json::Map<String, serde_json::Value>,
    starts: &mut impl Iterator<Item = usize>,
    newer: bool,
) -> Result<Fields, Error> {
    let dict = dictionary(role)?;
    let mut fields = Fields::new(role);
    for node in nodes {
        let start = starts
            .next()
            .ok_or(Error::Configuration("FIX SBE field order"))?;
        let name = &node.name;
        let Some(value) = map.get(name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let native_tag = node
            .attr("id")
            .and_then(|id| id.parse::<u32>().ok())
            .ok_or(Error::Configuration("FIX SBE field tag"))?;
        let refusal = |reason| failure(Some(native_tag), start, reason);
        let meta = dict
            .by_tag
            .get(&native_tag)
            .and_then(|name| dict.fields.get(name));
        let decoded = if let Some(entries) = value.as_array() {
            Value::Group(
                entries
                    .iter()
                    .map(|entry| {
                        project_sbe(
                            role,
                            &node.children,
                            entry
                                .as_object()
                                .ok_or_else(|| refusal("FIX SBE group entry"))?,
                            starts,
                            newer,
                        )
                    })
                    .collect::<Result<_, Error>>()?,
            )
        } else if node.attr("type") == Some("utcTimestampUs") {
            value
                .as_i64()
                .and_then(|micros| Timestamp::from_micros(micros).ok())
                .map(Value::Timestamp)
                .ok_or_else(|| refusal("FIX SBE timestamp"))?
        } else if node.attr("type") == Some("durationUs") {
            Value::DurationMicros(value.as_u64().ok_or_else(|| refusal("FIX SBE duration"))?)
        } else if let Some(meta) = meta {
            if let Some(boolean) = value.as_bool() {
                let text = if meta.attr("type") == Some("BOOLEAN") {
                    if boolean { "Y" } else { "N" }
                } else if boolean {
                    "1"
                } else {
                    "0"
                };
                scalar(meta, text)
            } else {
                let text = zeroize::Zeroizing::new(
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned),
                );
                received(meta, &text).filter(|value| {
                    !matches!(value, Value::Unreadable(text)
                        if newer && text.as_str().chars().any(char::is_control))
                })
            }
            .ok_or_else(|| refusal(MALFORMED))?
        } else if node.attr("exponent").is_some() {
            Value::Decimal(
                Decimal::from_str_exact(
                    value
                        .as_str()
                        .ok_or_else(|| refusal("FIX SBE decimal text"))?,
                )
                .map_err(|_| refusal("FIX SBE financial overflow"))?,
            )
        } else if let (Some(code), true) = (value.as_str(), is_enumeration(node)?) {
            Value::Code(code.into())
        } else {
            Value::Text(SensitiveString::new(
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned),
            ))
        };
        fields.values.push(Field {
            tag: native_tag,
            name: Some(meta.map_or(name.as_str(), |m| m.name.as_str()).into()),
            value: decoded,
        });
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_component_requiredness_and_group_boundaries_preserve_native_fields() {
        let dict = Dictionary::load(
            r#"{"schema":{"kind":"fix","children":[
            {"kind":"fields","children":[
                {"kind":"field","name":"Entries","number":"100","type":"NUMINGROUP"},
                {"kind":"field","name":"First","number":"101","type":"INT"},
                {"kind":"field","name":"Optional","number":"102","type":"INT"},
                {"kind":"field","name":"Tail","number":"103","type":"INT"}
            ]},
            {"kind":"components","children":[
                {"kind":"component","name":"OptionalComponent","children":[
                    {"kind":"field","name":"Optional","required":"Y"}
                ]}
            ]},
            {"kind":"messages","children":[
                {"kind":"message","name":"Test","msgtype":"T","children":[
                    {"kind":"group","name":"Entries","required":"Y","children":[
                        {"kind":"field","name":"First","required":"Y"},
                        {"kind":"component","name":"OptionalComponent","required":"N"}
                    ]},
                    {"kind":"field","name":"Tail","required":"Y"}
                ]}
            ]}
        ]}}"#,
        )
        .unwrap();
        let rules = dict.messages.get("T").unwrap();
        let input = b"100=2\x01101=11\x01102=12\x01101=21\x01103=99\x01";
        let mut body = Body {
            tokens: tokens(input).unwrap(),
            next: 0,
            end: input.len(),
        };
        let fields = parse_fields(Role::OrderEntry, &dict, rules, &mut body, None).unwrap();
        assert_eq!(missing_required(rules, &fields), None);
        assert_eq!(body.remaining(), 0);
        assert_eq!(fields.get("Tail"), Some(&Value::Integer(99)));
        let Some(Value::Group(entries)) = fields.get("Entries") else {
            panic!("native group")
        };
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].get("Optional"), Some(&Value::Integer(12)));
        assert_eq!(entries[1].get("First"), Some(&Value::Integer(21)));
        assert_eq!(entries[1].get("Optional"), None);
        let group = rules.entries[0].group.as_ref().unwrap();
        let empty = Fields::new(Role::OrderEntry);
        assert_eq!(missing_required(group, &empty), Some(101));
        let without_tail = Fields {
            role: fields.role,
            values: fields.values[..1].to_vec(),
        };
        assert_eq!(missing_required(rules, &without_tail), Some(103));
    }
}
