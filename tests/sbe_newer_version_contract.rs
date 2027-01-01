// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Messages in a newer version of a pinned SBE schema.
//!
//! Binance answers a deprecated version in the highest compatible one
//! (<https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support>).
//! No newer version exists yet, so `scripts/codegen/synthesize_binary.py` writes every
//! message of the corpus a second time in the next one, with unknown fields appended to
//! the block of each message, group entry and embedded message.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic fixture assertions"
)]
use binance_client::{
    Error,
    spot::{enums::OrderStatus, fix, rest_models as rest, sbe},
};
use serde_json::{Value, json};

struct Case {
    id: String,
    protocol: String,
    role: fix::Role,
    readable: bool,
    pinned: Vec<u8>,
    newer: Vec<u8>,
}
/// A decoded message of any of the three schemas.
#[derive(Debug, PartialEq)]
enum Native {
    Api(Value),
    Fix(fix::Message),
    Market(sbe::MarketEvent),
}
impl Case {
    fn decode(&self, wire: &[u8]) -> Result<Native, Error> {
        match self.protocol.as_str() {
            "api" => sbe::decode_api(wire).map(Native::Api),
            "fix" => fix::decode_sbe(self.role, wire).map(Native::Fix),
            "market" => sbe::decode_market(wire).map(Native::Market),
            other => panic!("protocol {other}"),
        }
    }
    /// Where the message header starts: FIX puts its framing header before it.
    fn header(&self) -> usize {
        if self.protocol == "fix" { 6 } else { 0 }
    }
    /// `wire` with `f` applied, and the FIX frame length made right again.
    fn with(&self, wire: &[u8], f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut wire = wire.to_vec();
        f(&mut wire);
        if self.protocol == "fix" {
            let length = u32::try_from(wire.len()).unwrap();
            wire[..4].copy_from_slice(&length.to_le_bytes());
        }
        wire
    }
}

fn bytes(hex: &Value) -> Vec<u8> {
    let hex = hex.as_str().unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

/// The refusal of a message whose known data may be an unknown group read as data.
const DISPLACED: &str = "unknown element before known data";

/// Every SBE case of the corpus.
fn cases() -> Vec<Case> {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let cases: Vec<Case> = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| case["source"].as_str().unwrap().ends_with("-sbe"))
        .map(|case| Case {
            id: case["id"].as_str().unwrap().into(),
            protocol: case["protocol"].as_str().unwrap().into(),
            role: if case["role"] == "market_data" {
                fix::Role::MarketData
            } else {
                fix::Role::OrderEntry
            },
            readable: case["generic_expectation"] == "decoded",
            pinned: bytes(&case["hex"]),
            newer: bytes(&case["newer_hex"]),
        })
        .collect();
    for protocol in ["api", "fix", "market"] {
        assert!(cases.iter().any(|case| case.protocol == protocol));
    }
    cases
}
fn case(id: &str) -> Case {
    cases().into_iter().find(|case| case.id == id).unwrap()
}
fn refusal(result: Result<Native, Error>) -> &'static str {
    match result {
        Err(Error::BinaryDecode { reason, .. }) => reason,
        other => panic!("binary refusal required: {other:?}"),
    }
}

#[test]
fn every_message_of_the_next_version_reads_as_the_pinned_one_does() {
    for case in cases() {
        assert!(case.newer.len() > case.pinned.len(), "{}", case.id);
        if case.readable {
            let pinned = case.decode(&case.pinned);
            let newer = case.decode(&case.newer);
            assert_eq!(newer.unwrap(), pinned.unwrap(), "{}", case.id);
        } else {
            refusal(case.decode(&case.newer));
        }
    }
}

#[test]
fn a_cut_message_of_the_next_version_is_refused_at_every_length() {
    for case in cases() {
        for length in case.header()..case.newer.len() {
            let cut = case.with(&case.newer, |wire| wire.truncate(length));
            assert!(case.decode(&cut).is_err(), "{} at {length}", case.id);
        }
    }
}

