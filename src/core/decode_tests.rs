// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Issue #209 over the whole stream corpus: every documented event of every product, with
//! each of its fields refused in turn.
//! <https://github.com/SharurTrading/binance-rs/issues/209>

use crate::advanced_trading::{alpha, portfolio_margin, portfolio_margin_pro, stocks};
use crate::{Error, core_trading};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const SECRET: &str = "SECRETWIREVALUE";
/// Integers beyond 64 bits, up to and beyond 128.
pub(super) const WIDE: [&str; 4] = [
    "18446744073709551616",
    "-9223372036854775809",
    "99999999999999999999999999999999",
    "9999999999999999999999999999999999999999",
];

/// What a refusal is called when its own sentence names no type.
pub(super) const VAGUE: [&str; 4] = [
    "the documented type for this field",
    "a documented value",
    "an optional value",
    "any value",
];

pub(super) fn wide(digits: &str) -> Value {
    serde_json::from_str(digits).unwrap()
}

/// Decode an event as its product's stream does. `true` is an unknown kind, kept as sent.
fn decode(product: &str, operation: &str, event: Value) -> Result<bool, Error> {
    macro_rules! routed {
        ($product:ident) => {{
            use core_trading::$product::event_payloads::{
                MarketPayload, UserPayload, market_payload, user_payload,
            };
            match market_payload(operation, event.clone())? {
                MarketPayload::Unknown(_) => {
                    matches!(user_payload(event)?, UserPayload::Unknown(_))
                }
                _ => false,
            }
        }};
    }
    macro_rules! single {
        ($product:ident, $kind:expr) => {
            matches!(
                $product::event_payloads::decode($kind, event)?,
                $product::event_payloads::Payload::Unknown(_)
            )
        };
    }
    Ok(match product {
        "usdm" => routed!(usdm),
        "coinm" => routed!(coinm),
        "spot" => routed!(spot),
        "options" => routed!(options),
        "margin" => matches!(
            core_trading::margin::event_payloads::user_payload(event)?,
            core_trading::margin::event_payloads::UserPayload::Unknown(_)
        ),
        "alpha" => single!(alpha, Some(operation)),
        "stocks" => single!(stocks, Some(operation)),
        "portfolio_margin" => single!(portfolio_margin, None),
        "portfolio_margin_pro" => single!(portfolio_margin_pro, None),
        other => panic!("product without a dispatcher: {other}"),
    })
}

/// Every member of an event: its JSON pointer and the path a diagnostic gives it.
pub(super) fn members(value: &Value, pointer: &str, path: &str, out: &mut Vec<(String, String)>) {
    let children: Vec<_> = match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(key, child)| {
                let dot = if path.is_empty() { "" } else { "." };
                (
                    format!("{pointer}/{key}"),
                    format!("{path}{dot}{key}"),
                    child,
                )
            })
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, child)| (format!("{pointer}/{i}"), format!("{path}[{i}]"), child))
            .collect(),
        _ => Vec::new(),
    };
    for (pointer, path, child) in children {
        members(child, &pointer, &path, out);
        out.push((pointer, path));
    }
}

fn corpus() -> Vec<(String, String, Value)> {
    let corpus: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/stream-shapes.json")).unwrap();
    let text = |case: &Value, key: &str| case[key].as_str().unwrap().to_owned();
    corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| {
            let event = match case["unwrap"].as_str() {
                Some(field) => &case["response"][field],
                None => &case["response"],
            };
            (
                text(case, "product"),
                text(case, "operation"),
                event.clone(),
            )
        })
        .collect()
}

/// The field a refusal names when `path` is absent. Where either of two members would do,
/// it is the object that states neither.
fn absent_field<'a>(product: &str, event: &Value, path: &'a str) -> &'a str {
    match (product, event["e"].as_str(), path) {
        (_, Some("ACCOUNT_UPDATE"), "a.B" | "a.P") => "a",
        ("usdm" | "coinm", Some("ACCOUNT_CONFIG_UPDATE"), "ac" | "ai") => "(event)",
        ("coinm", Some("indexPriceUpdate"), "s") => "i",
        _ => path,
    }
}

