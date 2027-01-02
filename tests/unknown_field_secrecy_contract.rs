// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A field that no model names never appears in the `Debug` output of the reply or event that
//! holds it, in any product. It could name a credential or an account.
#![allow(clippy::unwrap_used, reason = "synthetic protocol assertions")]
#[path = "support/response_shape_dispatch.rs"]
mod replies;
#[path = "support/stream_shape_dispatch.rs"]
mod streams;

use serde_json::Value;
use std::fmt::Debug;

const SECRET: &str = "synthetic-secret";

/// What both dispatches check: the secret is in the message, and not in what logging prints.
fn known<T: Debug>(decoded: &T, _unknown: impl FnOnce(&T) -> bool) -> Result<(), String> {
    if format!("{decoded:?}").contains(SECRET) {
        return Err("an unknown field is shown".into());
    }
    Ok(())
}

fn typed<T: serde::de::DeserializeOwned + Debug>(
    value: Value,
    unknown: impl FnOnce(&T) -> bool,
) -> Result<(), String> {
    let decoded: T = serde_json::from_value(value).map_err(|error| error.to_string())?;
    known(&decoded, unknown)
}

/// Pointers of `value` and everything in it that is an object.
fn objects(value: &Value, path: String, found: &mut Vec<String>) {
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                let name = name.replace('~', "~0").replace('/', "~1");
                objects(member, format!("{path}/{name}"), found);
            }
            found.push(path);
        }
        Value::Array(members) => {
            for (index, member) in members.iter().enumerate() {
                objects(member, format!("{path}/{index}"), found);
            }
        }
        _ => {}
    }
}

/// Maps whose names are data, such as symbols. They have no unknown field, and refuse the secret.
fn is_map(operation: &str, pointer: &str) -> bool {
    matches!(pointer, "/indicators" | "/assets") || (operation, pointer) == ("assetDetail", "")
}

/// Put the secret in each object of each message in turn, and decode it.
fn check(corpus: &str, check: impl Fn(&Value, Value) -> Result<(), String>) {
    let corpus: Value = serde_json::from_str(corpus).unwrap();
    let mut failures = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        let message = case["unwrap"]
            .as_str()
            .map_or(&case["response"], |field| &case["response"][field]);
        let mut pointers = Vec::new();
        objects(message, String::new(), &mut pointers);
        for pointer in pointers {
            let mut message = message.clone();
            message.pointer_mut(&pointer).unwrap()["futureField"] = SECRET.into();
            let operation = case["operation"].as_str().unwrap();
            if let Err(error) = check(case, message)
                && !is_map(operation, &pointer)
            {
                failures.push(format!(
                    "{} {}/{operation} {pointer}: {error}",
                    case["id"], case["product"]
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn no_reply_shows_a_field_its_model_does_not_name() {
    check(
        include_str!("fixtures/response-shapes.json"),
        |case, reply| {
            replies::check(
                case["product"].as_str().unwrap(),
                case["transport"].as_str().unwrap(),
                case["operation"].as_str().unwrap(),
                reply,
            )
        },
    );
}

#[test]
fn no_event_shows_a_field_its_model_does_not_name() {
    check(
        include_str!("fixtures/stream-shapes.json"),
        |case, event| streams::check(case["model"].as_str().unwrap(), event),
    );
}
