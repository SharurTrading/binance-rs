// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Every pinned binary template and its documented native response associations.
#![allow(clippy::unwrap_used, clippy::panic, reason = "synthetic wire corpus")]
use binance_client::spot::{fix, sbe};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use unread::{Checked, typed};
#[path = "support/binary_shape_dispatch.rs"]
mod dispatch;
#[path = "support/unread.rs"]
mod unread;

/// Fields that no type reads on purpose: the place and the models. SBE has one reply for every
/// kind of order, but smart order routing and the legacy OCO refuse the parameter that this
/// field repeats:
/// <https://github.com/binance/binance-spot-api-docs/blob/master/faqs/quoteNotionalLimit.md>.
const NEVER_SENT: &[(&str, &[&str])] = &[
    (
        ".quoteNotionalLimit",
        &[
            "binance_client::spot::rest_models::SorOrderResponse",
            "binance_client::spot::ws_models::SorOrderPlaceResponse",
        ],
    ),
    (
        ".orderReports[].quoteNotionalLimit",
        &[
            "binance_client::spot::rest_models::OrderOcoResponse",
            "binance_client::spot::ws_models::OrderListPlaceResponse",
        ],
    ),
];

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn bytes(case: &Value) -> Vec<u8> {
    case["hex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn decode(case: &Value) -> Result<Value, binance_client::Error> {
    let wire = bytes(case);
    let role = if case["role"] == "market_data" {
        fix::Role::MarketData
    } else {
        fix::Role::OrderEntry
    };
    match case["protocol"].as_str().unwrap() {
        "api" => sbe::decode_api::<Value>(&wire),
        "market" => sbe::decode_market(&wire).map(|_| Value::Null),
        "fix" => fix::decode_sbe(role, &wire).map(|_| Value::Null),
        "oe" => fix::decode(fix::Role::OrderEntry, &wire).map(|_| Value::Null),
        "md" => fix::decode(fix::Role::MarketData, &wire).map(|_| Value::Null),
        _ => panic!("unknown binary corpus protocol"),
    }
}

fn assertions(case: &Value, value: &Value) {
    for assertion in case["assertions"].as_array().unwrap() {
        let actual = value.pointer(assertion["path"].as_str().unwrap());
        if assertion["absent"] == true {
            assert!(actual.is_none(), "{}: {assertion}", case["id"]);
        } else if let Some(length) = assertion.get("array_length") {
            assert_eq!(
                actual.unwrap().as_array().unwrap().len() as u64,
                length.as_u64().unwrap(),
                "{}",
                case["id"]
            );
        } else {
            assert_eq!(
                actual,
                Some(&assertion["equals"]),
                "{}: {assertion}",
                case["id"]
            );
        }
    }
}

#[test]
fn every_binary_template_and_native_projection_has_the_expected_disposition() {
    let corpus = json(include_str!("fixtures/binary-shapes.json"));
    let (mut failures, mut needed) = (Vec::new(), BTreeSet::new());
    for case in corpus["cases"].as_array().unwrap() {
        let result = decode(case);
        if case["generic_expectation"] != "decoded" {
            assert!(result.is_err(), "{} must refuse", case["id"]);
            continue;
        }
        let value = result.unwrap_or_else(|e| panic!("{}: {e}", case["id"]));
        assertions(case, &value);
        for check in case["native_checks"].as_array().unwrap() {
            let (id, model) = (&case["id"], check["model"].as_str().unwrap());
            let value = value.pointer(check["value_path"].as_str().unwrap());
            let mut read = dispatch::check(model, value.unwrap().clone());
            if let Ok(unread) = &mut read {
                unread.retain(|unread| {
                    let listed = NEVER_SENT
                        .iter()
                        .any(|(place, models)| place == unread && models.contains(&model));
                    if listed {
                        needed.insert(model.to_owned());
                    }
                    !listed
                });
            }
            let expected = match check["expectation"].as_str().unwrap() {
                "refused_missing_subscription_identity" => read.is_err(),
                "decoded_unknown_evidence" => read.as_ref().is_ok_and(|unread| !unread.is_empty()),
                _ => read.as_ref().is_ok_and(Vec::is_empty),
            };
            if !expected {
                failures.push(format!("{id} {model}: {read:?}"));
            }
        }
    }
    for (place, models) in NEVER_SENT {
        for model in models.iter().filter(|model| !needed.contains(**model)) {
            failures.push(format!("{model} {place} is listed, not needed"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Add to `found` the place of every field of `schema` that only the SBE schema states, such as
/// `.orderReports[].orderCapacity`. A field inside one is another.
fn only_in_sbe(
    schema: &Value,
    components: &Value,
    place: &str,
    inside: bool,
    found: &mut BTreeSet<String>,
) {
    const SBE: &str = "https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/";
    if let Some(reference) = schema["$ref"].as_str() {
        let (_, name) = reference.rsplit_once('/').unwrap();
        return only_in_sbe(&components[name], components, place, inside, found);
    }
    for option in schema["oneOf"].as_array().into_iter().flatten() {
        only_in_sbe(option, components, place, inside, found);
    }
    for (name, field) in schema["properties"].as_object().into_iter().flatten() {
        let place = format!("{place}.{name}");
        let source = field["x-evidence"]["source"].as_str();
        let inside = inside || source.is_some_and(|source| source.starts_with(SBE));
        only_in_sbe(field, components, &place, inside, found);
        if inside {
            found.insert(place);
        }
    }
    if schema["items"].is_object() {
        let place = format!("{place}[]");
        only_in_sbe(&schema["items"], components, &place, inside, found);
    }
}

/// Add to `found` the place of every field that `message` states.
fn stated(message: &Value, place: &str, found: &mut BTreeSet<String>) {
    match message {
        Value::Object(members) => {
            for (name, member) in members {
                let place = format!("{place}.{name}");
                stated(member, &place, found);
                found.insert(place);
            }
        }
        Value::Array(items) => {
            let place = format!("{place}[]");
            for item in items {
                stated(item, &place, found);
            }
        }
        _ => {}
    }
}

/// A misspelled field of a model fails a test only where a message states that field. No JSON
/// page shows the fields that only the SBE schema states, so this asks for a message of each.
#[test]
fn every_field_that_only_sbe_states_is_read_from_a_message() {
    let replies = json(include_str!("fixtures/response-shapes.json"));
    let events = json(include_str!("fixtures/stream-shapes.json"));
    let binary = json(include_str!("fixtures/binary-shapes.json"));
    let named = |model: &Value| model.as_str().unwrap().replace("::core_trading::", "::");

    // What the messages of each model state.
    let mut messages = BTreeMap::<String, BTreeSet<String>>::new();
    for case in binary["cases"].as_array().unwrap() {
        for check in case["native_checks"].as_array().unwrap() {
            if check["expectation"] == "decoded_known" {
                let message = decode(case).unwrap();
                let message = message.pointer(check["value_path"].as_str().unwrap());
                let found = messages.entry(named(&check["model"])).or_default();
                stated(message.unwrap(), "", found);
            }
        }
    }
    let mut models = BTreeMap::new();
    for operation in replies["operations"].as_array().unwrap() {
        let key = ["product", "transport", "operation"].map(|key| operation[key].as_str());
        models.insert(key.map(Option::unwrap), named(&operation["model"]));
    }
    for case in replies["cases"].as_array().unwrap() {
        let key = ["product", "transport", "operation"].map(|key| case[key].as_str().unwrap());
        let found = messages.entry(models[&key].clone()).or_default();
        stated(&case["response"], "", found);
    }
    for case in events["cases"].as_array().unwrap() {
        let key = ["product", "operation"].map(|key| case[key].as_str().unwrap());
        models.insert([key[0], "streams", key[1]], named(&case["model"]));
    }

    let (mut missing, mut checked) = (Vec::new(), 0);
    for (transport, envelope, facts) in [
        ("rest", "", include_str!("../schema/spot-rest.json")),
        ("ws", ".result", include_str!("../schema/spot-ws.json")),
        ("streams", "", include_str!("../schema/spot-streams.json")),
    ] {
        let facts = json(facts);
        let components = &facts["components"]["schemas"];
        let replies = facts["operations"].as_array().unwrap().iter();
        let replies = replies.flat_map(|operation| {
            let bodies = operation["responses"].as_object().unwrap().values();
            bodies.map(|body| {
                let id = operation["operationId"].as_str().unwrap();
                (id, &body["content"]["application/json"]["schema"])
            })
        });
        let events = components.as_object().unwrap().iter();
        let events = events
            .filter(|(_, schema)| transport == "streams" && schema["properties"]["e"].is_object());
        for (id, schema) in replies.chain(events.map(|(id, schema)| (id.as_str(), schema))) {
            let mut fields = BTreeSet::new();
            only_in_sbe(schema, components, "", false, &mut fields);
            for place in fields {
                checked += 1;
                let model = &models[&["spot", transport, id]];
                let place = place.strip_prefix(envelope).unwrap();
                if !messages
                    .get(model)
                    .is_some_and(|found| found.contains(place))
                {
                    missing.push(format!("{transport} {id} {place}"));
                }
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
    assert!(checked > 70, "{checked}");
}
