// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Issue #257 over the whole reply corpus: every documented reply of every REST and
//! WebSocket API operation, with each of its members refused in turn.
//! <https://github.com/SharurTrading/binance-rs/issues/257>

use super::corpus::{SECRET, VAGUE, WIDE, members, wide};
use super::refused_reply;
use crate::{MalformedField, core::exact::Exact};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

#[path = "../../tests/support/response_shape_dispatch.rs"]
mod dispatch;

thread_local! {
    /// How many refusals the case at hand showed.
    static REFUSALS: Cell<usize> = const { Cell::new(0) };
    /// Every place whose members are keyed by data, which a path does not show.
    static KEYED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// What a model refuses in a reply, as its operation reports it.
fn refusal<T: DeserializeOwned>(reply: &Value) -> Option<MalformedField> {
    T::deserialize(Exact(reply))
        .is_err()
        .then(|| refused_reply::<T>(reply))
}

/// The fields of a reply whose refusal hides them.
type Checked = Result<(), String>;

/// What the dispatch checks of each documented reply and its model.
#[allow(
    clippy::needless_pass_by_value,
    reason = "the dispatch hands over each reply, which its other user decodes by value"
)]
fn typed<T: DeserializeOwned>(value: Value) -> Checked {
    check(&value, refusal::<T>)
}

/// Whether `field` is `path`, or a member inside it, with at least one key that no model
/// names shown as `*`.
fn unnamed(path: &str, field: &str) -> bool {
    let mut shown = field.split('.');
    field.contains('*')
        && path.split('.').all(|key| {
            let index = key.find('[').map_or("", |at| &key[at..]);
            shown.next().is_some_and(|shown| {
                shown == key
                    || shown
                        .strip_prefix('*')
                        .is_some_and(|at| at.starts_with(index))
            })
        })
}

fn check(reply: &Value, refusal: fn(&Value) -> Option<MalformedField>) -> Result<(), String> {
    if let Some(refused) = refusal(reply) {
        return Err(format!("the documented reply is refused: {refused:?}"));
    }
    let mut fields = Vec::new();
    members(reply, "", "", &mut fields);
    let mut failures = Vec::new();
    for (pointer, path) in &fields {
        let mut changed = reply.clone();
        for value in [
            json!(SECRET),
            json!(format!("x`, expected {SECRET}")),
            json!("refused part at `x`, expected y"),
            json!("missing field `x`"),
            json!("\u{1}"),
            json!({SECRET: SECRET}),
            json!([SECRET]),
            json!(true),
            json!(-7),
            json!(""),
            Value::Null,
        ]
        .into_iter()
        .chain(WIDE.map(wide))
        {
            changed.pointer_mut(pointer).unwrap().clone_from(&value);
            let Some(MalformedField { field, expected }) = refusal(&changed) else {
                continue;
            };
            REFUSALS.set(REFUSALS.get() + 1);
            if let Some((place, _)) = field.split_once('*') {
                KEYED.with_borrow_mut(|keyed| keyed.insert(place.to_owned()));
            }
            // A member inside the value sent may be what was refused.
            let inside = field.strip_prefix(path.as_str()).unwrap_or("outside");
            let named =
                inside.is_empty() || inside.starts_with(['.', '[']) || unnamed(path, &field);
            let shown = format!("{field} {expected}");
            if !named
                || VAGUE.contains(&expected.as_str())
                || shown.contains(SECRET)
                || WIDE.iter().any(|digits| shown.contains(digits))
            {
                failures.push(format!("{path} = {value}: {field}, expected {expected}"));
            }
        }
        // The same member, absent.
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let mut changed = reply.clone();
        let Some(parent) = changed.pointer_mut(parent).unwrap().as_object_mut() else {
            continue;
        };
        parent.remove(key);
        if let Some(MalformedField { field, expected }) = refusal(&changed)
            && (field != *path && !unnamed(path, &field) || expected != "a required field")
        {
            failures.push(format!("without {path}: {field}, expected {expected}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n  "))
    }
}

#[test]
fn every_refused_field_of_every_documented_reply_is_named_with_its_type_and_without_its_value() {
    let corpus: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/response-shapes.json")).unwrap();
    let mut failures = Vec::new();
    let mut refused = BTreeMap::<(&str, &str), usize>::new();
    for case in corpus["cases"].as_array().unwrap() {
        let [product, transport, operation] =
            ["product", "transport", "operation"].map(|key| case[key].as_str().unwrap());
        REFUSALS.set(0);
        if let Err(error) = dispatch::check(product, transport, operation, case["response"].clone())
        {
            failures.push(format!("{product}/{transport}/{operation}:\n  {error}"));
        }
        *refused.entry((product, transport)).or_default() += REFUSALS.take();
    }
    assert!(
        failures.is_empty(),
        "{} replies hide the field at fault:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(refused.values().all(|count| *count > 0), "{refused:?}");
    // By asset in the Wallet asset details and the Margin inventory, and by symbol in the
    // trading rule indicators.
    assert_eq!(
        KEYED.take().into_iter().collect::<Vec<_>>(),
        ["", "assets.", "indicators."]
    );
}

/// Neither an object nor an array, whatever a model of optional members would make of it.
#[test]
fn a_reply_that_is_neither_one_row_nor_a_list_is_refused_as_a_whole() {
    use crate::core_trading::spot::{rest_models, ws_models};
    // No native type holds the last of these exactly.
    for reply in [json!(SECRET), json!(1), Value::Null, wide("1.10")] {
        for refused in [
            refusal::<rest_models::TickerResponse>(&reply),
            refusal::<ws_models::TickerPriceResponse>(&reply),
        ] {
            let MalformedField { field, expected } = refused.unwrap();
            let whole = (field.as_str(), expected.as_str());
            assert_eq!(whole, ("(reply)", "an object or an array"), "{reply}");
        }
        // A caller that decodes the public model itself is refused too.
        assert!(serde_json::from_value::<rest_models::TickerResponse>(reply).is_err());
    }
}
