// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Checks that every field of a documented message reaches a typed field of its model.

use super::{objects::objects, unread::Checked};
use serde_json::Value;
use std::collections::BTreeSet;

/// Fields that no type reads on purpose: the operations, the places, and why.
pub(super) type Untyped = (
    &'static [&'static str],
    &'static [&'static str],
    &'static str,
);

/// The event or reply of `case`, without the wrapper of a combined stream.
pub(super) fn message(case: &Value) -> &Value {
    case["unwrap"]
        .as_str()
        .map_or(&case["response"], |field| &case["response"][field])
}

/// Assert that each documented message decodes and that its model reads every field, except
/// those `untyped` lists. A listed field that no message needs fails too.
pub(super) fn assert_every_field_is_read(
    corpus: &Value,
    untyped: &[Untyped],
    check: impl Fn(&Value, Value) -> Checked,
) {
    let (mut failures, mut needed) = (Vec::new(), BTreeSet::new());
    for case in corpus["cases"].as_array().unwrap() {
        let operation = case["operation"].as_str().unwrap();
        let name = format!("{} {} {operation}", case["id"], case["product"]);
        let unread = match check(case, message(case).clone()) {
            Ok(unread) => unread,
            Err(error) => {
                failures.push(format!("{name} does not decode: {error}"));
                continue;
            }
        };
        for place in unread {
            let listed = untyped.iter().find_map(|(operations, places, _)| {
                let listed = places.iter().find(|listed| **listed == place)?;
                operations.contains(&operation).then_some(listed)
            });
            if listed.is_some() {
                needed.insert((operation, place));
            } else {
                failures.push(format!("{name} leaves {place} unread"));
            }
        }
    }
    for (operations, places, reason) in untyped {
        for (operation, place) in operations
            .iter()
            .flat_map(|operation| places.iter().map(move |place| (*operation, *place)))
        {
            if !needed.contains(&(operation, place.to_owned())) {
                failures.push(format!(
                    "{operation} {place} is listed, not needed: {reason}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Assert that the check sees every depth: a field added to any object of any documented
/// message is named at its place. Only `maps`, objects whose names are data, refuse it.
pub(super) fn assert_an_added_field_is_never_missed(
    corpus: &Value,
    maps: &[(&str, &str)],
    check: impl Fn(&Value, Value) -> Checked,
) {
    let mut missed = BTreeSet::new();
    for case in corpus["cases"].as_array().unwrap() {
        let operation = case["operation"].as_str().unwrap();
        for (pointer, place) in objects(message(case)) {
            let mut message = message(case).clone();
            message.pointer_mut(&pointer).unwrap()["addedField"] = "added".into();
            let added = format!("{place}.addedField");
            let seen = match check(case, message) {
                // What is inside an unread field is unread with it.
                Ok(unread) => unread.iter().any(|unread| {
                    added
                        .strip_prefix(unread)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
                }),
                Err(_) => maps.contains(&(operation, &place)),
            };
            if !seen {
                missed.insert(format!("{} {operation} {added}", case["product"]));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}
