// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Every FIX message that was read is delivered, on every session role and in every encoding:
//! one with an identity that its type refuses, one with a repeating group that the dictionary
//! does not know, and the one that shows or causes the end of the session.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]
use binance_client::{
    BudgetLimits, Budgets, Credentials, Error, RequestId, SensitiveString, Signer,
    spot::fix::{
        AccountBudgets, CompId, Config, Encoding, Event, Fields, Message, Request, RequestKind,
        Role, Session, Value, WireId, decode, decode_sbe,
    },
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[path = "support/fix_messages.rs"]
#[allow(dead_code, reason = "only the refusals need the places of fields")]
mod fix_messages;
use fix_messages::{Body, ROLES, frame, header, layouts, message, render};

const ENCODINGS: [Encoding; 3] = [Encoding::Ascii, Encoding::AsciiSbe, Encoding::Sbe];
/// A fill, without the fields that identify its order.
const FILL: &str = "37=76|17=144|1003=9|38=5|40=2|54=1|44=10|150=F|14=5|32=5|39=2|";

/// A message of FIX SBE schema 1:2 behind its framing header.
fn binary(block: u16, template: u16, sequence: u32, body: &[u8]) -> Vec<u8> {
    let mut message = vec![];
    for value in [block, template, 1, 2] {
        message.extend_from_slice(&value.to_le_bytes());
    }
    message.extend_from_slice(&sequence.to_le_bytes());
    message.extend_from_slice(&1_798_765_323_000_001_i64.to_le_bytes());
    message.extend_from_slice(body);
    framed(&message)
}
fn framed(message: &[u8]) -> Vec<u8> {
    let length = u32::try_from(message.len() + 6).unwrap();
    [
        &length.to_le_bytes()[..],
        &0xeb50_u16.to_le_bytes(),
        message,
    ]
    .concat()
}
/// Variable data with a one-byte length.
fn short(text: &str) -> Vec<u8> {
    [&[u8::try_from(text.len()).unwrap()], text.as_bytes()].concat()
}
fn fixture(id: &str) -> Vec<u8> {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    let case = cases.iter().find(|case| case["id"] == id).unwrap();
    let hex = case["hex"].as_str().unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}
/// The binary message of the corpus with another sequence and the first `from` replaced.
fn patched(id: &str, sequence: u32, from: &str, to: &str) -> Vec<u8> {
    let mut wire = fixture(id);
    wire[14..18].copy_from_slice(&sequence.to_le_bytes());
    let from = short(from);
    let at = wire
        .windows(from.len())
        .position(|bytes| bytes == from)
        .unwrap();
    wire.splice(at..at + from.len(), short(to));
    framed(&wire[6..])
}
/// A record that carries `identity`: the client order ID of an execution report, or the
/// symbol of a book ticker in binary and the subscription of one in text.
fn record(role: Role, encoding: Encoding, sequence: u32, identity: &str) -> Vec<u8> {
    match (role, encoding) {
        (Role::MarketData, Encoding::Ascii) => frame(
            &(header("W", sequence)
                + &format!("262={identity}|55=BTCUSDT|268=1|269=0|270=1|271=2|")),
        ),
        (_, Encoding::Ascii) => {
            frame(&(header("8", sequence) + FILL + &format!("55=LTCBNB|11={identity}|")))
        }
        (Role::MarketData, _) => patched("fix_206_populated", sequence, "BTCUSDT", identity),
        _ => patched(
            "fix_98_quote_notional_limit_reached",
            sequence,
            "audit-1",
            identity,
        ),
    }
}
/// The name of the field that [`record`] gives its identity.
fn carrier(role: Role, encoding: Encoding) -> &'static str {
    match (role, encoding) {
        (Role::MarketData, Encoding::Ascii) => "MDReqID",
        (Role::MarketData, _) => "Symbol",
        _ => "ClOrdID",
    }
}
/// The text of an identity, and whether it is marked as one that its type refuses.
fn stated(value: Option<&Value>) -> (&str, bool) {
    match value {
        Some(Value::ClientId(id)) => (id.as_str(), false),
        Some(Value::Symbol(symbol)) => (symbol.as_str(), false),
        Some(Value::Id(id)) => (id.as_str(), false),
        Some(Value::Unreadable(text)) => (text.as_str(), true),
        other => panic!("{other:?}"),
    }
}
fn test_request(encoding: Encoding, sequence: u32, id: &str) -> Vec<u8> {
    if encoding == Encoding::Ascii {
        return frame(&(header("1", sequence) + &format!("112={id}|")));
    }
    binary(0, 20_002, sequence, &short(id))
}
fn logon(encoding: Encoding) -> Vec<u8> {
    if encoding == Encoding::Ascii {
        return frame(&(header("A", 1) + "98=0|108=5|25037=synthetic-server|"));
    }
    let body = [&[0, 5, 0, 0, 0, 0][..], &short("synthetic-server")].concat();
    binary(6, 20_009, 1, &body)
}
/// The next client message as it stood on the wire, or `None` once the client has closed.
async fn read(encoding: Encoding, stream: &mut TcpStream) -> Option<Vec<u8>> {
    if encoding == Encoding::Sbe {
        let length = stream.read_u32_le().await.ok()?;
        let mut bytes = length.to_le_bytes().to_vec();
        bytes.resize(usize::try_from(length).unwrap(), 0);
        stream.read_exact(&mut bytes[4..]).await.unwrap();
        return Some(bytes);
    }
    // `8=FIX.4.4`, then `9=` and the length of everything up to the trailer of seven bytes.
    let mut bytes = vec![];
    while bytes.split(|byte| *byte == 1).count() < 3 {
        bytes.push(stream.read_u8().await.ok()?);
    }
    let length = std::str::from_utf8(&bytes["8=FIX.4.4|9=".len()..bytes.len() - 1]).unwrap();
    let start = bytes.len();
    bytes.resize(start + length.parse::<usize>().unwrap() + 7, 0);
    stream.read_exact(&mut bytes[start..]).await.unwrap();
    Some(bytes)
}

