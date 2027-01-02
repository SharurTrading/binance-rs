// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Puts every number an official example states to its model as text that is no number.

use serde_json::Value;
use std::collections::BTreeSet;

/// A case that merges the fields of two alternatives into one object, which no model has.
/// Its option filter is a price filter that also states the members of a lot size filter.
const MERGED: &str = "json-0760";

/// The pointer of each number in `value`, quoted or not, and its path. A path gives a
/// position only inside a row, where the position is the column.
fn numbers(value: &Value, pointer: &str, path: &str, found: &mut Vec<(String, String)>) {
    match value {
        // A venue refusal keeps its members as evidence and delivers none as an amount.
        Value::Object(members)
            if members
                .get("code")
                .and_then(Value::as_i64)
                .is_some_and(|code| code < 0) => {}
        Value::Object(members) => {
            for (name, member) in members {
                let key = name.replace('~', "~0").replace('/', "~1");
                let path = format!("{path}.{name}");
                numbers(member, &format!("{pointer}/{key}"), &path, found);
            }
        }
        Value::Array(items) => {
            for (position, item) in items.iter().enumerate() {
                let path = if path.ends_with("[]") {
                    format!("{path}[{position}]")
                } else {
                    format!("{path}[]")
                };
                numbers(item, &format!("{pointer}/{position}"), &path, found);
            }
        }
        Value::Number(_) => found.push((pointer.into(), path.into())),
        Value::String(text) if binance_client::Decimal::from_str_exact(text).is_ok() => {
            found.push((pointer.into(), path.into()));
        }
        _ => {}
    }
}

/// Fields whose text is a number only in an example: the operations, with none for every
/// one, the fields, and what they are.
pub(super) type Text = (
    &'static [&'static str],
    &'static [&'static str],
    &'static str,
);

/// Assert that `check` refuses each documented number once it is not a number, except in
/// the fields `text` lists. A listed field that no case needs fails too.
pub(super) fn assert_refused_when_malformed(
    corpus: &Value,
    text: &[Text],
    check: impl Fn(&Value, Value) -> Result<(), String>,
) {
    let (mut delivered, mut needed) = (BTreeSet::new(), BTreeSet::new());
    for case in corpus["cases"].as_array().unwrap() {
        if case["id"] == MERGED {
            continue;
        }
        let body = case["unwrap"]
            .as_str()
            .map_or(&case["response"], |field| &case["response"][field]);
        let operation = case["operation"].as_str().unwrap();
        let mut found = Vec::new();
        numbers(body, "", "", &mut found);
        for (pointer, path) in found {
            let mut malformed = body.clone();
            *malformed.pointer_mut(&pointer).unwrap() = "garbage".into();
            if check(case, malformed).is_err() {
                continue;
            }
            let name = path.rsplit('.').next().unwrap();
            let listed = text.iter().find_map(|(operations, fields, what)| {
                let field = fields.iter().find(|field| **field == name)?;
                (operations.is_empty() || operations.contains(&operation)).then_some((field, what))
            });
            if let Some(listed) = listed {
                needed.insert(listed);
            } else {
                let (product, transport) = (&case["product"], &case["transport"]);
                delivered.insert(format!("{product} {transport} {operation} {path}"));
            }
        }
    }
    assert!(delivered.is_empty(), "accepted as text: {delivered:#?}");
    let unused: Vec<_> = text
        .iter()
        .flat_map(|(_, fields, what)| fields.iter().map(move |field| (field, what)))
        .filter(|listed| !needed.contains(listed))
        .collect();
    assert!(unused.is_empty(), "listed but not needed: {unused:?}");
}
