// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Issue #256 over the whole reply corpus: every documented reply of every REST and
//! WebSocket API operation, with a number in each of its objects and in the place of each.
//! <https://github.com/SharurTrading/binance-rs/issues/256>

use super::Exact;
use crate::{coinm, spot, usdm};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[path = "../../tests/support/response_shape_dispatch.rs"]
#[allow(
    clippy::duplicate_mod,
    reason = "the decode diagnostics run the same dispatch with their own check of each reply"
)]
mod dispatch;
#[path = "../../tests/support/unread.rs"]
#[allow(dead_code, reason = "this check decodes each reply as a client does")]
mod unread;

/// Integers beyond 64 and beyond 128 bits, and decimals that no float holds.
const NUMBERS: [&str; 6] = [
    "18446744073709551616",
    "-9223372036854775809",
    "99999999999999999999999999999999",
    "-9999999999999999999999999999999999999999",
    "-7.10",
    "0.1234567890123456789012345",
];
/// What the check below says of a number that the decoded reply does not show in its place.
const LOST: &str = "a number is not kept where it was sent";
/// The fields that a test adds to each object of a reply.
const ADDED: [&str; 2] = [".futureField", ".futureObject"];
/// The fields of a documented reply that no type reads: a synthetic one that no page documents,
/// and the member of the Portfolio Margin Pro account that its page says to ignore.
const UNTYPED: [&str; 2] = [".futureSessionField", ".totalAvailableBalance"];
/// Objects whose members are named by an asset or a symbol, so that each has a documented type.
const KEYED: [(&str, &str); 4] = [
    ("queryMarginAvailableInventory", "/assets"),
    (
        "portfolioMarginUmTradingQuantitativeRulesIndicators",
        "/indicators",
    ),
    ("futuresTradingQuantitativeRulesIndicators", "/indicators"),
    ("assetDetail", ""),
];
/// Spot operations with one reply on REST and the WebSocket API, where the examples of the first
/// show what those of the second leave out: a cancelled order list, and most symbol filters.
const ALSO: [([&str; 3], [&str; 3]); 2] = [
    (
        ["spot", "ws", "orderCancel"],
        ["spot", "rest", "deleteOrder"],
    ),
    (
        ["spot", "rest", "exchangeInfo"],
        ["spot", "ws", "exchangeInfo"],
    ),
];

fn numbers() -> impl Iterator<Item = Value> {
    NUMBERS
        .iter()
        .map(|digits| serde_json::from_str(digits).unwrap())
}

/// A decoded reply as JSON again, to compare with what was sent.
trait Shown {
    fn shown(&self) -> Value;
}
impl<T: Serialize> Shown for T {
    fn shown(&self) -> Value {
        serde_json::to_value(self).unwrap()
    }
}
/// A session names an API key, so it is not serializable. It shows what its model does not name.
macro_rules! session {
    ($($product:ident)+) => {$(
        impl Shown for $product::event_payloads::SessionStatus {
            fn shown(&self) -> Value {
                self.extra.as_value().clone()
            }
        }
    )+};
}
session! { spot usdm coinm }

/// What is wrong with a decoded reply, if anything.
type Checked = Result<(), String>;

/// What the dispatch checks of each reply and its model. A client decodes a reply the same way.
#[allow(
    clippy::needless_pass_by_value,
    reason = "the dispatch hands over each reply, which its other user decodes by value"
)]
fn typed<T: DeserializeOwned + Shown + unread::Unread>(sent: Value) -> Checked {
    let decoded = T::deserialize(Exact(&sent)).map_err(|error| error.to_string())?;
    let documented = |place: &String| {
        !UNTYPED.contains(&place.as_str()) && !ADDED.iter().any(|added| place.ends_with(added))
    };
    if let Some(place) = unread::places(&decoded).into_iter().find(documented) {
        return Err(format!("{place} is documented and no type reads it"));
    }
    let kept = decoded.shown();
    let numbers: Vec<_> = numbers().collect();
    for (pointer, part) in parts(&sent, String::new()) {
        if numbers.contains(part) && kept.pointer(&pointer) != Some(part) {
            return Err(format!("{LOST}: {pointer}"));
        }
    }
    Ok(())
}

/// The value and everything inside it, each with its JSON pointer.
fn parts(value: &Value, pointer: String) -> Vec<(String, &Value)> {
    let children: Vec<_> = match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(key, child)| (key.replace('~', "~0").replace('/', "~1"), child))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, child)| (index.to_string(), child))
            .collect(),
        _ => Vec::new(),
    };
    let mut parts = vec![(pointer, value)];
    for (key, child) in children {
        let pointer = format!("{}/{key}", parts[0].0);
        parts.extend(self::parts(child, pointer));
    }
    parts
}

/// Every documented reply, with its product, transport and operation.
fn replies(corpus: &Value) -> Vec<([&str; 3], &Value)> {
    let mut replies = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        let operation =
            ["product", "transport", "operation"].map(|key| case[key].as_str().unwrap());
        replies.push((operation, &case["response"]));
        for (shown, also) in ALSO {
            if operation == shown {
                replies.push((also, &case["response"]));
            }
        }
    }
    replies
}

/// Change each object of every documented reply in turn, and collect what the check says.
fn check_each_object(
    change: impl Fn(&mut Value, Value),
    is_failure: impl Fn((&str, &str), &Checked) -> bool,
) -> Vec<String> {
    let corpus =
        serde_json::from_str(include_str!("../../tests/fixtures/response-shapes.json")).unwrap();
    let mut failures = Vec::new();
    for ([product, transport, operation], reply) in replies(&corpus) {
        for (pointer, part) in parts(reply, String::new()) {
            if !part.is_object() {
                continue;
            }
            for number in numbers() {
                let shown = format!("{product}/{transport}/{operation} {pointer} with {number}");
                let mut changed = reply.clone();
                change(changed.pointer_mut(&pointer).unwrap(), number);
                let result = dispatch::check(product, transport, operation, changed);
                if is_failure((operation, &pointer), &result) {
                    failures.push(format!("{shown}: {result:?}"));
                }
            }
        }
    }
    failures
}

#[test]
fn a_number_in_a_field_no_model_names_never_costs_the_reply() {
    let failures = check_each_object(
        |object, number| {
            let nested = json!({"futureRows": [number, [{"futureId": number}]]});
            let object = object.as_object_mut().unwrap();
            object.insert("futureField".to_owned(), number);
            object.insert("futureObject".to_owned(), nested);
        },
        |object, result| result.is_err() != KEYED.contains(&object),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_number_is_never_read_as_an_object_without_members() {
    let failures = check_each_object(
        |object, number| *object = number,
        |_, result| matches!(result, Err(error) if error.starts_with(LOST)),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
