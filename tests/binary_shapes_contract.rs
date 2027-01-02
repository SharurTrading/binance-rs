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

/// Fields that no fixture states with a value, and what there is instead. Only a field whose type
/// no page declares belongs here. The audit page names it too.
const WITHOUT_A_VALUE: &[(&str, &str)] = &[(
    "coinm-rest fundingInfo [].updateTime",
    "null in the recorded reply; the page does not list it",
)];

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

/// The schema itself, which the facts may name by reference.
fn resolved<'a>(schema: &'a Value, components: &'a Value) -> &'a Value {
    schema["$ref"].as_str().map_or(schema, |reference| {
        let (_, name) = reference.rsplit_once('/').unwrap();
        resolved(&components[name], components)
    })
}

/// The result of a WebSocket API reply, whose facts describe the envelope around it too.
fn result(reply: &Value, components: &Value) -> Value {
    if let Some(alternatives) = reply["oneOf"].as_array() {
        let results = alternatives.iter().map(|reply| result(reply, components));
        return serde_json::json!({ "oneOf": Vec::from_iter(results) });
    }
    let result = &resolved(reply, components)["properties"]["result"];
    assert!(result.is_object(), "{reply} names no result");
    result.clone()
}

/// Whether `message` is of this one of the `alternatives` of a `oneOf`: a list or not, with every
/// field that the alternative requires, none that only another one names, and its one value of
/// each field that has only one, such as `filterType`. A cancelled order list can state every
/// field that a cancelled order requires, but it also names its `orders`, so the decoder never
/// reads it as an order.
fn is_of(alternative: &Value, alternatives: &[&Value], message: &Value) -> bool {
    let names = |schema: &Value, name: &str| schema["properties"].get(name).is_some();
    let mut required = alternative["required"].as_array().into_iter().flatten();
    let mut stated = message.as_object().into_iter().flatten();
    let mut fields = alternative["properties"].as_object().into_iter().flatten();
    message.is_array() == (alternative["type"] == "array")
        && required.all(|name| message.get(name.as_str().unwrap()).is_some())
        && stated.all(|(name, _)| {
            names(alternative, name) || !alternatives.iter().any(|other| names(other, name))
        })
        && fields.all(|(name, field)| match field["enum"].as_array() {
            Some(only) if only.len() == 1 => message.get(name) == only.first(),
            _ => true,
        })
}

/// Whether decoding `value` tests the type of `field`. A null or an empty list fits any type. The
/// catalog prints a null as the text "null" and an empty list as a list of one empty text. An empty
/// text is no value either where the facts name a decoder that reads it as none.
fn is_value(field: &Value, value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) if text.is_empty() => {
            let decoder = field["x-deserialize-with"].as_str().unwrap_or_default();
            field["x-decimal-unavailable"] != "" && !decoder.contains("empty")
        }
        Value::String(text) => text != "null",
        Value::Array(items) => items
            .iter()
            .any(|item| item != "" && is_value(&field["items"], item)),
        Value::Object(members) => !members.is_empty(),
        _ => true,
    }
}

/// Add to `missing` the place of every field of `schema` that none of `messages` states with a
/// value, such as `.orderReports[].orderCapacity`. Each alternative of a `oneOf` needs a message of
/// its own. Returns how many fields there are.
fn unstated(
    schema: &Value,
    components: &Value,
    messages: &[&Value],
    place: &str,
    missing: &mut Vec<String>,
) -> usize {
    let schema = resolved(schema, components);
    let mut checked = 0;
    let options = schema["oneOf"].as_array().into_iter().flatten();
    let options = Vec::from_iter(options.map(|option| resolved(option, components)));
    for message in messages.iter().filter(|message| message.is_object()) {
        let of = options
            .iter()
            .filter(|option| is_of(option, &options, message));
        assert!(of.count() < 2, "{place} is of two alternatives: {message}");
    }
    for option in &options {
        let messages = messages.iter().copied();
        let messages = messages.filter(|message| is_of(option, &options, message));
        let messages = Vec::from_iter(messages);
        checked += unstated(option, components, &messages, place, missing);
    }
    for (name, field) in schema["properties"].as_object().into_iter().flatten() {
        let place = format!("{place}.{name}");
        let values = messages.iter().filter_map(|message| message.get(name));
        let messages = Vec::from_iter(values.filter(|value| is_value(field, value)));
        if messages.is_empty() {
            missing.push(place.clone());
        }
        checked += 1 + unstated(field, components, &messages, &place, missing);
    }
    if schema["items"].is_object() {
        let items = messages.iter().filter_map(|message| message.as_array());
        let (items, place) = (Vec::from_iter(items.flatten()), format!("{place}[]"));
        checked += unstated(&schema["items"], components, &items, &place, missing);
    }
    let values = &schema["additionalProperties"];
    if values.is_object() {
        let members = messages.iter().filter_map(|message| message.as_object());
        let members = Vec::from_iter(members.flat_map(|members| members.values()));
        checked += unstated(values, components, &members, &format!("{place}.*"), missing);
    }
    checked
}