struct FixedSigner;
impl Signer for FixedSigner {
    fn sign(&self, _: &[u8]) -> Result<String, Error> {
        Ok("synthetic-signature".into())
    }
}
/// What a session did with what the venue sent behind its Logon.
struct Run {
    messages: Vec<(Message, usize)>,
    gaps: Vec<Error>,
    /// Client messages behind the Logon, as they stood on the wire.
    sent: Vec<Vec<u8>>,
}
/// Run one session against a venue that answers the Logon, and the query that follows if
/// `query` names one, and then writes `records` at once. The session is shut down after
/// `expected` messages, unless it has ended by itself.
async fn run(
    role: Role,
    encoding: Encoding,
    query: Option<&str>,
    records: Vec<Vec<u8>>,
    expected: usize,
) -> Run {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let queried = query.is_some();
    let venue = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read(encoding, &mut stream).await.unwrap();
        stream.write_all(&logon(encoding)).await.unwrap();
        let mut sent = vec![];
        if queried {
            sent.extend(read(encoding, &mut stream).await);
        }
        stream.write_all(&records.concat()).await.unwrap();
        while let Some(message) = read(encoding, &mut stream).await {
            sent.push(message);
        }
        sent
    });
    let config = Config::new(
        role,
        CompId::new("CLIENT").unwrap(),
        Credentials::external_ed25519("synthetic-key", Arc::new(FixedSigner)).unwrap(),
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .encoding(encoding)
    .endpoint(&address)
    .unwrap()
    .heartbeat(5)
    .unwrap();
    let (session, mut events, driver) = Session::connect(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
    };
    let first = next().await;
    assert!(
        matches!(first, Some(Event::Established { .. })),
        "{first:?}"
    );
    if let Some(id) = query {
        let request = Request::builder(role, RequestKind::Limits)
            .field("ReqID", Value::Id(WireId::new(id).unwrap()))
            .unwrap()
            .build()
            .unwrap();
        session
            .send(RequestId::new("query").unwrap(), request)
            .await
            .unwrap();
    }
    let (mut messages, mut gaps) = (vec![], vec![]);
    loop {
        match next().await {
            Some(Event::Message {
                message,
                candidates,
                ..
            }) => {
                assert!(gaps.is_empty(), "a message behind a gap");
                messages.push((message, candidates.len()));
                if messages.len() == expected {
                    session.shutdown();
                }
            }
            Some(Event::Gap { error, .. }) => gaps.push(error),
            Some(Event::Retired(_)) => break,
            other => panic!("{other:?}"),
        }
    }
    owner.await.unwrap().unwrap();
    Run {
        messages,
        gaps,
        sent: venue.await.unwrap(),
    }
}
fn sequences(run: &Run) -> Vec<u32> {
    let headers = run.messages.iter().map(|(message, _)| &message.header);
    headers.map(|header| header.sequence).collect()
}