/// Messages that may begin their variable data with an empty element: no API key on the
/// session, no discount asset, no `TestReqID`, and so on.
const EMPTY_FIRST_DATA: [&str; 11] = [
    "api_52_empty",
    "api_53_empty",
    "api_307_empty",
    "api_315_empty",
    "fix_20001_empty",
    "fix_20003_empty",
    "fix_20004_empty",
    "fix_97_empty",
    "fix_98_empty",
    "fix_102_empty",
    "fix_198_empty",
];

/// A later version may append variable data after the known elements. The pinned version
/// has nothing to append. When the first known element is empty, the same bytes could be
/// the header of an unknown group, so the message is refused.
#[test]
fn data_appended_after_the_known_elements_is_skipped_in_a_newer_version_only() {
    for case in cases().iter().filter(|case| case.readable) {
        let append = |wire: &mut Vec<u8>| wire.extend_from_slice(b"\x05extra\x00\x02\x00no");
        let newer = case.decode(&case.with(&case.newer, append));
        if EMPTY_FIRST_DATA.contains(&case.id.as_str()) {
            assert_eq!(refusal(newer), DISPLACED, "{}", case.id);
        } else {
            let known = case.decode(&case.pinned).unwrap();
            assert_eq!(newer.unwrap(), known, "{}", case.id);
        }
        let pinned = refusal(case.decode(&case.with(&case.pinned, append)));
        assert!(pinned.starts_with("trailing"), "{}: {pinned}", case.id);
    }
}

/// A group stands before all variable data, so an empty element after the first one, or an
/// empty optional one in a group entry, says nothing about an unknown group.
#[test]
fn an_empty_element_that_is_not_the_first_does_not_cost_a_message_with_added_data() {
    let order = case("api_304_populated");
    let wire = order.with(&order.newer, |wire| {
        wire.truncate(wire.len() - b"audit-1".len());
        *wire.last_mut().unwrap() = 0;
    });
    let known: Value = sbe::decode_api(&wire).unwrap();
    assert_eq!(known["symbol"], "BTCUSDT");
    assert_eq!(known["clientOrderId"], "");
    let added = [&wire[..], b"\x05extra"].concat();
    assert_eq!(sbe::decode_api::<Value>(&added).unwrap(), known);

    // A prevented match that names no maker symbol.
    let order = case("api_302_populated");
    let wire = order.with(&order.newer, |wire| {
        let maker = wire.len() - b"\x07BTCUSDT\x07BTCUSDT\x07audit-1".len();
        wire.splice(maker..=maker + 7, [0]);
        wire.extend_from_slice(b"\x05extra");
    });
    let reply: rest::NewOrderResponse = sbe::decode_api(&wire).unwrap();
    assert_eq!(reply.client_order_id.as_str(), "audit-1");
}

#[test]
fn another_schema_and_an_older_version_are_refused() {
    for case in cases() {
        let at = case.header();
        for wire in [&case.pinned, &case.newer] {
            let other = case.with(wire, |wire| wire[at + 4] += 1);
            assert!(refusal(case.decode(&other)).starts_with("unsupported"));
        }
        // The market schema is pinned at its first version.
        if case.protocol != "market" {
            let older = case.with(&case.pinned, |wire| wire[at + 6] -= 1);
            assert!(refusal(case.decode(&older)).starts_with("unsupported"));
        }
    }
}

/// A shorter block cannot hold the known fields, and the pinned version has one length.
#[test]
fn a_block_shorter_than_the_known_fields_is_refused() {
    for case in cases().iter().filter(|case| case.readable) {
        let at = case.header();
        let known = u16::from_le_bytes([case.pinned[at], case.pinned[at + 1]]);
        let restate = |wire: &mut Vec<u8>, block: u16| {
            wire[at..at + 2].copy_from_slice(&block.to_le_bytes());
        };
        if let Some(shorter) = known.checked_sub(1) {
            let wire = case.with(&case.newer, |wire| restate(wire, shorter));
            assert!(case.decode(&wire).is_err(), "{}", case.id);
        }
        let wire = case.with(&case.pinned, |wire| {
            restate(wire, known + 1);
            wire.push(0);
        });
        assert!(case.decode(&wire).is_err(), "{}", case.id);
        let wire = case.with(&case.newer, |wire| restate(wire, u16::MAX));
        assert!(case.decode(&wire).is_err(), "{}", case.id);
    }
}

