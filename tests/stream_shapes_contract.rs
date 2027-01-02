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

/// Calls `found` with the pointer, key and value of every text an event states.
fn texts(value: &serde_json::Value, path: &str, found: &mut impl FnMut(&str, &str, &str)) {
    use serde_json::Value;
    let mut visit = |key: &str, member: &Value| {
        let path = format!("{path}/{key}");
        match member {
            Value::String(text) => found(&path, key, text),
            _ => texts(member, &path, found),
        }
    };
    match value {
        Value::Object(members) => members.iter().for_each(|(key, member)| visit(key, member)),
        Value::Array(members) => members
            .iter()
            .enumerate()
            .for_each(|(index, member)| visit(&index.to_string(), member)),
        _ => {}
    }
}

/// Whether a key states a symbol (`s`, `symbol`) or a pair (`ps`). Account, order and risk
/// events also use those keys for a position side, an order status and a risk level.
fn names_a_symbol(key: &str, text: &str) -> bool {
    const NOT_A_SYMBOL: [&str; 7] = [
        "LONG",
        "SHORT",
        "BOTH",
        "partially_filled",
        "NORMAL",
        "MARGIN_CALL",
        "REDUCE_ONLY",
    ];
    matches!(key, "s" | "ps" | "symbol") && !NOT_A_SYMBOL.contains(&text)
}

/// No event reads an empty symbol as a symbol: it is refused, or kept as unreadable evidence
/// where the event reports an order, a fill, a balance or a liquidation. A symbol is found by
/// its key, and under any other key, such as `S` on a funding fee, by naming a symbol that
/// some event states.
#[test]
fn an_empty_symbol_is_never_a_symbol_on_an_event() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/stream-shapes.json")).unwrap();
    let mut known = std::collections::BTreeSet::new();
    texts(&corpus["cases"], "", &mut |_, key, text| {
        // A COIN-M index candle states `0` for its symbol, and a token may be called `1`.
        if names_a_symbol(key, text) && text.contains(|c: char| c.is_ascii_alphabetic()) {
            known.insert(text.to_owned());
        }
    });
    let mut checked = std::collections::BTreeMap::<&str, usize>::new();
    let mut failures = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        // The other market's rows state some pairs where this market documents no field.
        if case["provenance"] == "integration-cross-product" {
            continue;
        }
        let mut pointers = Vec::new();
        texts(&case["response"], "", &mut |path, key, text| {
            if names_a_symbol(key, text) || known.contains(text) {
                pointers.push(path.to_owned());
            }
        });
        let product = case["product"].as_str().unwrap();
        *checked.entry(product).or_default() += pointers.len();
        for pointer in pointers {
            let mut event = case["response"].clone();
            *event.pointer_mut(&pointer).unwrap() = "".into();
            if dispatch::check(case["model"].as_str().unwrap(), event).is_ok() {
                failures.push(format!("{product}/{} {pointer}", case["operation"]));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "read as a symbol when empty: {failures:#?}"
    );
    // Portfolio Margin Pro's events name no contract: their `s` is a risk level.
    assert_eq!(checked.remove("portfolio_margin_pro"), Some(0));
    assert_eq!(checked.len(), 8);
    assert!(checked.values().all(|count| *count > 5), "{checked:?}");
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