/// A venue reports the orders of every API on a FIX session, and the others take IDs that the
/// [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#types) does not.
#[tokio::test]
async fn a_record_with_an_unreadable_identity_is_delivered_and_the_session_goes_on() {
    for role in ROLES {
        for encoding in ENCODINGS {
            let long = "x".repeat(37);
            for identity in ["desk.1", "", "a b", long.as_str(), "\u{e9}"] {
                let case = format!("{role:?} {encoding:?} {identity:?}");
                let records = [(2, "before"), (3, identity), (4, "after")]
                    .map(|(sequence, identity)| record(role, encoding, sequence, identity));
                let run = run(role, encoding, None, records.into(), 3).await;
                assert!(run.gaps.is_empty(), "{case}: {:?}", run.gaps);
                assert_eq!(sequences(&run), [2, 3, 4], "{case}");
                let name = carrier(role, encoding);
                let found = run
                    .messages
                    .iter()
                    .map(|(message, _)| message.field(name))
                    .collect::<Vec<_>>();
                assert_eq!(stated(found[0]), ("before", false), "{case}");
                assert_eq!(stated(found[2]), ("after", false), "{case}");
                // An empty optional binary text is how the schema states an absent field.
                if identity.is_empty() && name == "ClOrdID" && encoding != Encoding::Ascii {
                    assert_eq!(found[1], None, "{case}");
                    continue;
                }
                let readable = name == "Symbol" && !identity.is_empty();
                assert_eq!(stated(found[1]), (identity, !readable), "{case}");
                assert!(!format!("{:?}", found[1]).contains("desk") || readable);
            }
        }
    }
}

/// Every identity that the dictionaries list, wherever it stands. Each other field that may
/// not hold the text is refused, as `fix_field_errors_contract` shows.
#[test]
fn every_identity_of_every_message_is_kept_as_sent() {
    /// Neither a client ID nor printable ASCII, nor a number.
    const SENT: &str = "\u{2}not one\u{e9}";
    const ORDERS: [u32; 14] = [
        11, 17, 41, 55, 66, 112, 138, 1003, 6136, 25014, 25015, 25028, 25034, 25037,
    ];
    const MARKETS: [u32; 7] = [55, 112, 262, 320, 1003, 6136, 25037];
    fn unreadable(fields: &Fields, tag: u32, text: &str) -> usize {
        let here = fields.fields().iter().map(|field| match &field.value {
            Value::Unreadable(found) => {
                assert_eq!((field.tag, found.as_str()), (tag, text));
                1
            }
            Value::Group(entries) => entries.iter().map(|e| unreadable(e, tag, text)).sum(),
            _ => 0,
        });
        here.sum()
    }
    for role in ROLES {
        let identities = match role {
            Role::MarketData => &MARKETS[..],
            _ => &ORDERS[..],
        };
        let mut seen = std::collections::BTreeSet::new();
        for (kind, layout) in layouts(role) {
            let mut body = Body::default();
            render(&layout, true, &mut body);
            for index in 0..body.fields.len() {
                let mut fields = body.fields.clone();
                let tag = fields[index].0;
                if !identities.contains(&tag) {
                    continue;
                }
                for text in [SENT, ""] {
                    fields[index].1 = text.into();
                    let message = decode(role, &message(&kind, &fields))
                        .unwrap_or_else(|error| panic!("{role:?} {kind} {tag}: {error}"));
                    assert_eq!(unreadable(&message.body, tag, text), 1, "{kind} {tag}");
                }
                seen.insert(tag);
            }
        }
        assert_eq!(seen, identities.iter().copied().collect(), "{role:?}");
    }
}

/// A newer schema version can put a group before the first text of a message, and its header is
/// then read as that text. The pinned version has no group that the client does not know.
#[test]
fn a_binary_identity_with_a_control_character_is_refused_only_in_a_newer_version() {
    /// Where the header states the version, behind the framing header.
    const VERSION: usize = 12;
    for identity in ["\u{2}", "desk\n1", "a\u{1}41=b"] {
        for role in ROLES {
            let (name, tag) = match role {
                Role::MarketData => ("Symbol", 55),
                _ => ("ClOrdID", 11),
            };
            let mut wire = record(role, Encoding::Sbe, 2, identity);
            let pinned = decode_sbe(role, &wire).unwrap();
            assert_eq!(stated(pinned.field(name)), (identity, true), "{role:?}");
            wire[VERSION] += 1;
            assert!(
                matches!(
                    decode_sbe(role, &wire),
                    Err(Error::FixDecode { tag: Some(found), .. }) if found == tag
                ),
                "{role:?} {identity:?}"
            );
        }
    }
}

#[test]
fn a_request_refuses_an_identity_that_its_type_refuses() {
    for (name, text) in [
        ("ClOrdID", "desk.1"),
        ("ClOrdID", "fits"),
        ("ClOrdID", ""),
        ("Symbol", "BTCUSDT"),
        ("TestReqID", "a\u{1}b"),
        ("ListID", "a b"),
        ("Text", "free"),
    ] {
        let value = Value::Unreadable(SensitiveString::new(text));
        let answer = Fields::new(Role::OrderEntry).with(name, value);
        assert!(matches!(answer, Err(Error::FixField { .. })), "{name}");
    }
    for refused in ["", "a\u{1}b", "a\nb", "\u{7f}", "\u{e9}"] {
        assert!(WireId::new(refused).is_err(), "{refused:?}");
    }
}