/// Every message of each model in the three corpora, and the model of each operation.
type Messages = (BTreeMap<String, Vec<Value>>, BTreeMap<[String; 3], String>);

/// A case whose note has one of the `left_out` words gives no message.
fn messages_of_each_model(left_out: &[&str]) -> Messages {
    let replies = json(include_str!("fixtures/response-shapes.json"));
    let events = json(include_str!("fixtures/stream-shapes.json"));
    let binary = json(include_str!("fixtures/binary-shapes.json"));
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let named = |model: &Value| text(model).replace("::core_trading::", "::");
    let reply = |case: &Value| ["product", "transport", "operation"].map(|key| text(&case[key]));
    let counts = |case: &Value| {
        let note = case["note"].as_str().unwrap_or_default();
        !left_out.iter().any(|words| note.contains(words))
    };

    let (mut messages, mut models) = (BTreeMap::<_, Vec<Value>>::new(), BTreeMap::new());
    for operation in replies["operations"].as_array().unwrap() {
        models.insert(reply(operation), named(&operation["model"]));
    }
    for case in replies["cases"].as_array().unwrap() {
        let stated = messages.entry(models[&reply(case)].clone()).or_default();
        stated.extend(counts(case).then(|| case["response"].clone()));
    }
    for case in events["cases"].as_array().unwrap() {
        let model = named(&case["model"]);
        let message = case["unwrap"].as_str();
        let message = message.map_or(&case["response"], |field| &case["response"][field]);
        let stated = messages.entry(model.clone()).or_default();
        stated.extend(counts(case).then(|| message.clone()));
        let event = [
            text(&case["product"]),
            "streams".into(),
            text(&case["operation"]),
        ];
        models.insert(event, model);
    }
    for case in binary["cases"].as_array().unwrap() {
        for check in case["native_checks"].as_array().unwrap() {
            if check["expectation"] == "decoded_known" {
                let message = decode(case).unwrap();
                let message = message.pointer(check["value_path"].as_str().unwrap());
                let stated = messages.entry(named(&check["model"])).or_default();
                stated.push(message.unwrap().clone());
            }
        }
    }
    (messages, models)
}