#[test]
fn every_refused_field_of_every_known_event_is_named_with_its_type_and_without_its_value() {
    let mut named = BTreeMap::<String, usize>::new();
    for (product, operation, event) in corpus() {
        assert!(
            !decode(&product, &operation, event.clone()).unwrap(),
            "{product}/{operation} is not a known event"
        );
        let mut fields = Vec::new();
        members(&event, "", "", &mut fields);
        let mut refused = 0;
        for (pointer, path) in &fields {
            // Without its kind, a user event is no longer a known event.
            if path == "e" {
                continue;
            }
            let mut expected_for_text = None;
            for value in [
                json!(SECRET),
                // Text that reads like the decoder's own sentences changes nothing.
                json!(format!("x`, expected {SECRET}")),
                json!("invalid or unrepresentable decimal"),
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
                let mut changed = event.clone();
                *changed.pointer_mut(pointer).unwrap() = value.clone();
                let Err(error) = decode(&product, &operation, changed) else {
                    continue;
                };
                let shown = format!("{product}/{operation} {path} = {value}: {error:?}");
                let Error::MalformedEvent {
                    kind,
                    field,
                    expected,
                } = &error
                else {
                    panic!("{shown}");
                };
                assert!(!kind.is_empty(), "{shown}");
                // A member inside the value sent may be what was refused, an amount may be
                // refused for the asset it now lacks, and a null may leave an object that
                // states neither of two members.
                let inside = field.strip_prefix(path.as_str()).unwrap_or("outside");
                assert!(
                    inside.is_empty()
                        || inside.starts_with(['.', '['])
                        || expected == "the asset of a nonzero commission"
                        || value.is_null() && field == absent_field(&product, &event, path),
                    "{shown}"
                );
                assert!(!VAGUE.contains(&expected.as_str()), "{shown}");
                if value.as_str().is_some_and(|text| !text.is_empty()) {
                    let first = expected_for_text.get_or_insert_with(|| expected.clone());
                    assert_eq!(first, expected, "{shown}");
                }
                let text = format!("{error} {error:?}");
                assert!(
                    !text.contains(SECRET) && !WIDE.iter().any(|digits| text.contains(digits)),
                    "{product}/{operation} {path} shows a wire value"
                );
                refused += 1;
            }
        }
        // An all-market array may be empty, and then states no field to refuse.
        assert!(
            refused > 0 || fields.is_empty(),
            "{product}/{operation} refuses nothing"
        );
        *named.entry(product).or_default() += refused;
    }
    assert_eq!(
        named.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "alpha",
            "coinm",
            "margin",
            "options",
            "portfolio_margin",
            "portfolio_margin_pro",
            "spot",
            "stocks",
            "usdm"
        ]
    );
}

#[test]
fn every_missing_required_field_is_named() {
    for (product, operation, event) in corpus() {
        let mut fields = Vec::new();
        members(&event, "", "", &mut fields);
        for (pointer, path) in fields {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            let mut changed = event.clone();
            let Some(parent) = changed.pointer_mut(parent).unwrap().as_object_mut() else {
                continue;
            };
            if path == "e" {
                continue;
            }
            parent.remove(key);
            let Err(error) = decode(&product, &operation, changed) else {
                continue;
            };
            let Error::MalformedEvent { field, .. } = &error else {
                panic!("{product}/{operation} without {path}: {error:?}");
            };
            let missing = absent_field(&product, &event, &path);
            assert_eq!(field, missing, "{product}/{operation} without {path}");
        }
    }
}

#[test]
fn an_index_price_keeps_either_documented_name() {
    use core_trading::coinm::event_payloads::{MarketPayload, market_payload};
    use core_trading::coinm::stream_models::IndexPriceStreamEvent::{self, IndexName, SymbolName};
    let named = |names: Value| -> IndexPriceStreamEvent {
        let mut event = json!({"e":"indexPriceUpdate","E":1,"p":"2.5"});
        let fields = event.as_object_mut().unwrap();
        fields.extend(names.as_object().unwrap().clone());
        match market_payload("indexPriceStream", event).unwrap() {
            MarketPayload::IndexPriceStream(event) => *event,
            other => panic!("unexpected payload {other:?}"),
        }
    };
    for names in [json!({"i":"BTCUSD"}), json!({"i":"BTCUSD","s":"BTCUSD"})] {
        assert!(matches!(named(names), IndexName(event) if event.i.as_str() == "BTCUSD"));
    }
    for names in [json!({"s":"BTCUSD"}), json!({"s":"BTCUSD","i":null})] {
        assert!(matches!(named(names), SymbolName(event) if event.s.as_str() == "BTCUSD"));
    }
}

