// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Finds every object in a message.

use serde_json::Value;

/// The JSON pointer of `value` and of everything in it that is an object, each with its place,
/// such as `.a.P[]`, where `[]` is any item of a list.
pub(super) fn objects(value: &Value) -> Vec<(String, String)> {
    let mut found = Vec::new();
    add(value, String::new(), String::new(), &mut found);
    found
}

fn add(value: &Value, pointer: String, place: String, found: &mut Vec<(String, String)>) {
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                let key = name.replace('~', "~0").replace('/', "~1");
                let (pointer, place) = (format!("{pointer}/{key}"), format!("{place}.{name}"));
                add(member, pointer, place, found);
            }
            found.push((pointer, place));
        }
        Value::Array(members) => {
            for (index, member) in members.iter().enumerate() {
                let (pointer, place) = (format!("{pointer}/{index}"), format!("{place}[]"));
                add(member, pointer, place, found);
            }
        }
        _ => {}
    }
}