fn unknown(fields: &Fields) -> Vec<(u32, &str)> {
    let fields = fields.fields().iter().filter(|field| field.name.is_none());
    fields
        .map(|field| match &field.value {
            Value::Text(text) => (field.tag, text.as_str()),
            other => panic!("{other:?}"),
        })
        .collect()
}
/// Text FIX negotiates no version, so a new group reaches every session at once.
#[tokio::test]
async fn a_repeating_group_that_the_dictionary_does_not_know_is_kept_in_source_order() {
    const GROUP: &str = "99990=2|99991=a|99992=b|99991=c|99992=d|";
    let kept = [
        (99990, "2"),
        (99991, "a"),
        (99992, "b"),
        (99991, "c"),
        (99992, "d"),
    ];
    for role in ROLES {
        let (kind, listed, group, rest) = if role == Role::MarketData {
            let entries = "268=2|269=0|270=1|271=2|";
            ("W", "262=depth|55=BTCUSDT|", entries, "269=1|270=2|271=3|")
        } else {
            let fees = "136=2|137=0.1|138=BNB|139=4|";
            ("8", "11=a|55=LTCBNB|", fees, "137=0.2|138=BNB|139=4|")
        };
        let fill = if role == Role::MarketData { "" } else { FILL };
        let body = |sequence, fields: &str| frame(&(header(kind, sequence) + fields));
        // At message level, then behind the fields of an entry.
        let records = vec![
            body(2, &format!("{GROUP}{listed}{fill}{group}{rest}")),
            body(3, &format!("{listed}{fill}{group}{GROUP}{rest}")),
            body(4, &format!("{listed}{fill}{group}{rest}")),
        ];
        let run = run(role, Encoding::Ascii, None, records, 3).await;
        assert!(run.gaps.is_empty(), "{role:?}: {:?}", run.gaps);
        assert_eq!(sequences(&run), [2, 3, 4]);
        let entries = |message: &Message| {
            let name = ["NoMDEntries", "NoMiscFees"].map(|name| message.field(name).cloned());
            match name.into_iter().flatten().next() {
                Some(Value::Group(entries)) => entries,
                other => panic!("{other:?}"),
            }
        };
        let [top, nested, plain] = [0, 1, 2].map(|index| &run.messages[index].0);
        assert_eq!(unknown(&top.body), kept);
        assert!(entries(top).iter().all(|entry| unknown(entry).is_empty()));
        assert_eq!(unknown(&nested.body), []);
        assert_eq!(unknown(&entries(nested)[0]), kept);
        assert_eq!(unknown(&entries(nested)[1]), []);
        // Nothing else of the message depends on the unknown fields.
        assert_eq!(entries(top), entries(plain));
    }
}

/// Run a session that receives a text message of `kind`, and then another one.
async fn run_text(role: Role, kind: &str, fields: &str) -> Run {
    let records = vec![
        frame(&(header(kind, 2) + fields)),
        record(role, Encoding::Ascii, 3, "a"),
    ];
    run(role, Encoding::Ascii, None, records, 2).await
}
/// A known tag that stands twice can be a wrong count of a known group, so it stays a fault.
#[tokio::test]
async fn an_unknown_group_that_repeats_a_known_tag_is_refused() {
    for role in ROLES {
        let (kind, listed) = match role {
            Role::MarketData => ("W", "262=a|55=BTCUSDT|268=1|269=0|270=1|271=2|".to_owned()),
            _ => ("8", format!("{FILL}11=a|55=LTCBNB|")),
        };
        // The message states its symbol already, and not its text.
        for (group, repeated) in [
            ("99990=1|55=BNBBTC|", 55),
            ("99990=2|99991=a|58=c|99991=b|58=d|", 58),
        ] {
            let run = run_text(role, kind, &(listed.clone() + group)).await;
            assert_eq!(sequences(&run), [3], "{role:?} {group}");
            assert!(
                matches!(
                    run.gaps[..],
                    [Error::FixDecode { tag: Some(tag), reason: "duplicate FIX field", .. }]
                        if tag == repeated
                ),
                "{role:?} {group}: {:?}",
                run.gaps
            );
        }
    }
}

