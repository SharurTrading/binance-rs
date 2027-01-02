// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Whole documented raw and combined event bodies for every supported family.
#![allow(clippy::unwrap_used, reason = "synthetic stream corpus")]
#[path = "support/stream_shape_dispatch.rs"]
mod dispatch;
#[path = "support/documented_numbers.rs"]
mod documented_numbers;

/// What the dispatch checks of each documented event and its model.
fn known<T>(decoded: &T, unknown: impl FnOnce(&T) -> bool) -> Result<(), String> {
    if unknown(decoded) {
        return Err("documented event became unknown".into());
    }
    Ok(())
}

/// Event fields that are text on purpose although an example shows a number.
const TEXT: &[documented_numbers::Text] = &[
    (&["allTokens24hTickerStream"], &["hc"], "a count of holders"),
    (
        &["allTokens24hTickerStream"],
        &["s"],
        "the short name of a token",
    ),
    (
        &[
            "klineStream",
            "klineCandlestickStreams",
            "continuousContractKlineCandlestickStreams",
        ],
        &["B"],
        "a candle member the page says to ignore",
    ),
    (
        &["indexKlineCandlestickStreams"],
        &["s"],
        "a symbol, which is 0 for an index",
    ),
    (
        &["algoUpdate", "algoOrderUpdate"],
        &["act"],
        "an order type",
    ),
    (
        &["algoUpdate"],
        &["spv", "splv"],
        "a CHASE value without a documented unit (#179)",
    ),
    (&["orderTradeUpdate"], &["er"], "an expiry reason"),
    (&["orderTradeUpdate"], &["M"], "an identity"),
    (&["listenKeyExpired"], &["E"], "milliseconds"),
    (
        &["executionReport"],
        &["native"],
        "a synthetic member that no model declares",
    ),
];

#[test]
fn all_documented_market_and_private_event_shapes_decode() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    let mut failures = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        let value = case["unwrap"].as_str().map_or_else(
            || case["response"].clone(),
            |field| case["response"][field].clone(),
        );
        if let Err(error) = dispatch::check(case["model"].as_str().unwrap(), value) {
            failures.push(format!(
                "{} {}/{}: {error}",
                case["id"], case["product"], case["operation"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "native stream failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn a_documented_number_that_is_not_a_number_is_refused_in_every_event() {
    let corpus = serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    documented_numbers::assert_refused_when_malformed(&corpus, TEXT, |case, event| {
        dispatch::check(case["model"].as_str().unwrap(), event)
    });
}

/// Pointers of every symbol (`s`) and pair (`ps`) an event states. `ps` is a position side
/// on account and order events.
fn symbols(value: &serde_json::Value, path: &str, found: &mut Vec<String>) {
    use serde_json::Value;
    match value {
        Value::Object(members) => {
            for (key, member) in members {
                let path = format!("{path}/{key}");
                match member {
                    Value::String(text) if key == "s" || key == "ps" => {
                        if !matches!(text.as_str(), "LONG" | "SHORT" | "BOTH") {
                            found.push(path);
                        }
                    }
                    _ => symbols(member, &path, found),
                }
            }
        }
        Value::Array(members) => {
            for (index, member) in members.iter().enumerate() {
                symbols(member, &format!("{path}/{index}"), found);
            }
        }
        _ => {}
    }
}

/// No Futures event reads an empty symbol as a symbol: it is refused, or kept as unreadable
/// evidence where the event reports an order.
#[test]
fn an_empty_symbol_is_never_a_symbol_on_a_futures_event() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    for product in ["usdm", "coinm"] {
        let mut checked = 0;
        for case in corpus["cases"].as_array().unwrap() {
            if case["product"] != product || case["provenance"] != "current-schema-field-examples" {
                continue;
            }
            let mut pointers = Vec::new();
            symbols(&case["response"], "", &mut pointers);
            for pointer in pointers {
                let mut event = case["response"].clone();
                *event.pointer_mut(&pointer).unwrap() = "".into();
                assert!(
                    dispatch::check(case["model"].as_str().unwrap(), event).is_err(),
                    "{product}/{} reads an empty {pointer}",
                    case["operation"]
                );
                checked += 1;
            }
        }
        assert!(checked > 30, "{product}: {checked}");
    }
}

/// The identities that Futures market events state under a key other than `s` and `ps`: the
/// component assets of a composite index and the name of a COIN-M index.
#[test]
fn an_empty_component_asset_or_index_name_is_refused() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    for (product, operation, pointer) in [
        ("usdm", "compositeIndexSymbolInformationStreams", "/c/0/b"),
        ("usdm", "compositeIndexSymbolInformationStreams", "/c/0/q"),
        ("coinm", "indexPriceStream", "/i"),
    ] {
        let case = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["product"] == product && case["operation"] == operation)
            .unwrap();
        let mut event = case["response"].clone();
        *event.pointer_mut(pointer).unwrap() = "".into();
        assert!(
            dispatch::check(case["model"].as_str().unwrap(), event).is_err(),
            "{product}/{operation} reads an empty {pointer}"
        );
    }
}
