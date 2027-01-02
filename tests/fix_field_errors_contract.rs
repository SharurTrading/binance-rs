// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A refused FIX message names the field at fault and where it stands, in text and in
//! binary, for every session role. A refused request names the field alone: no message was
//! read, so there is no place to name.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]
use binance_client::{
    Error, Outcome, SensitiveString, Symbol,
    spot::fix::{
        ClientId, CompId, Fields, Header, Request, RequestKind, Role, Timestamp, Value, decode,
        decode_sbe,
    },
};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};

#[path = "support/fix_messages.rs"]
mod fix_messages;
use fix_messages::{Body, ENTRIES, ROLES, frame, header, layouts, message, offset, render};

/// No field but free text and a text enumeration may hold this value.
const MALFORMED: &str = "\u{2}do-not-repeat";

/// The tag and byte offset of a refusal, which repeats nothing of the value at fault.
fn place<T: std::fmt::Debug>(answer: Result<T, Error>, case: &str) -> (Option<u32>, usize) {
    match answer {
        Err(error @ Error::FixDecode { tag, offset, .. }) => {
            let text = format!("{error} {error:?}");
            assert!(!text.contains("do-not-repeat"), "{case}: {text}");
            let named = tag.is_none_or(|tag| text.contains(&format!("(tag {tag})")));
            assert!(named, "{case}: {text}");
            (tag, offset)
        }
        other => panic!("{case}: {other:?}"),
    }
}
/// Tags of the fields that a dictionary types as text.
fn text_fields(role: Role) -> BTreeSet<u32> {
    let raw = match role {
        Role::MarketData => include_str!("../schema/spot/fix-md.json"),
        _ => include_str!("../schema/spot/fix-oe.json"),
    };
    let root: Json = serde_json::from_str(raw).unwrap();
    let sections = root["schema"]["children"].as_array().unwrap();
    let fields = sections.iter().find(|s| s["kind"] == "fields").unwrap();
    fields["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|field| ["STRING", "DATA"].contains(&field["type"].as_str().unwrap()))
        .map(|field| field["number"].as_str().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn a_malformed_value_names_its_field_and_where_it_stands() {
    for role in ROLES {
        let text = text_fields(role);
        let mut refused = BTreeSet::new();
        for (kind, layout) in layouts(role) {
            let mut body = Body::default();
            render(&layout, true, &mut body);
            for index in 0..body.fields.len() {
                let mut fields = body.fields.clone();
                fields[index].1 = MALFORMED.into();
                let tag = fields[index].0;
                let frame = message(&kind, &fields);
                let case = format!("{role:?} {kind} {tag}");
                let answer = decode(role, &frame);
                if answer.is_ok() {
                    assert!(text.contains(&tag), "{case}");
                    continue;
                }
                let expected = (Some(tag), offset(&frame, &fields, index));
                assert_eq!(place(answer, &case), expected, "{case}");
                refused.insert(tag);
            }
        }
        // Identities and symbols are text with a grammar of their own.
        let identity = if role == Role::MarketData { 262 } else { 11 };
        for tag in [55, 112, identity] {
            assert!(text.contains(&tag) && refused.contains(&tag), "{tag}");
        }
    }
}

/// The first field of an entry and the count of a group are not left out here: without
/// them the entries cannot be told apart, and the count is named as
/// `tests/fix_group_count_contract.rs` shows.
#[test]
fn a_missing_field_is_named_with_the_end_of_the_part_that_lacks_it() {
    for role in ROLES {
        let (mut in_messages, mut in_entries) = (0, 0);
        for (kind, layout) in layouts(role) {
            let mut body = Body::default();
            render(&layout, false, &mut body);
            let entries: Vec<_> = body.groups.iter().flat_map(|g| &g.entries).collect();
            for index in 0..body.fields.len() {
                if body.groups.iter().any(|group| group.count == index)
                    || entries.iter().any(|entry| entry.start == index)
                {
                    continue;
                }
                let entry = entries
                    .iter()
                    .filter(|entry| entry.contains(&index))
                    .min_by_key(|entry| entry.len());
                let end = entry.map_or(body.fields.len(), |entry| entry.end);
                let mut fields = body.fields.clone();
                let (tag, _) = fields.remove(index);
                let frame = message(&kind, &fields);
                let case = format!("{role:?} {kind} {tag}");
                let expected = (Some(tag), offset(&frame, &fields, end - 1));
                assert_eq!(place(decode(role, &frame), &case), expected, "{case}");
                *(if entry.is_some() {
                    &mut in_entries
                } else {
                    &mut in_messages
                }) += 1;
            }
        }
        assert!(in_messages > 0 && in_entries > 0, "{role:?}");
    }
}

/// `Price (44)` is no field of a `ListStatus` order, so the order ends at it and the
/// `ClOrdID (11)` behind it is not part of the order.
#[test]
fn a_field_behind_one_the_entry_does_not_list_is_named_as_missing_from_the_entry() {
    let orders = "73=1|55=BTCUSDT|44=1|11=leg|429=4|431=3|";
    let bytes = frame(&(header("N", 2) + orders));
    let (tag, offset) = place(decode(Role::OrderEntry, &bytes), "foreign field");
    assert_eq!(tag, Some(11));
    assert!(bytes[offset..].starts_with(b"44=1\x01"));
}

#[test]
fn a_header_field_is_named_when_it_is_missing_or_malformed() {
    let whole = header("0", 2);
    for role in ROLES {
        decode(role, &frame(&whole)).unwrap();
        for field in whole.split_terminator('|') {
            let (tag, _) = field.split_once('=').unwrap();
            let named = Some(tag.parse().unwrap());
            let bytes = frame(&whole.replace(&format!("{field}|"), ""));
            // The message type has to be the third field. The others stand anywhere.
            let end = if tag == "35" {
                bytes.windows(3).position(|at| at == b"34=").unwrap()
            } else {
                bytes.len() - "10=000|".len()
            };
            let missing = place(decode(role, &bytes), tag);
            assert_eq!(missing, (named, end), "without {tag}");

            let wrong = format!("{tag}={MALFORMED}");
            let bytes = frame(&whole.replace(field, &wrong));
            let (found, offset) = place(decode(role, &bytes), tag);
            assert_eq!(found, named, "malformed {tag}");
            assert!(bytes[offset..].starts_with(wrong.as_bytes()), "{tag}");
        }
    }
}

/// `frame` with its checksum made right again.
fn checked(mut frame: Vec<u8>) -> Vec<u8> {
    let trailer = frame.len() - "10=000|".len();
    let sum = frame[..trailer]
        .iter()
        .fold(0_u8, |sum, b| sum.wrapping_add(*b));
    frame.truncate(trailer);
    frame.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    frame
}

#[test]
fn a_fault_in_the_framing_names_the_framing_field() {
    let wire = |text: &str| text.replace('|', "\x01").into_bytes();
    let whole = frame(&(header("0", 2) + "112=probe|"));
    let trailer = whole.len() - "10=000|".len();
    let body_length = "8=FIX.4.4|".len();
    let mut longer = whole.clone();
    longer.push(b'1');
    let mut wrong_sum = whole.clone();
    wrong_sum[trailer + 3] = b'9';
    for (bytes, tag, offset) in [
        (wire("9=5|35=0|"), Some(8), 0),
        (wire("8=FIX.4.2|9=5|"), Some(8), 0),
        (wire("8=FIX.4.4|35=0|"), Some(9), body_length),
        (wire("8=FIX.4.4|9=|"), Some(9), body_length),
        (wire("8=FIX.4.4|9=+5|"), Some(9), body_length),
        (
            wire("8=FIX.4.4|9=18446744073709551615|"),
            Some(9),
            body_length,
        ),
        (whole[..trailer].to_vec(), Some(9), body_length),
        (longer, Some(9), body_length),
        (wrong_sum, Some(10), trailer),
        // The header is cut, so which field is at fault is unknown.
        (whole[..11].to_vec(), None, 11),
    ] {
        for role in ROLES {
            let case = String::from_utf8_lossy(&bytes).into_owned();
            assert_eq!(place(decode(role, &bytes), &case), (tag, offset), "{case}");
        }
    }
}

/// The [trailer](https://developers.binance.com/en/docs/products/spot/fix-api#trailer) is a
/// field of its own with three digits. Read otherwise, it would become part of a text.
#[test]
fn a_trailer_that_is_no_field_of_three_digits_is_refused() {
    let body = (header("B", 2) + "148=news").replace('|', "\x01");
    let unended = format!("8=FIX.4.4\x019={}\x01{body}10=000\x01", body.len());
    let unended = checked(unended.into_bytes());
    let signed = (0..)
        .map(|n| frame(&(header("B", 2) + &format!("148=news {n}|"))))
        .find_map(|mut whole| {
            let digits = whole.len() - "000|".len();
            (whole[digits] == b'0').then(|| {
                whole[digits] = b'+';
                whole
            })
        })
        .unwrap();
    for bytes in [unended, signed] {
        let trailer = bytes.len() - "10=000|".len();
        for role in ROLES {
            let found = place(decode(role, &bytes), "trailer");
            assert_eq!(found, (Some(10), trailer));
        }
    }
}

/// The tag is known even when the value is not UTF-8. Without a tag there is none to name.
#[test]
fn a_field_that_cannot_be_read_is_named_by_its_tag_only_if_it_has_one() {
    for (field, tag) in [
        (&b"148=\xff\xfe"[..], Some(148)),
        (b"148", None),
        (b"=news", None),
        (b"1x8=news", None),
        (b"+148=news", None),
        (b"\xff=news", None),
        (b"4294967296=news", None),
    ] {
        let body = header("B", 2).replace('|', "\x01");
        let start = [body.as_bytes(), field, b"\x01"].concat();
        let length = format!("8=FIX.4.4\x019={}\x01", start.len());
        let bytes = checked([length.as_bytes(), &start, b"10=000\x01"].concat());
        for role in ROLES {
            let case = String::from_utf8_lossy(field);
            let (found, offset) = place(decode(role, &bytes), &case);
            assert_eq!(found, tag, "{case}");
            assert!(bytes[offset..].starts_with(field), "{case}");
        }
    }
}

/// A field of a binary message: its tag, its type, and the bytes that hold it.
struct Placed {
    tag: u32,
    kind: String,
    at: std::ops::Range<usize>,
}
/// Reads where the fields of a binary message stand from the official schema alone.
struct Walk<'a> {
    types: BTreeMap<&'a str, &'a Json>,
    wire: &'a [u8],
    at: usize,
    fields: Vec<Placed>,
}
impl<'a> Walk<'a> {
    fn width(&self, name: &str) -> usize {
        match name {
            "char" | "int8" | "uint8" => 1,
            "int16" | "uint16" => 2,
            "int32" | "uint32" => 4,
            "int64" | "uint64" => 8,
            _ => {
                let ty = self.types[name];
                let encoding = ty.get("primitiveType").unwrap_or(&ty["encodingType"]);
                self.width(encoding.as_str().unwrap())
            }
        }
    }
    /// Read a length, a count or a width.
    fn number(&mut self, primitive: &Json) -> usize {
        let width = self.width(primitive.as_str().unwrap());
        let bytes = &self.wire[self.at..self.at + width];
        self.at += width;
        bytes.iter().rfold(0, |n, b| n << 8 | usize::from(*b))
    }
    fn body(&mut self, nodes: &'a [Json], block: usize) {
        let start = self.at;
        for node in nodes.iter().filter(|node| node["kind"] == "field") {
            if node["presence"] != "constant" {
                let width = self.width(node["type"].as_str().unwrap());
                self.place(node, self.at..self.at + width);
            }
        }
        self.at = start + block;
        for node in nodes.iter().filter(|node| node["kind"] != "field") {
            let kind = ["dimensionType", "type"].map(|name| node.get(name));
            let kind = kind.into_iter().flatten().next();
            let kind = kind.map_or("groupSizeEncoding", |kind| kind.as_str().unwrap());
            let header = self.types[kind]["children"].as_array().unwrap();
            if node["kind"] == "data" {
                let start = self.at;
                let length = self.number(&header[0]["primitiveType"]);
                self.place(node, start..self.at + length);
                continue;
            }
            let block = self.number(&header[0]["primitiveType"]);
            for _ in 0..self.number(&header[1]["primitiveType"]) {
                self.body(node["children"].as_array().unwrap(), block);
            }
        }
    }
    fn place(&mut self, node: &Json, at: std::ops::Range<usize>) {
        self.at = at.end;
        self.fields.push(Placed {
            tag: node["id"].as_str().unwrap().parse().unwrap(),
            kind: node["type"].as_str().unwrap().into(),
            at,
        });
    }
}
fn binary_fields(schema: &Json, wire: &[u8]) -> Vec<Placed> {
    let nodes = schema["schema"]["children"].as_array().unwrap();
    let types = nodes.iter().filter(|node| node["kind"] == "types");
    let types = types.flat_map(|node| node["children"].as_array().unwrap());
    let header = |at: usize| u16::from_le_bytes([wire[at], wire[at + 1]]);
    let template = header(8).to_string();
    let message = nodes
        .iter()
        .find(|node| node["kind"] == "message" && node["id"] == template.as_str())
        .unwrap();
    let mut walk = Walk {
        types: types.map(|ty| (ty["name"].as_str().unwrap(), ty)).collect(),
        wire,
        at: 26,
        fields: Vec::new(),
    };
    let children = message["children"].as_array().unwrap();
    walk.body(children, header(6).into());
    walk.fields
}

/// Damage one field of a whole binary message after another. The tags whose damage the
/// decoder refuses are added to `refused`; what it accepts is free text.
fn damage_each_field(role: Role, wire: &[u8], case: &str, refused: &mut BTreeSet<u32>) {
    let schema = serde_json::from_str(include_str!("../schema/spot/fix-sbe.json")).unwrap();
    let mut fields = binary_fields(&schema, wire);
    fields.push(Placed {
        tag: 52,
        kind: "utcTimestampUs".into(),
        at: 18..26,
    });
    for field in fields {
        let mut bytes = wire.to_vec();
        let value = &mut bytes[field.at.clone()];
        match field.kind.as_str() {
            // The latest time the encoding holds is later than any four-digit year.
            "utcTimestampUs" => value.copy_from_slice(&i64::MAX.to_le_bytes()),
            // FIX integers are signed.
            "uint64" => value.copy_from_slice(&(u64::MAX - 1).to_le_bytes()),
            "varString8" | "optionalVarString8" => value[1..].fill(2),
            "varString" | "optionalVarString" => value[2..].fill(2),
            _ => continue,
        }
        let answer = decode_sbe(role, &bytes);
        if answer.is_ok() {
            continue;
        }
        let expected = (Some(field.tag), field.at.start);
        assert_eq!(place(answer, case), expected, "{role:?} {case}");
        refused.insert(field.tag);
    }
}

/// The corpus holds every message of the schema, in the pinned version and with the fields
/// that a newer version may append, which move the fields behind them.
#[test]
fn a_malformed_binary_value_names_its_field_and_where_it_stands() {
    let corpus: Json = serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    let mut refused = BTreeSet::new();
    for case in cases.iter().filter(|case| case["protocol"] == "fix") {
        let roles = if case["role"] == "market_data" {
            &[Role::MarketData][..]
        } else {
            &[Role::OrderEntry, Role::DropCopy]
        };
        for version in ["hex", "newer_hex"] {
            let hex = case[version].as_str().unwrap();
            let wire: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect();
            for &role in roles {
                if decode_sbe(role, &wire).is_ok() {
                    let case = format!("{} {version}", case["id"]);
                    damage_each_field(role, &wire, &case, &mut refused);
                }
            }
        }
    }
    let identities = [11, 41, 112, 262, 320, 6136, 25014, 25015, 25034, 25037];
    let times = [52, 60, 25018, 25022, 25023];
    let symbols_and_assets = [55, 138, 25028];
    let counts = [25005, 25006, 25009];
    let expected = [&identities[..], &times, &symbols_and_assets, &counts].concat();
    assert_eq!(refused, expected.into_iter().collect());
}

/// Entries of different lengths in two groups, and a field behind them.
#[test]
fn a_malformed_value_in_any_binary_entry_names_where_that_entry_stands() {
    let entries = |name: &str, values: [Value; 2]| {
        let entry = |value| Fields::new(Role::MarketData).with(name, value).unwrap();
        Value::Group(values.map(entry).into())
    };
    let symbols = ["BTCUSDT", "BNB"].map(|name| Value::Symbol(Symbol::new(name).unwrap()));
    let request = Request::builder(Role::MarketData, RequestKind::MarketData)
        .field("MDReqID", Value::ClientId(ClientId::new("book").unwrap()))
        .unwrap()
        .field("SubscriptionRequestType", Value::Code("1".into()))
        .unwrap()
        .field("MarketDepth", Value::Integer(5))
        .unwrap()
        .field("NoRelatedSym", entries("Symbol", symbols))
        .unwrap()
        .field(
            "NoMDEntryTypes",
            entries(
                "MDEntryType",
                ["0", "1"].map(|side| Value::Code(side.into())),
            ),
        )
        .unwrap()
        .build()
        .unwrap();
    let sent = Timestamp::from_micros(1_790_471_000_123_456).unwrap();
    let header = Header::request(CompId::new("CLIENT").unwrap(), 2, sent).unwrap();
    let wire = request.encode_sbe(&header, &[]).unwrap();
    decode_sbe(Role::MarketData, &wire).unwrap();
    let mut refused = BTreeSet::new();
    damage_each_field(Role::MarketData, &wire, "subscription", &mut refused);
    assert_eq!(refused, [52, 55, 262].into());
}

#[test]
fn a_fault_in_the_binary_framing_stands_where_the_framing_field_does() {
    let framed = |length: u32, encoding: u16| {
        let mut bytes = length.to_le_bytes().to_vec();
        bytes.extend(encoding.to_le_bytes());
        bytes.extend([0; 20]);
        bytes
    };
    for role in ROLES {
        for (bytes, offset) in [
            (vec![26, 0, 0], 3),
            (framed(27, 0xeb50), 0),
            (framed(26, 0x50eb), 4),
        ] {
            let found = place(decode_sbe(role, &bytes), "binary framing");
            assert_eq!(found, (None, offset));
        }
    }
}

/// The tag and reason of a refused request field, which repeats nothing of its value.
fn refusal<T: std::fmt::Debug>(answer: Result<T, Error>, case: &str) -> (u32, &'static str) {
    match answer {
        Err(error @ Error::FixField { tag, reason }) => {
            let text = format!("{error} {error:?}");
            assert!(!text.contains("do-not-repeat"), "{case}: {text}");
            assert_eq!(error.outcome(), Some(Outcome::NotSent), "{case}");
            (tag, reason)
        }
        other => panic!("{case}: {other:?}"),
    }
}
/// `fields` with each field that `change` keeps, as `change` returns it.
fn rebuilt(fields: &Fields, role: Role, change: impl Fn(u32, Value) -> Option<Value>) -> Fields {
    fields
        .fields()
        .iter()
        .fold(Fields::new(role), |kept, field| {
            match change(field.tag, field.value.clone()) {
                Some(value) => kept.with(field.name.as_deref().unwrap(), value).unwrap(),
                None => kept,
            }
        })
}
fn build(role: Role, kind: RequestKind, fields: &Fields) -> Result<Request, Error> {
    let request = fields
        .fields()
        .iter()
        .fold(Request::builder(role, kind), |request, field| {
            let name = field.name.as_deref().unwrap();
            request.field(name, field.value.clone()).unwrap()
        });
    request.build()
}

#[test]
fn a_request_names_the_required_field_it_lacks() {
    const MISSING: &str = "missing required FIX field";
    for (role, kind, code) in [
        (Role::OrderEntry, RequestKind::NewOrderSingle, "D"),
        (Role::OrderEntry, RequestKind::NewOrderList, "E"),
        (Role::OrderEntry, RequestKind::CancelOrder, "F"),
        (Role::OrderEntry, RequestKind::CancelReplace, "XCN"),
        (Role::OrderEntry, RequestKind::CancelAll, "q"),
        (Role::OrderEntry, RequestKind::AmendKeepPriority, "XAK"),
        (Role::OrderEntry, RequestKind::Limits, "XLQ"),
        (Role::DropCopy, RequestKind::Limits, "XLQ"),
        (Role::MarketData, RequestKind::Limits, "XLQ"),
        (Role::MarketData, RequestKind::Instruments, "x"),
        (Role::MarketData, RequestKind::MarketData, "V"),
    ] {
        let listed = layouts(role);
        let (_, layout) = listed.iter().find(|(kind, _)| kind == code).unwrap();
        let mut body = Body::default();
        render(layout, false, &mut body);
        let whole = decode(role, &message(code, &body.fields)).unwrap().body;
        let mut checked = 0;
        for node in layout.iter().filter(|node| node.required) {
            let request = rebuilt(&whole, role, |tag, value| {
                (tag != node.tag).then_some(value)
            });
            let found = refusal(build(role, kind, &request), code);
            assert_eq!(found, (node.tag, MISSING), "{role:?} {code}");
            checked += 1;
        }
        // The same for the fields of a group, in each of its entries.
        for group in layout.iter().filter(|node| node.group.is_some()) {
            let listed = group.group.iter().flatten();
            for node in listed.filter(|node| node.required) {
                for lacking in 0..ENTRIES {
                    let request = rebuilt(&whole, role, |tag, value| match value {
                        Value::Group(mut entries) if tag == group.tag => {
                            entries[lacking] = rebuilt(&entries[lacking], role, |tag, value| {
                                (tag != node.tag).then_some(value)
                            });
                            Some(Value::Group(entries))
                        }
                        value => Some(value),
                    });
                    let found = refusal(build(role, kind, &request), code);
                    assert_eq!(found, (node.tag, MISSING), "{role:?} {code}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "{role:?} {code}");
    }
}

#[test]
fn a_request_names_the_field_whose_value_it_refuses() {
    let text = |text: &str| Value::Text(SensitiveString::new(text));
    let code = |code: &str| Value::Code(code.into());
    for (role, name, value, expected) in [
        (
            Role::OrderEntry,
            "Price",
            text("do-not-repeat"),
            (44, "malformed native FIX value"),
        ),
        (
            Role::DropCopy,
            "ReqID",
            text("do-not-repeat "),
            (6136, "malformed native FIX value"),
        ),
        (
            Role::OrderEntry,
            "Price",
            Value::Amount("1".parse().unwrap()),
            (44, "FIX field value type"),
        ),
        (
            Role::OrderEntry,
            "Text",
            text("do-not-repeat\u{1}10=000"),
            (58, "FIX field framing"),
        ),
        (
            Role::MarketData,
            "SubscriptionRequestType",
            code("do-not-repeat"),
            (263, "malformed native FIX value"),
        ),
        (
            Role::MarketData,
            "SubscriptionRequestType",
            code("9"),
            (263, "FIX enum value"),
        ),
    ] {
        let found = refusal(Fields::new(role).with(name, value), name);
        assert_eq!(found, expected);
    }
}