/// Every field that the facts name in a reply or an event and that no message states with a value,
/// such as `usdm-rest newAlgoOrder .icebergQuantity`, and how many fields the facts name.
fn fields_without_a_value((messages, models): &Messages) -> (Vec<String>, usize) {
    let (mut missing, mut checked) = (Vec::new(), 0);
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/schema")).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let Some((product, transport @ ("rest" | "ws" | "streams"))) = name.rsplit_once('-') else {
            continue;
        };
        let facts = json(&std::fs::read_to_string(&path).unwrap());
        let components = &facts["components"]["schemas"];
        let operations = facts["operations"].as_array().unwrap().iter();
        let operations = operations.filter(|operation| operation["x-excluded-reason"].is_null());
        let bodies = operations.flat_map(|operation| {
            let id = operation["operationId"].as_str().unwrap();
            // The combined form of a stream is its raw form in an envelope.
            let replies = operation["responses"].as_object().unwrap().iter();
            let replies = replies.filter(|(name, _)| *name != "Combined Stream");
            // An empty reply has no content.
            let contents = replies.filter_map(|(_, reply)| reply["content"].as_object());
            let bodies = contents.flat_map(serde_json::Map::values);
            bodies.map(move |body| (id, &body["schema"]))
        });
        let events = components.as_object().into_iter().flatten();
        let events = events
            .filter(|(_, schema)| transport == "streams" && schema["properties"]["e"].is_object());
        for (id, schema) in bodies.chain(events.map(|(id, schema)| (id.as_str(), schema))) {
            let model = &models[&[product.replace('-', "_"), transport.into(), id.into()]];
            let schema = match transport {
                "ws" => result(schema, components),
                _ => schema.clone(),
            };
            let stated = Vec::from_iter(&messages[model]);
            let mut places = Vec::new();
            checked += unstated(&schema, components, &stated, "", &mut places);
            missing.extend(places.iter().map(|place| format!("{name} {id} {place}")));
        }
    }
    (missing, checked)
}

/// A misspelled field of a model, or one of a wrong type, fails a test only where a message states
/// that field with a value, so this asks for a message of every field that the facts name in a
/// reply or an event.
#[test]
fn every_field_the_facts_name_is_read_from_a_message() {
    let (mut missing, checked) = fields_without_a_value(&messages_of_each_model(&[]));
    for (place, _) in WITHOUT_A_VALUE {
        match missing.iter().position(|missing| missing == place) {
            Some(listed) => drop(missing.swap_remove(listed)),
            None => missing.push(format!("{place} is listed, not needed")),
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
    assert!(checked > 9000, "{checked}");
}

/// The product and the name of each field in the table that `text` starts with.
fn named_in(text: &str) -> BTreeSet<(String, String)> {
    let mut named = BTreeSet::new();
    for row in text.lines().skip(2).take_while(|row| row.starts_with('|')) {
        let cells = Vec::from_iter(row.split('|'));
        for product in cells[1].split(',') {
            let product = match product.trim() {
                "USDⓈ-M" => "usdm".to_owned(),
                "COIN-M" => "coinm".to_owned(),
                product => product.to_lowercase().replace(' ', "-"),
            };
            // Each name is between two backticks.
            let fields = cells[2].split('`').skip(1).step_by(2);
            named.extend(fields.map(|field| (product.clone(), field.to_owned())));
        }
    }
    named
}

/// A synthetic value, or one of another page, tests a type that Binance was not seen to send there.
/// So the audit page has a table of the fields that have only a synthetic value, and one of the
/// fields that have only a value of another page. The tables leave out Spot, whose SBE messages are
/// all synthesized and give many fields their only value.
#[test]
fn the_audit_page_names_every_field_without_a_value_of_its_own_page() {
    let missing_without = |words: &[&str]| {
        let (mut missing, _) = fields_without_a_value(&messages_of_each_model(words));
        missing.retain(|place| {
            let listed = WITHOUT_A_VALUE.iter().any(|(listed, _)| listed == place);
            !listed && !place.starts_with("spot-")
        });
        BTreeSet::from_iter(missing)
    };
    let synthetic = missing_without(&["synthetic"]);
    let of_another_page = &missing_without(&["synthetic", "another page"]) - &synthetic;

    let page = include_str!("../docs/response-shape-audit.md");
    let mut tables = page.split("| Products | Fields |").skip(1).map(named_in);
    for places in [synthetic, of_another_page] {
        let fields = places.iter().map(|place| {
            let (facts, _) = place.split_once(' ').unwrap();
            let (product, _) = facts.rsplit_once('-').unwrap();
            let (_, field) = place.rsplit_once('.').unwrap();
            (product.to_owned(), field.to_owned())
        });
        let (fields, named) = (BTreeSet::from_iter(fields), tables.next().unwrap());
        let wrong = Vec::from_iter(named.symmetric_difference(&fields));
        assert!(
            wrong.is_empty(),
            "only on the page or only in the corpora: {wrong:?}"
        );
    }
    assert_eq!(tables.next(), None);
}