/// The sizes of a group are the sender's claim: the largest ones must end in a refusal.
#[test]
fn group_sizes_beyond_the_message_are_refused() {
    for (id, group) in [
        ("api_200_populated", 8 + 10 + 3),
        ("market_10000_populated", 8 + 18 + 3),
    ] {
        let case = case(id);
        let wire = |block: u16, count: u32| {
            case.with(&case.newer, |wire| {
                wire[group..group + 2].copy_from_slice(&block.to_le_bytes());
                wire[group + 2..group + 6].copy_from_slice(&count.to_le_bytes());
            })
        };
        let block = u16::from_le_bytes([case.newer[group], case.newer[group + 1]]);
        assert!(case.decode(&wire(block, 1)).is_ok(), "{id}");
        for (block, count) in [(block, u32::MAX), (u16::MAX, u32::MAX), (u16::MAX, 1)] {
            assert!(refusal(case.decode(&wire(block, count))).starts_with("truncated"));
        }
        assert!(refusal(case.decode(&wire(1, 1))).contains("group block"));
    }
}

/// `case` with a group of `count` entries of `block` bytes inserted before `tail`, the
/// variable data that ends its message.
fn with_group(case: &Case, tail: &[u8], header: &[u8], entries: usize) -> Vec<u8> {
    assert!(case.newer.ends_with(tail), "{}", case.id);
    let at = case.newer.len() - tail.len();
    case.with(&case.newer, |wire| {
        let group = [header, &vec![7; entries]].concat();
        wire.splice(at..at, group);
    })
}

/// Binance's header does not count groups, so one added before the known variable data is
/// read as that data. In these messages and group sizes that puts a zero byte in a symbol, or
/// makes it empty, and the message is refused. It is not always so: `docs/core-protocols.md`
/// lists the groups that go undetected, such as one-byte entries before an API key.
#[test]
fn a_group_added_before_known_data_is_refused() {
    for (id, tail, reason) in [
        (
            "api_300_populated",
            &b"\x07BTCUSDT\x07audit-1"[..],
            DISPLACED,
        ),
        ("api_209_populated", b"\x07BTCUSDT", DISPLACED),
        ("market_10001_populated", b"\x07BTCUSDT", "invalid symbol"),
    ] {
        let case = case(id);
        for (block, count) in [
            (0_u16, 0_u32),
            (0, 3),
            (1, 0),
            (1, 1),
            (4, 0),
            (4, 2),
            (6, 1),
            (8, 3),
        ] {
            let header = [&block.to_le_bytes()[..], &count.to_le_bytes()].concat();
            let wire = with_group(&case, tail, &header, usize::from(block) * count as usize);
            let refused = refusal(case.decode(&wire));
            assert_eq!(refused, reason, "{id} {block}x{count}");
        }
    }
}

/// Optional data that a group without entries displaces is not reported as absent: a
/// cancel-replace reply would lose both legs and still say `SUCCESS`.
#[test]
fn a_group_added_before_optional_data_is_refused() {
    let replaced = case("api_307_populated");
    // The header and the block, then a cancel leg with its two-byte length.
    let legs = replaced.newer[8 + 5..].to_vec();
    let empty = with_group(&replaced, &legs, &[0; 6], 0);
    assert_eq!(refusal(replaced.decode(&empty)), DISPLACED);
    for (id, tail, header) in [
        ("api_52_populated", &b"\x07\x00audit-1"[..], &[0; 6][..]),
        ("api_315_populated", b"\x03BTC", &[0; 6]),
        ("fix_20001_populated", b"\x07audit-1", &[0; 2]),
        ("fix_102_populated", b"\x07audit-1\x07audit-1", &[0; 2]),
    ] {
        let case = case(id);
        let wire = with_group(&case, tail, header, 0);
        assert_eq!(refusal(case.decode(&wire)), DISPLACED, "{id}");
    }
}

