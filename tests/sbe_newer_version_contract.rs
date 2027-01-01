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

/// A later version may append variable data after the known elements. The pinned version
/// has nothing to append.
#[test]
fn data_appended_after_the_known_elements_is_skipped_in_a_newer_version_only() {
    for case in cases().iter().filter(|case| case.readable) {
        let append = |wire: &mut Vec<u8>| wire.extend_from_slice(b"\x05extra\x00\x02\x00no");
        let newer = case.decode(&case.with(&case.newer, append));
        let known = case.decode(&case.pinned).unwrap();
        assert_eq!(newer.unwrap(), known, "{}", case.id);
        let pinned = refusal(case.decode(&case.with(&case.pinned, append)));
        assert!(pinned.starts_with("trailing"), "{}: {pinned}", case.id);
    }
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

/// A newer version never shortens a block, and the pinned version has one length.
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

/// Binance's header does not count groups, so one added before the known texts would be
/// read as a text. That is refused, never delivered as a symbol or an order ID.
#[test]
fn a_group_added_before_known_text_is_refused() {
    // An order acknowledgment, then a best bid and ask.
    let order = case("api_300_populated");
    let quote = case("market_10001_populated");
    for case in [order, quote] {
        let text = 8 + usize::from(u16::from_le_bytes([case.newer[0], case.newer[1]]));
        assert_eq!(&case.newer[text..text + 8], b"\x07BTCUSDT");
        for (block, count) in [(0_u16, 0_u32), (0, 3), (1, 0), (4, 0), (4, 2)] {
            let wire = case.with(&case.newer, |wire| {
                let mut group = block.to_le_bytes().to_vec();
                group.extend(count.to_le_bytes());
                group.extend(vec![7; usize::from(block) * count as usize]);
                wire.splice(text..text, group);
            });
            assert!(case.decode(&wire).is_err(), "{} {block}x{count}", case.id);
        }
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

/// Filters of new kinds came with version 3:1. One that the client does not know must not
/// cost the rest of the exchange information; an order reply it does not know is refused.
#[test]
fn an_unknown_filter_is_kept_as_unknown_and_an_unknown_reply_is_refused() {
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

    let order = case("api_300_populated");
    let wire = order.with(&order.newer, |wire| wire[2..4].copy_from_slice(&[0x3e, 1]));
    assert_eq!(refusal(order.decode(&wire)), "unknown binary template");
}