#[test]
fn an_unknown_kind_is_kept_whatever_it_carries() {
    for (product, _, mut event) in corpus() {
        if event.get("e").is_none() {
            continue;
        }
        event["e"] = json!("futureEventKind");
        event["a"] = json!({SECRET: [SECRET]});
        assert!(
            decode(&product, "futureOperation", event).unwrap(),
            "{product} does not keep an unknown kind"
        );
    }
}

#[test]
fn a_number_in_a_field_no_model_names_never_costs_the_event() {
    for (product, operation, event) in corpus() {
        let mut fields = vec![(String::new(), String::new())];
        members(&event, "", "", &mut fields);
        for (pointer, path) in fields {
            for digits in WIDE
                .into_iter()
                .chain(["1.10", "0.1234567890123456789012345"])
            {
                let number = wide(digits);
                let mut changed = event.clone();
                let part = changed.pointer_mut(&pointer).unwrap();
                let Some(object) = part.as_object_mut() else {
                    continue;
                };
                let nested = json!({"futureRows": [number, [{"futureId": number}]]});
                object.insert("futureField".to_owned(), number);
                object.insert("futureObject".to_owned(), nested);
                let decoded = decode(&product, &operation, changed);
                assert!(
                    matches!(decoded, Ok(false)),
                    "{product}/{operation} {path} with {digits}: {decoded:?}"
                );
            }
        }
    }
}

#[test]
fn a_number_is_never_read_as_an_object_or_a_list() {
    for (product, operation, event) in corpus() {
        let mut fields = vec![(String::new(), String::new())];
        members(&event, "", "", &mut fields);
        for (pointer, path) in fields {
            let part = event.pointer(&pointer).unwrap();
            if !(part.is_object() || part.is_array()) || path.starts_with("future") {
                continue;
            }
            for digits in WIDE.into_iter().chain(["1.10"]) {
                let mut changed = event.clone();
                *changed.pointer_mut(&pointer).unwrap() = wide(digits);
                let decoded = decode(&product, &operation, changed);
                assert!(
                    decoded.is_err(),
                    "{product}/{operation} {path} = {digits}: {decoded:?}"
                );
            }
        }
    }
}

/// Product, operation, event, then the field refused and the type expected there.
type Refusal<'a> = (&'a str, &'a str, Value, &'a str, &'a str);