#[test]
fn an_order_reply_keeps_an_enumerated_value_it_does_not_know() {
    let order = case("api_302_quote_notional_limit_reached");
    // The block ends with expiryReason, quoteNotionalLimit and the added fields.
    let end = 8 + usize::from(u16::from_le_bytes([order.newer[0], order.newer[1]]));
    let reason = end - 3 - 8 - 1;
    assert_eq!(order.newer[reason], 10);
    let wire = order.with(&order.newer, |wire| wire[reason] = 11);
    let reply: rest::NewOrderResponse = sbe::decode_api(&wire).unwrap();
    assert_eq!(reply.expiry_reason.as_deref(), Some("11"));
    assert_eq!(reply.status, Some(OrderStatus::Expired));
    assert_eq!(reply.client_order_id.as_str(), "audit-1");

    let report = case("fix_98_quote_notional_limit_reached");
    let end = 26 + usize::from(u16::from_le_bytes([report.newer[6], report.newer[7]]));
    let reason = end - 3 - 1 - 8 - 1;
    assert_eq!(report.newer[reason], 10);
    let wire = report.with(&report.newer, |wire| wire[reason] = 11);
    let message = fix::decode_sbe(fix::Role::OrderEntry, &wire).unwrap();
    assert_eq!(
        message.field("ExpiryReason"),
        Some(&fix::Value::Code("11".into()))
    );
}

/// The FIX dictionaries do not define `OrderCapacity (528)`, which the binary schema lists
/// as an enumeration.
#[test]
fn a_fix_enumeration_outside_the_dictionary_is_a_code() {
    let report = case("fix_98_populated");
    let capacity = 26 + 122;
    assert_eq!(report.newer[capacity], b'A');
    for code in ["A", "Z"] {
        let wire = report.with(&report.newer, |wire| wire[capacity] = code.as_bytes()[0]);
        let message = fix::decode_sbe(fix::Role::OrderEntry, &wire).unwrap();
        assert_eq!(
            message.field("OrderCapacity"),
            Some(&fix::Value::Code(code.into()))
        );
    }
}

/// Filters of new kinds came with version 3:1. A filter or execution rule that the client
/// does not know must not cost the rest of its list; an order reply it does not know is refused.
#[test]
fn an_unknown_filter_or_rule_is_kept_as_unknown_and_an_unknown_reply_is_refused() {
    let mut filter = [2_u16, 23, 3, 7].map(u16::to_le_bytes).concat();
    filter.extend([1, 2]);
    let message = |version: u16, filter: &[u8]| {
        let mut wire = [0_u16, 105, 3, version].map(u16::to_le_bytes).concat();
        for filters in [&[][..], &[filter], &[]] {
            wire.extend(0_u16.to_le_bytes());
            wire.extend(u32::try_from(filters.len()).unwrap().to_le_bytes());
            for filter in filters {
                wire.push(u8::try_from(filter.len()).unwrap());
                wire.extend(*filter);
            }
        }
        wire
    };
    let filters: rest::MyFiltersResponse = sbe::decode_api(&message(7, &filter)).unwrap();
    let rest::MyFiltersResponseSymbolFiltersItem::Unknown(unknown) =
        &filters.symbol_filters.unwrap()[0]
    else {
        panic!("unknown filter required")
    };
    assert_eq!(
        unknown.as_value(),
        &json!({"filterType": "NON_REPRESENTABLE", "templateId": 23})
    );
    // Cut inside its own block, or in the pinned version, it is not a new kind of filter.
    assert!(sbe::decode_api::<Value>(&message(7, &filter[..9])).is_err());
    filter[6] = 6;
    assert!(sbe::decode_api::<Value>(&message(6, &filter)).is_err());

    // An execution rule of a new kind, for one symbol.
    filter[6] = 7;
    let one = [0, 0, 1, 0, 0, 0];
    let header = [0_u16, 104, 3, 7].map(u16::to_le_bytes).concat();
    let rule = [&[10][..], &filter, b"\x07BTCUSDT"].concat();
    let wire = [&header[..], &one, &one, &rule].concat();
    let rules: rest::ExecutionRulesResponse = sbe::decode_api(&wire).unwrap();
    let symbol = &rules.symbol_rules.unwrap()[0];
    assert_eq!(symbol.symbol.as_ref().unwrap().as_str(), "BTCUSDT");
    let rule = &symbol.rules.as_ref().unwrap()[0];
    assert_eq!(rule.rule_type.as_deref(), Some("NON_REPRESENTABLE"));

    let order = case("api_300_populated");
    let wire = order.with(&order.newer, |wire| wire[2..4].copy_from_slice(&[0x3e, 1]));
    assert_eq!(refusal(order.decode(&wire)), "unknown binary template");
}