/// Where a known tag of an unknown group stands decides what it is read as, if it stands once.
#[tokio::test]
async fn a_known_tag_that_an_unknown_group_states_once_is_read_by_its_place() {
    let text = |fields: &Fields, name| match fields.field(name) {
        Some(Value::Text(text)) => Some(text.as_str().to_owned()),
        Some(Value::Symbol(symbol)) => Some(symbol.as_str().to_owned()),
        None => None,
        other => panic!("{other:?}"),
    };
    for role in ROLES {
        // A message that lists the tag nowhere or for itself; then one with a group whose entries
        // may hold the tag `inner`, and the tags that this message lists only in the group.
        let (plain, kind, before, entries, group, inner, only) = match role {
            Role::MarketData => (
                ("W", "262=a|55=BTCUSDT|268=1|269=0|270=1|271=2|".to_owned()),
                "X",
                "262=a|",
                "268=2|279=0|270=1|269=0|55=BTCUSDT|279=0|270=2|269=1|",
                "NoMDEntries",
                (55, "Symbol"),
                &[(55, "BNBBTC"), (270, "3")][..],
            ),
            _ => (
                ("8", format!("{FILL}11=a|55=LTCBNB|")),
                "N",
                "429=4|431=3|",
                "73=2|55=LTCBNB|37=1|11=a|55=LTCBNB|37=2|11=b|",
                "NoOrders",
                (58, "Text"),
                &[(55, "BNBBTC"), (37, "3"), (11, "c")][..],
            ),
        };
        let unknown = "99990=2|99991=a|58=c|99991=b|";
        let run = run_text(role, plain.0, &(plain.1 + unknown)).await;
        assert_eq!(sequences(&run), [2, 3], "{role:?}");
        let message = &run.messages[0].0;
        assert_eq!(text(&message.body, "Text").as_deref(), Some("c"));

        // Behind an entry that may hold the tag, it is the entry's.
        let (tag, name) = inner;
        let fields = format!("{before}{entries}99990=1|{tag}=BNBBTC|");
        let run = run_text(role, kind, &fields).await;
        assert_eq!(sequences(&run), [2, 3], "{role:?}: {:?}", run.gaps);
        let message = &run.messages[0].0;
        let Some(Value::Group(entries_read)) = message.field(group) else {
            panic!("{message:?}")
        };
        assert_eq!(text(&message.body, name), None);
        assert_eq!(text(&entries_read[1], name).as_deref(), Some("BNBBTC"));

        // A tag that the message lists only in a group is refused outside it.
        for (tag, value) in only {
            let fields = format!("{before}99990=1|{tag}={value}|{entries}");
            let run = run_text(role, kind, &fields).await;
            assert_eq!(sequences(&run), [3], "{fields}");
            assert!(
                matches!(
                    run.gaps[..],
                    [Error::FixDecode {
                        tag: Some(found),
                        reason: "FIX group field outside its group",
                        ..
                    }] if found == *tag
                ),
                "{fields}: {:?}",
                run.gaps
            );
        }
    }
}

#[tokio::test]
async fn a_message_that_shows_a_sequence_gap_is_delivered_before_it() {
    for role in ROLES {
        for encoding in ENCODINGS {
            // Ahead, with another message behind it, and behind, as a repeat would be.
            for (numbers, received) in [(vec![2, 5, 6], 5), (vec![2, 1], 1)] {
                let case = format!("{role:?} {encoding:?} {numbers:?}");
                let records = numbers.iter().map(|n| record(role, encoding, *n, "a"));
                let run = run(role, encoding, None, records.collect(), usize::MAX).await;
                assert_eq!(sequences(&run), numbers, "{case}");
                let [error] = &run.gaps[..] else {
                    panic!("{case}: {:?}", run.gaps)
                };
                assert!(
                    matches!(
                        error,
                        Error::FixSequence { expected: 3, received: found } if *found == received
                    ),
                    "{case}: {error:?}"
                );
                let text = format!("expected 3, received {received}");
                assert!(error.to_string().ends_with(&text));
                assert_eq!(error.outcome(), None);
                assert!(run.sent.is_empty(), "{case}");
            }
        }
    }
}

/// A message out of sequence is evidence and no instruction: a `TestRequest` is not answered,
/// and a Logout does not make the end a clean one. It still names the request it answers.
#[tokio::test]
async fn a_message_out_of_sequence_is_attributed_and_not_acted_on() {
    for role in ROLES {
        let limits = "6136=mine|25003=1|25004=2|25005=0|25006=9|25007=10|25008=s|";
        let records = vec![
            frame(&(header("XLR", 9) + limits)),
            test_request(Encoding::Ascii, 10, "ignored"),
            frame(&header("5", 11)),
        ];
        let run = run(role, Encoding::Ascii, Some("mine"), records, usize::MAX).await;
        assert_eq!(sequences(&run), [9, 10, 11]);
        let candidates: Vec<_> = run.messages.iter().map(|(_, count)| *count).collect();
        assert_eq!(candidates, [1, 0, 0]);
        assert!(matches!(
            run.gaps[..],
            [Error::FixSequence {
                expected: 2,
                received: 9
            }]
        ));
        assert_eq!(run.sent.len(), 1, "only the query: {:?}", run.sent);
    }
}

