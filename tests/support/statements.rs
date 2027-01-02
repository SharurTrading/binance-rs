// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Changes one statement of a documented message, to check how its model reads it.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// The first documented body of one operation or event that states `pointer`.
fn documented(corpus: &str, product: &str, operation: &str, pointer: &str) -> Value {
    let corpus: Value = serde_json::from_str(corpus).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    let case = cases.iter().find(|case| {
        case["product"] == product
            && case["operation"] == operation
            && case["response"].pointer(pointer).is_some()
    });
    case.unwrap()["response"].clone()
}
/// The documented event.
pub fn event(product: &str, operation: &str) -> Value {
    let corpus = include_str!("../fixtures/stream-shapes.json");
    documented(corpus, product, operation, "")
}
/// The documented reply.
pub fn reply(product: &str, operation: &str) -> Value {
    reply_stating(product, operation, "")
}
/// The documented reply, in the form that states `pointer`.
pub fn reply_stating(product: &str, operation: &str, pointer: &str) -> Value {
    let corpus = include_str!("../fixtures/response-shapes.json");
    documented(corpus, product, operation, pointer)
}

/// Each statement at `pointer` is read, and written back exactly as sent.
pub fn assert_kept(
    document: &Value,
    pointer: &str,
    statements: &[Value],
    read: impl Fn(Value) -> Value,
) {
    for statement in statements {
        let mut changed = document.clone();
        *changed.pointer_mut(pointer).unwrap() = statement.clone();
        let read = read(changed);
        assert_eq!(read.pointer(pointer), Some(statement), "{pointer}");
    }
}
/// Decode `body` as `T` and write it back.
pub fn read_as<T: DeserializeOwned + Serialize>(body: Value) -> Value {
    serde_json::to_value(serde_json::from_value::<T>(body).unwrap()).unwrap()
}

/// Text of any form, and JSON that is no text.
pub fn statements() -> [Value; 5] {
    [
        json!("SfsR"),
        json!(""),
        json!("line\nbreak"),
        json!(7),
        json!({"id": "x"}),
    ]
}