fn assert_refusals<const N: usize>(refusals: [Refusal<'_>; N]) {
    for (product, operation, event, field, expected) in refusals {
        let error = decode(product, operation, event).unwrap_err();
        let Error::MalformedEvent {
            field: at,
            expected: wanted,
            ..
        } = &error
        else {
            panic!("{product}/{operation}: {error:?}");
        };
        assert_eq!(
            (at.as_str(), wanted.as_str()),
            (field, expected),
            "{product}/{operation}"
        );
    }
}

#[test]
fn a_refused_price_or_time_states_the_type_its_field_documents() {
    let level = |column: usize, value: &str| {
        let mut row = json!(["1", "2"]);
        row[column] = json!(value);
        json!({"e":"depthUpdate","E":1,"T":1,"s":"BTCUSDT","ps":"BTCUSD","U":1,"u":2,"pu":0,"b":[row],"a":[]})
    };
    let depth = "diffBookDepthStreams";
    let exact = "an exact decimal";
    let quantity = "an exact decimal of zero or more";
    assert_refusals([
        ("usdm", depth, level(0, SECRET), "b[0][0]", exact),
        ("usdm", depth, level(1, "-1"), "b[0][1]", quantity),
        ("coinm", depth, level(1, "-1"), "b[0][1]", quantity),
        ("spot", "diffBookDepth", level(1, SECRET), "b[0][1]", exact),
        (
            "coinm",
            "indexPriceStream",
            json!({"e":"indexPriceUpdate","E":1,"i":"BTCUSD","p":SECRET}),
            "p",
            exact,
        ),
        (
            "coinm",
            "indexPriceStream",
            json!({"e":"indexPriceUpdate","E":SECRET,"s":"BTCUSD","p":"1"}),
            "E",
            "i64",
        ),
    ]);
}

#[test]
fn an_account_event_that_states_no_evidence_is_refused_in_every_futures_product() {
    let update = json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"a":{"m":SECRET}});
    let evidence = "an object stating balances (B) or positions (P)";
    let config = json!({"e":"ACCOUNT_CONFIG_UPDATE","E":1,"T":1,"x":SECRET});
    let configured = "an object stating a symbol (ac) or account (ai) configuration";
    assert_refusals([
        ("usdm", "", update.clone(), "a", evidence),
        ("coinm", "", update.clone(), "a", evidence),
        ("portfolio_margin", "", update, "a", evidence),
        ("usdm", "", config.clone(), "(event)", configured),
        ("coinm", "", config, "(event)", configured),
    ]);
    // A null member states nothing either.
    let update = json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"a":{"m":SECRET,"B":null}});
    let both = json!({"e":"ACCOUNT_UPDATE","E":1,"T":1,"a":{"m":SECRET,"B":null,"P":null}});
    let config = json!({"e":"ACCOUNT_CONFIG_UPDATE","E":1,"T":1,"ac":null,"x":SECRET});
    let neither = json!({"e":"ACCOUNT_CONFIG_UPDATE","E":1,"T":1,"ac":null,"ai":null,"x":SECRET});
    assert_refusals([
        ("usdm", "", update.clone(), "a", evidence),
        ("coinm", "", update.clone(), "a", evidence),
        ("portfolio_margin", "", update, "a", evidence),
        ("usdm", "", both.clone(), "a", evidence),
        ("coinm", "", both.clone(), "a", evidence),
        ("portfolio_margin", "", both, "a", evidence),
        ("usdm", "", config.clone(), "(event)", configured),
        ("coinm", "", config, "(event)", configured),
        ("usdm", "", neither.clone(), "(event)", configured),
        ("coinm", "", neither, "(event)", configured),
    ]);
}

#[test]
fn an_account_event_with_an_empty_list_or_one_stated_member_is_delivered() {
    let empty = json!({"e":"ACCOUNT_UPDATE","fs":"UM","E":1,"T":1,"a":{"m":"ORDER","B":[]}});
    let one = json!({"e":"ACCOUNT_UPDATE","fs":"UM","E":1,"T":1,"a":{"m":"ORDER","B":null,"P":[]}});
    for product in ["usdm", "coinm", "portfolio_margin"] {
        assert!(!decode(product, "", empty.clone()).unwrap(), "{product}");
        assert!(!decode(product, "", one.clone()).unwrap(), "{product}");
    }
    let config = json!({"e":"ACCOUNT_CONFIG_UPDATE","E":1,"T":1,"ac":null,"ai":{"j":true}});
    for product in ["usdm", "coinm"] {
        assert!(!decode(product, "", config.clone()).unwrap(), "{product}");
    }
}

#[test]
fn a_refused_identity_states_what_an_identity_is() {
    let integer = "an integer or decimal text identity";
    assert_refusals([
        (
            "usdm",
            "compositeIndexSymbolInformationStreams",
            json!({"e":"compositeIndex","c":[{"b":""}]}),
            "c[0].b",
            "a nonempty asset without control characters",
        ),
        (
            "spot",
            "trade",
            json!({"e":"trade","s":"\u{1}"}),
            "s",
            "a nonempty symbol without control characters",
        ),
        (
            "margin",
            "",
            json!({"e":"executionReport","i":wide(WIDE[0])}),
            "i",
            integer,
        ),
        (
            "options",
            "",
            json!({"e":"ORDER_TRADE_UPDATE","o":{"i":wide(WIDE[1])}}),
            "o.i",
            integer,
        ),
    ]);
    // An event keeps a client order ID that it cannot read. A reply refuses it.
    for refused in [
        serde_json::from_value::<core_trading::spot::ClientOrderId>(json!("\u{1}")).unwrap_err(),
        serde_json::from_value::<core_trading::margin::ClientOrderId>(json!("")).unwrap_err(),
    ] {
        let wanted = "a nonempty client order ID without control characters";
        assert!(refused.to_string().contains(wanted), "{refused}");
    }
}