#[tokio::test]
async fn messages_behind_the_one_that_ends_the_session_are_delivered() {
    for role in ROLES {
        for (last, error) in [
            (header("2", 2) + "7=1|16=0|", true),
            (header("1", 2) + "112=\u{e9}|", true),
            (header("5", 2), false),
        ] {
            let records = vec![
                frame(&last),
                record(role, Encoding::Ascii, 3, "desk.1"),
                record(role, Encoding::Ascii, 4, "b"),
            ];
            let run = run(role, Encoding::Ascii, None, records, usize::MAX).await;
            assert_eq!(sequences(&run), [2, 3, 4], "{role:?} {last}");
            assert_eq!(run.gaps.len(), usize::from(error), "{role:?} {last}");
        }
        // What cannot be read behind a Logout is reported, and not passed over.
        let records = vec![
            frame(&header("5", 2)),
            frame(&(header("3", 3) + "45=many|")),
        ];
        let run = run(role, Encoding::Ascii, None, records, usize::MAX).await;
        assert_eq!(sequences(&run), [2]);
        assert!(matches!(run.gaps[..], [Error::FixDecode { .. }]));
    }
}

/// A sequence gap as `(expected, received)`.
fn jumps(run: &Run) -> Vec<(u32, u32)> {
    let jumps = run.gaps.iter().filter_map(|error| match error {
        Error::FixSequence { expected, received } => Some((*expected, *received)),
        _ => None,
    });
    jumps.collect()
}
fn logout(encoding: Encoding, sequence: u32) -> Vec<u8> {
    if encoding == Encoding::Ascii {
        return frame(&header("5", sequence));
    }
    // An empty `Text`, which has a length of two bytes.
    binary(0, 20_004, sequence, &[0, 0])
}
/// A Logout ends the session without a failure, so nothing else would tell of the loss.
#[tokio::test]
async fn every_sequence_gap_behind_the_end_of_a_session_is_reported() {
    for role in ROLES {
        for encoding in ENCODINGS {
            for (numbers, gaps) in [
                (vec![9], vec![(3, 9)]),
                // A repeat does not change which number is the next one.
                (vec![9, 7, 10, 12], vec![(3, 9), (10, 7), (11, 12)]),
                (vec![3, 2, 4], vec![(4, 2)]),
            ] {
                let case = format!("{role:?} {encoding:?} {numbers:?}");
                let behind = numbers.iter().map(|n| record(role, encoding, *n, "a"));
                let records = [logout(encoding, 2)].into_iter().chain(behind).collect();
                let run = run(role, encoding, None, records, usize::MAX).await;
                assert_eq!(sequences(&run), [&[2][..], &numbers].concat(), "{case}");
                assert_eq!(jumps(&run), gaps, "{case}");
                assert_eq!(run.gaps.len(), gaps.len(), "{case}: {:?}", run.gaps);
                assert_eq!(run.sent.len(), 1, "only the Logout: {case}");
            }
            // The gap that ends the session hides neither a later one nor a broken frame. Where the
            // next message starts behind that one is unknown.
            let mut unreadable = record(role, encoding, 9, "a");
            let last = unreadable.len() - 1;
            if encoding == Encoding::Ascii {
                unreadable[last - 1] ^= 1;
            } else {
                // Another encoding than the framing header has to state.
                unreadable[4] ^= 1;
            }
            let sound = [2, 5, 8].map(|n| record(role, encoding, n, "a"));
            let unread = record(role, encoding, 10, "a");
            let records = sound.into_iter().chain([unreadable, unread]).collect();
            let run = run(role, encoding, None, records, usize::MAX).await;
            assert_eq!(sequences(&run), [2, 5, 8]);
            assert_eq!(jumps(&run), [(3, 5), (6, 8)]);
            assert!(
                matches!(run.gaps[2..], [Error::FixDecode { .. }]),
                "{role:?} {encoding:?}: {:?}",
                run.gaps
            );
        }
    }
}