/// A filter that only a later schema ID can represent is sent as `NonRepresentableMessage`,
/// in the pinned version too. It is one unknown filter, and the known one beside it is kept.
#[test]
fn a_filter_or_rule_sent_as_non_representable_is_kept_as_unknown() {
    let header = |parts: [u16; 4]| parts.map(u16::to_le_bytes).concat();
    for version in [6, 7] {
        let mut placeholder = header([0, 999, 3, version]);
        // `MaxNumOrdersFilter`, as the corpus writes it.
        let known = case("api_9_populated");
        let known = if version == 6 {
            known.pinned
        } else {
            known.newer
        };
        let message = |placeholder: &[u8]| {
            let mut wire = header([0, 105, 3, version]);
            wire.extend([0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0]);
            for filter in [placeholder, &known] {
                wire.push(u8::try_from(filter.len()).unwrap());
                wire.extend(filter);
            }
            wire.extend([0; 6]);
            wire
        };
        let reply: rest::MyFiltersResponse = sbe::decode_api(&message(&placeholder)).unwrap();
        let filters = reply.symbol_filters.unwrap();
        let [
            rest::MyFiltersResponseSymbolFiltersItem::Unknown(unknown),
            known,
        ] = &filters[..]
        else {
            panic!("one unknown and one known filter required in 3:{version}")
        };
        assert_eq!(
            unknown.as_value(),
            &json!({"filterType": "NON_REPRESENTABLE", "templateId": 999})
        );
        assert!(!matches!(
            known,
            rest::MyFiltersResponseSymbolFiltersItem::Unknown(_)
        ));

        let one = [0, 0, 1, 0, 0, 0];
        let length = [u8::try_from(placeholder.len()).unwrap()];
        let rule = [&length[..], &placeholder, b"\x07BTCUSDT"].concat();
        let wire = [&header([0, 104, 3, version])[..], &one, &one, &rule].concat();
        let rules: rest::ExecutionRulesResponse = sbe::decode_api(&wire).unwrap();
        let rules = rules.symbol_rules.unwrap();
        let rule = &rules[0].rules.as_ref().unwrap()[0];
        assert_eq!(rule.rule_type.as_deref(), Some("NON_REPRESENTABLE"));

        // The pinned version has no bytes after the header; a newer one may have added some.
        placeholder.push(0);
        let longer = sbe::decode_api::<Value>(&message(&placeholder));
        assert_eq!(longer.is_ok(), version == 7);
        placeholder[0] = 2;
        assert!(sbe::decode_api::<Value>(&message(&placeholder)).is_err());
        placeholder[4] = 4;
        assert!(sbe::decode_api::<Value>(&message(&placeholder)).is_err());

        // In place of an order reply it says nothing about the order.
        let wire = header([0, 999, 3, version]);
        let refused = sbe::decode_api::<Value>(&wire).map(Native::Api);
        assert_eq!(refusal(refused), "venue non-representable response");
    }
}
