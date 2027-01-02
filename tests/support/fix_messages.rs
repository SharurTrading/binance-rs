// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! FIX text messages of every kind, written from the official dictionaries.

use binance_client::spot::fix::Role;
use serde_json::Value as Json;
use std::{collections::BTreeMap, fmt::Write as _, ops::Range};

pub const ROLES: [Role; 3] = [Role::OrderEntry, Role::DropCopy, Role::MarketData];
/// Entries that [`render`] writes into every group.
pub const ENTRIES: usize = 2;
/// One field of a message in the official dictionary, with its own fields if it is a group.
pub struct Node {
    pub tag: u32,
    pub value: String,
    /// Whether the message, or every entry of the group, has to hold the field.
    pub required: bool,
    pub group: Option<Vec<Node>>,
}
/// A message kind and everything its dictionary entry lists, components resolved.
pub type Layout = (String, Vec<Node>);

pub fn layouts(role: Role) -> Vec<Layout> {
    let raw = match role {
        Role::MarketData => include_str!("../../schema/spot/fix-md.json"),
        _ => include_str!("../../schema/spot/fix-oe.json"),
    };
    let root: Json = serde_json::from_str(raw).unwrap();
    let section = |kind: &str| {
        let sections = root["schema"]["children"].as_array().unwrap();
        children(sections.iter().find(|s| s["kind"] == kind).unwrap())
    };
    let named = |kind| -> BTreeMap<&str, &Json> {
        let nodes = section(kind).iter();
        nodes.map(|n| (n["name"].as_str().unwrap(), n)).collect()
    };
    let (fields, components) = (named("fields"), named("components"));
    section("messages")
        .iter()
        .map(|message| {
            (
                message["msgtype"].as_str().unwrap().to_owned(),
                nodes(children(message), &fields, &components, true),
            )
        })
        .collect()
}
fn children(node: &Json) -> &[Json] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}
fn nodes(
    listed: &[Json],
    fields: &BTreeMap<&str, &Json>,
    components: &BTreeMap<&str, &Json>,
    required: bool,
) -> Vec<Node> {
    let mut output = Vec::new();
    for node in listed {
        let name = node["name"].as_str().unwrap();
        let required = required && node["required"] == "Y";
        if node["kind"] == "component" {
            let listed = children(components[name]);
            output.extend(nodes(listed, fields, components, required));
            continue;
        }
        let field = fields[name];
        output.push(Node {
            tag: field["number"].as_str().unwrap().parse().unwrap(),
            value: example(field),
            required,
            group: (node["kind"] == "group")
                .then(|| nodes(children(node), fields, components, true)),
        });
    }
    output
}
fn example(field: &Json) -> String {
    if let Some(value) = children(field).first() {
        return value["enum"].as_str().unwrap().into();
    }
    match (
        field["name"].as_str().unwrap(),
        field["type"].as_str().unwrap(),
    ) {
        ("Symbol" | "CounterSymbol", _) => "BTCUSDT",
        ("MiscFeeCurr", _) | (_, "CURRENCY") => "BNB",
        (_, "BOOLEAN") => "Y",
        (_, "UTCTIMESTAMP") => "20270101-01:02:03.000001",
        _ => "1",
    }
    .into()
}

/// The fields of a message as written, and where each group and its entries stand.
#[derive(Default)]
pub struct Body {
    pub fields: Vec<(u32, String)>,
    pub groups: Vec<Written>,
}
pub struct Written {
    /// Index of the field that states the count.
    pub count: usize,
    /// Indexes of the fields of each entry, those of the groups nested in it included.
    pub entries: Vec<Range<usize>>,
}
/// Write the listed fields in dictionary order, each group with [`ENTRIES`] entries.
/// Without `optional`, only groups and required fields are written.
pub fn render(listed: &[Node], optional: bool, body: &mut Body) {
    for node in listed {
        if let Some(group) = &node.group {
            let count = body.fields.len();
            body.fields.push((node.tag, ENTRIES.to_string()));
            let mut entries = Vec::new();
            for _ in 0..ENTRIES {
                let start = body.fields.len();
                render(group, optional, body);
                entries.push(start..body.fields.len());
            }
            body.groups.push(Written { count, entries });
        } else if optional || node.required {
            body.fields.push((node.tag, node.value.clone()));
        }
    }
}
pub fn header(kind: &str, sequence: u32) -> String {
    format!("35={kind}|34={sequence}|49=SPOT|56=CLIENT|52=20270101-01:02:03.000001|")
}
pub fn frame(body: &str) -> Vec<u8> {
    let body = body.replace('|', "\x01");
    let mut message = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
    let sum = message.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    message.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    message
}
pub fn message(kind: &str, fields: &[(u32, String)]) -> Vec<u8> {
    let mut body = header(kind, 2);
    for (tag, value) in fields {
        write!(body, "{tag}={value}|").unwrap();
    }
    frame(&body)
}
/// Byte offset of one field, counted from the start of the frame.
pub fn offset(frame: &[u8], fields: &[(u32, String)], index: usize) -> usize {
    let tail: usize = fields[index..]
        .iter()
        .map(|(tag, value)| tag.to_string().len() + value.len() + 2)
        .sum();
    frame.len() - "10=000|".len() - tail
}