/// Messages in sound frames that do not decode, each with the number that its header states.
fn undecodable(role: Role, encoding: Encoding, sequence: u32) -> Vec<Vec<u8>> {
    if encoding == Encoding::Ascii {
        let mut messages = vec![
            frame(&(header("3", sequence) + "45=many|")),
            frame(&(header("3", sequence) + "no separator|")),
        ];
        if role != Role::MarketData {
            // A fill that states one fee too few.
            let fees = "11=a|55=LTCBNB|136=1|137=0.1|138=BNB|139=4|137=0.2|138=BNB|139=4|";
            messages.push(frame(&(header("8", sequence) + FILL + fees)));
        }
        return messages;
    }
    let sound = record(role, encoding, sequence, "a");
    // Another template than any that the schema lists, and a byte behind the last field.
    let mut unlisted = sound.clone();
    unlisted[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
    vec![unlisted, framed(&[&sound[6..], &[0]].concat())]
}
/// The length of a sound frame says where the next message starts, whatever is wrong inside.
#[tokio::test]
async fn messages_behind_one_that_does_not_decode_are_delivered() {
    for role in ROLES {
        for encoding in ENCODINGS {
            let sound = |n: u32| record(role, encoding, n, "a");
            let variants = undecodable(role, encoding, 0).len();
            for variant in 0..variants {
                let refused = |n| undecodable(role, encoding, n).swap_remove(variant);
                for (records, delivered, gaps, failures) in [
                    // It ends the session, alone or with another one.
                    (
                        vec![sound(2), refused(3), sound(4), sound(5)],
                        vec![2, 4, 5],
                        vec![],
                        1,
                    ),
                    (
                        vec![sound(2), refused(3), refused(4), sound(5), sound(9)],
                        vec![2, 5, 9],
                        vec![(6, 9)],
                        3,
                    ),
                    // Its own number shows a gap as well.
                    (
                        vec![sound(2), refused(6), sound(7)],
                        vec![2, 7],
                        vec![(3, 6)],
                        2,
                    ),
                    // It follows what ended the session.
                    (
                        vec![sound(2), sound(5), refused(6), sound(7), sound(20)],
                        vec![2, 5, 7, 20],
                        vec![(3, 5), (8, 20)],
                        3,
                    ),
                    (
                        vec![logout(encoding, 2), refused(3), sound(4), sound(9)],
                        vec![2, 4, 9],
                        vec![(5, 9)],
                        2,
                    ),
                ] {
                    let case = format!("{role:?} {encoding:?} {variant} {delivered:?}");
                    let run = run(role, encoding, None, records, usize::MAX).await;
                    assert_eq!(sequences(&run), delivered, "{case}");
                    assert_eq!(jumps(&run), gaps, "{case}");
                    assert_eq!(run.gaps.len(), failures, "{case}: {:?}", run.gaps);
                    let refusals = run.gaps.iter().filter(|error| {
                        matches!(error, Error::FixDecode { .. } | Error::BinaryDecode { .. })
                    });
                    assert_eq!(refusals.count(), failures - gaps.len(), "{case}");
                }
            }
        }
    }
}

/// A refused message whose own number cannot be read counts as the next one.
#[tokio::test]
async fn a_message_without_a_readable_number_shows_no_sequence_gap() {
    for role in ROLES {
        for encoding in ENCODINGS {
            let unnumbered = if encoding == Encoding::Ascii {
                let sound = header("0", 99);
                ["34=+3|", "34=|", "", "34=99|34=3|", "34=4294967296|"]
                    .map(|number| frame(&sound.replace("34=99|", number)))
                    .to_vec()
            } else {
                // The header of another schema need not have the number in this place.
                let mut other = record(role, encoding, 99, "a");
                other[10] ^= 2;
                vec![other]
            };
            for message in unnumbered {
                for (next, gaps) in [(4, vec![]), (6, vec![(4, 6)])] {
                    let sound = |n| record(role, encoding, n, "a");
                    let records = vec![sound(2), message.clone(), sound(next)];
                    let run = run(role, encoding, None, records, usize::MAX).await;
                    assert_eq!(sequences(&run), [2, next], "{role:?} {encoding:?}");
                    assert_eq!(jumps(&run), gaps, "{role:?} {encoding:?}");
                    assert_eq!(run.gaps.len(), 1 + gaps.len(), "{:?}", run.gaps);
                }
            }
        }
    }
}

/// The venue keeps the connection open and never sends the rest of the last message.
#[tokio::test]
async fn a_partial_message_behind_a_logout_is_reported() {
    for role in ROLES {
        for encoding in ENCODINGS {
            let mut partial = record(role, encoding, 4, "a");
            partial.truncate(partial.len() / 2);
            let records = vec![logout(encoding, 2), record(role, encoding, 3, "a"), partial];
            let run = run(role, encoding, None, records, usize::MAX).await;
            assert_eq!(sequences(&run), [2, 3], "{role:?} {encoding:?}");
            assert!(
                matches!(
                    run.gaps[..],
                    [Error::Gap("FIX Logout followed by a partial frame")]
                ),
                "{role:?} {encoding:?}: {:?}",
                run.gaps
            );
        }
    }
}

/// More than one read can take. The client states no more than it has read.
#[tokio::test]
async fn messages_behind_the_end_are_delivered_without_a_hole() {
    for role in ROLES {
        for encoding in ENCODINGS {
            let numbers: Vec<u32> = [2].into_iter().chain(5..205).collect();
            let records = numbers.iter().map(|n| record(role, encoding, *n, "a"));
            let run = run(role, encoding, None, records.collect(), usize::MAX).await;
            let delivered = sequences(&run);
            assert!(numbers.starts_with(&delivered), "{delivered:?}");
            assert_eq!(jumps(&run), [(3, 5)]);
            assert_eq!(run.gaps.len(), 1);
        }
    }
}

/// The message may be another account's, so it is no evidence about this one. Neither is its
/// number, which is one of the other session's.
#[tokio::test]
async fn a_message_for_another_session_is_reported_and_not_delivered() {
    for role in ROLES {
        for (own, other) in [("56=CLIENT", "56=OTHER"), ("49=SPOT", "49=OTHER")] {
            // The second one does not decode either.
            for fields in ["", "45=many|"] {
                for (sequence, next, gaps) in [(3, 3, vec![]), (7, 3, vec![]), (3, 4, vec![(3, 4)])]
                {
                    let foreign = header("3", sequence).replace(own, other) + fields;
                    let sound = |n| record(role, Encoding::Ascii, n, "a");
                    for first in [sound(2), logout(Encoding::Ascii, 2)] {
                        let records = vec![first, frame(&foreign), sound(next)];
                        let run = run(role, Encoding::Ascii, None, records, usize::MAX).await;
                        assert_eq!(sequences(&run), [2, next], "{role:?} {foreign}");
                        assert!(matches!(
                            run.gaps[0],
                            Error::Gap("FIX session component mismatch")
                        ));
                        assert_eq!(jumps(&run), gaps, "{role:?} {foreign}");
                        assert_eq!(run.gaps.len(), 1 + gaps.len(), "{:?}", run.gaps);
                    }
                }
            }
        }
    }
}

/// `TestReqID` is an "arbitrary string" of printable ASCII, which includes the space:
/// <https://developers.binance.com/en/docs/products/spot/fix-api#testrequest>.
#[tokio::test]
async fn a_test_request_is_answered_with_its_exact_text() {
    for role in ROLES {
        for encoding in ENCODINGS {
            let printable: String = (b' '..=b'~')
                .map(char::from)
                // Stands for the separator in these fixtures.
                .filter(|character| *character != '|')
                .collect();
            let texts = ["hello world", " ", " edge ", printable.as_str(), "10=000"];
            let records = (2..).zip(texts);
            let records = records.map(|(sequence, id)| test_request(encoding, sequence, id));
            let run = run(role, encoding, None, records.collect(), texts.len()).await;
            assert!(run.gaps.is_empty(), "{role:?} {encoding:?}: {:?}", run.gaps);
            // The last message is the Logout that the shutdown sends.
            let (logout, answers) = run.sent.split_last().unwrap();
            let read = |wire: &Vec<u8>| {
                if encoding == Encoding::Sbe {
                    decode_sbe(role, wire).unwrap()
                } else {
                    decode(role, wire).unwrap()
                }
            };
            assert_eq!(read(logout).kind.as_str(), "5");
            if encoding != Encoding::Sbe {
                for wire in answers {
                    // One separator behind each of the nine fields: no text has added one.
                    assert_eq!(wire.iter().filter(|b| b.is_ascii_control()).count(), 9);
                }
            }
            let answers: Vec<_> = answers.iter().map(read).collect();
            assert_eq!(answers.len(), texts.len());
            for ((answer, (request, _)), text) in answers.iter().zip(&run.messages).zip(texts) {
                assert_eq!(stated(request.field("TestReqID")), (text, false));
                assert_eq!(answer.kind.as_str(), "0");
                assert_eq!(answer.field("TestReqID"), request.field("TestReqID"));
            }
        }
    }
}

/// No answer can mirror these, so the request is delivered and the session ends at once.
#[tokio::test]
async fn a_test_request_that_cannot_be_mirrored_sends_nothing() {
    for role in ROLES {
        for encoding in ENCODINGS {
            for text in ["", "\u{e9}", "a\u{2}b", "line\n"] {
                let case = format!("{role:?} {encoding:?} {text:?}");
                let records = vec![test_request(encoding, 2, text)];
                let run = run(role, encoding, None, records, usize::MAX).await;
                assert!(run.sent.is_empty(), "{case}");
                assert_eq!(stated(run.messages[0].0.field("TestReqID")), (text, true));
                assert!(matches!(
                    run.gaps[..],
                    [Error::Gap("FIX TestReqID cannot be echoed")]
                ));
            }
        }
    }
}
