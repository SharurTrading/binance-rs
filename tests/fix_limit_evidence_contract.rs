// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What each entry of a FIX `LimitResponse <XLR>` does to its session and to the account.
//! Every entry is delivered. Only an order or message limit whose interval is stated holds
//! later sends, and only a malformed entry ends the session.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]
use binance_client::{
    BudgetLimits, Budgets, Credentials, Decimal, Error, Outcome, RequestId, Signer, Symbol,
    spot::fix::{
        AccountBudgets, Attempt, ClientId, CompId, Config, Encoding, Event, Events, Message,
        Request, RequestKind, Role, SendFailure, Session, Value, WireId, decode, decode_sbe,
    },
};
use std::{fmt::Write as _, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

const ROLES: [Role; 3] = [Role::OrderEntry, Role::DropCopy, Role::MarketData];
const ENCODINGS: [Encoding; 3] = [Encoding::Ascii, Encoding::AsciiSbe, Encoding::Sbe];

/// One entry of `NoLimitIndicators (25003)`.
#[derive(Clone, Copy, Debug)]
struct Limit {
    kind: char,
    count: i64,
    maximum: i64,
    interval: Option<i64>,
    unit: Option<char>,
}
const fn limit(
    kind: char,
    count: i64,
    maximum: i64,
    interval: Option<i64>,
    unit: Option<char>,
) -> Limit {
    Limit {
        kind,
        count,
        maximum,
        interval,
        unit,
    }
}

fn text_frame(body: &str) -> Vec<u8> {
    let body = body.replace('|', "\x01");
    let mut message = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
    let sum = message.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    message.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    message
}
fn text_header(kind: &str, sequence: u32, component: &str) -> String {
    format!("35={kind}|34={sequence}|49=SPOT|56={component}|52=20270101-01:02:03.000001|")
}
/// A message of FIX SBE schema 1:2 behind its framing header.
fn binary_frame(block: u16, template: u16, sequence: u32, body: &[u8]) -> Vec<u8> {
    let mut message = vec![];
    for value in [block, template, 1, 2] {
        message.extend_from_slice(&value.to_le_bytes());
    }
    message.extend_from_slice(&sequence.to_le_bytes());
    message.extend_from_slice(&1_798_765_323_000_001_i64.to_le_bytes());
    message.extend_from_slice(body);
    let length = u32::try_from(message.len() + 6).unwrap();
    let mut framed = length.to_le_bytes().to_vec();
    framed.extend_from_slice(&0xeb50_u16.to_le_bytes());
    framed.extend_from_slice(&message);
    framed
}
fn logon(encoding: Encoding, component: &str) -> Vec<u8> {
    if encoding == Encoding::Ascii {
        let body = text_header("A", 1, component) + "98=0|108=5|25037=synthetic-server|";
        return text_frame(&body);
    }
    let mut body = vec![0];
    body.extend_from_slice(&5_u32.to_le_bytes());
    body.extend_from_slice(&[0, 16]);
    body.extend_from_slice(b"synthetic-server");
    binary_frame(6, 20_009, 1, &body)
}
fn limit_response(
    encoding: Encoding,
    component: &str,
    sequence: u32,
    entries: &[Limit],
) -> Vec<u8> {
    if encoding == Encoding::Ascii {
        let mut body = text_header("XLR", sequence, component);
        write!(body, "6136=limits|25003={}|", entries.len()).unwrap();
        for entry in entries {
            write!(
                body,
                "25004={}|25005={}|25006={}|",
                entry.kind, entry.count, entry.maximum
            )
            .unwrap();
            if let Some(interval) = entry.interval {
                write!(body, "25007={interval}|").unwrap();
            }
            if let Some(unit) = entry.unit {
                write!(body, "25008={unit}|").unwrap();
            }
        }
        return text_frame(&body);
    }
    // Template 121: a group of 22-byte entries, then `ReqID`. An absent optional integer is
    // its largest value, and an absent optional character is zero.
    let mut body = vec![22, u8::try_from(entries.len()).unwrap()];
    for entry in entries {
        body.push(u8::try_from(entry.kind).unwrap());
        body.extend_from_slice(&u64::try_from(entry.count).unwrap().to_le_bytes());
        body.extend_from_slice(&u64::try_from(entry.maximum).unwrap().to_le_bytes());
        let interval = entry
            .interval
            .map_or(u32::MAX, |interval| u32::try_from(interval).unwrap());
        body.extend_from_slice(&interval.to_le_bytes());
        body.push(entry.unit.map_or(0, |unit| u8::try_from(unit).unwrap()));
    }
    body.push(6);
    body.extend_from_slice(b"limits");
    binary_frame(0, 121, sequence, &body)
}

/// Read one client message, or `None` once the client has closed the connection.
async fn read(role: Role, encoding: Encoding, stream: &mut TcpStream) -> Option<Message> {
    if encoding == Encoding::Sbe {
        let length = stream.read_u32_le().await.ok()?;
        let mut bytes = length.to_le_bytes().to_vec();
        bytes.resize(usize::try_from(length).unwrap(), 0);
        stream.read_exact(&mut bytes[4..]).await.unwrap();
        return Some(decode_sbe(role, &bytes).unwrap());
    }
    let mut bytes = vec![];
    loop {
        bytes.push(stream.read_u8().await.ok()?);
        if bytes.last() == Some(&1)
            && bytes.len() >= 7
            && bytes[bytes.len() - 7..].starts_with(b"10=")
        {
            return Some(decode(role, &bytes).unwrap());
        }
    }
}
/// A venue that answers each `LimitQuery <XLQ>` with the next of `replies`, and returns the
/// kinds of every message that reached it.
async fn venue(
    listener: TcpListener,
    role: Role,
    encoding: Encoding,
    component: &'static str,
    replies: Vec<Vec<Limit>>,
) -> Vec<String> {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut replies = (2..).zip(replies);
    let mut kinds = vec![];
    while let Some(message) = read(role, encoding, &mut stream).await {
        let kind = message.kind.as_str().to_owned();
        let answer = match kind.as_str() {
            "A" => Some(logon(encoding, component)),
            "XLQ" => replies
                .next()
                .map(|(sequence, entries)| limit_response(encoding, component, sequence, &entries)),
            _ => None,
        };
        if let Some(answer) = answer {
            stream.write_all(&answer).await.unwrap();
        }
        kinds.push(kind);
    }
    kinds
}

struct FixedSigner;
impl Signer for FixedSigner {
    fn sign(&self, _: &[u8]) -> Result<String, Error> {
        Ok("synthetic-signature".into())
    }
}
fn scope() -> AccountBudgets {
    AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap())
}

struct Running {
    role: Role,
    session: Session,
    events: Events,
    owner: JoinHandle<Result<(), Error>>,
    venue: JoinHandle<Vec<String>>,
}
impl Running {
    async fn start(
        account: &AccountBudgets,
        role: Role,
        encoding: Encoding,
        component: &'static str,
        replies: Vec<Vec<Limit>>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("tcp://{}", listener.local_addr().unwrap());
        let venue = tokio::spawn(venue(listener, role, encoding, component, replies));
        let config = Config::new(
            role,
            CompId::new(component).unwrap(),
            Credentials::external_ed25519("synthetic-key", Arc::new(FixedSigner)).unwrap(),
            account.clone(),
        )
        .unwrap()
        .encoding(encoding)
        .endpoint(&address)
        .unwrap()
        .heartbeat(5)
        .unwrap()
        .with_exit_reserve(2);
        let (session, events, driver) = Session::connect(config).await.unwrap();
        let mut running = Self {
            role,
            session,
            events,
            owner: tokio::spawn(driver.run()),
            venue,
        };
        let first = running.next().await;
        assert!(
            matches!(first, Some(Event::Established { .. })),
            "{first:?}"
        );
        running
    }
    async fn next(&mut self) -> Option<Event> {
        tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .unwrap()
    }
    async fn query(&self, id: &str) -> Result<Attempt, Box<SendFailure>> {
        let request = Request::builder(self.role, RequestKind::Limits)
            .field("ReqID", Value::Id(WireId::new("limits").unwrap()))
            .unwrap()
            .build()
            .unwrap();
        self.session
            .send(RequestId::new(id).unwrap(), request)
            .await
            .map_err(Box::new)
    }
    async fn order(&self, id: &str) -> Result<Attempt, Box<SendFailure>> {
        let request = Request::builder(self.role, RequestKind::NewOrderSingle)
            .field("ClOrdID", Value::ClientId(ClientId::new(id).unwrap()))
            .unwrap()
            .field("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap()
            .field("Side", Value::Code("1".into()))
            .unwrap()
            .field("OrdType", Value::Code("1".into()))
            .unwrap()
            .field("OrderQty", Value::Quantity(Decimal::ONE))
            .unwrap()
            .build()
            .unwrap();
        self.session
            .send(RequestId::new(id).unwrap(), request)
            .await
            .map_err(Box::new)
    }
    /// The next event is a `LimitResponse` that holds exactly `expected`, in order.
    async fn assert_delivered(&mut self, expected: &[Limit]) {
        let event = self.next().await;
        let Some(Event::Message { message, .. }) = event else {
            panic!("{event:?}");
        };
        assert_eq!(message.kind.as_str(), "XLR");
        let Some(Value::Group(entries)) = message.field("NoLimitIndicators") else {
            panic!("{message:?}");
        };
        assert_eq!(entries.len(), expected.len());
        for (entry, limit) in entries.iter().zip(expected) {
            let code = |code: char| Value::Code(code.into());
            assert_eq!(entry.get("LimitType"), Some(&code(limit.kind)));
            for (name, number) in [
                ("LimitCount", Some(limit.count)),
                ("LimitMax", Some(limit.maximum)),
                ("LimitResetInterval", limit.interval),
            ] {
                assert_eq!(entry.get(name), number.map(Value::Integer).as_ref());
            }
            assert_eq!(
                entry.get("LimitResetIntervalResolution"),
                limit.unit.map(code).as_ref()
            );
        }
    }
    /// The session ends by its own logout, with no gap, and the venue received `expected`.
    async fn assert_clean_end(mut self, expected: &[&str]) {
        self.session.shutdown();
        let last = self.next().await;
        assert!(matches!(last, Some(Event::Retired(_))), "{last:?}");
        self.owner.await.unwrap().unwrap();
        assert_eq!(self.venue.await.unwrap(), expected);
    }
}
fn assert_held(sent: Result<Attempt, Box<SendFailure>>) {
    let failure = sent.unwrap_err();
    assert_eq!(failure.attempt.outcome, Outcome::NotSent);
    assert!(
        matches!(failure.error, Error::Admission { .. }),
        "{failure:?}"
    );
}

/// On every role and encoding, `entries` are delivered and the session stays up. Each one
/// states a limit that is used up, so a budget that took any of them would refuse the second
/// query, or the order of another session of the same account.
async fn assert_only_evidence(entries: &[Limit]) {
    for role in ROLES {
        for encoding in ENCODINGS {
            let account = scope();
            let replies = vec![entries.to_vec(), entries.to_vec()];
            let mut subject = Running::start(&account, role, encoding, "CLIENT", replies).await;
            let orders = Running::start(
                &account,
                Role::OrderEntry,
                Encoding::Ascii,
                "ORDERS",
                vec![],
            )
            .await;
            for id in ["first", "second"] {
                subject.query(id).await.unwrap();
                subject.assert_delivered(entries).await;
            }
            orders.order("order").await.unwrap();
            orders.assert_clean_end(&["A", "D", "5"]).await;
            subject.assert_clean_end(&["A", "XLQ", "XLQ", "5"]).await;
        }
    }
}

/// The market data dictionary lists the limit type 3 as `SUBSCRIPTION_LIMIT`, and the binary
/// schema as `SubscriptionLimit`. By that name it is neither an order nor a message limit.
#[tokio::test]
async fn a_subscription_limit_is_evidence_with_or_without_a_reset_interval() {
    assert_only_evidence(&[
        limit('3', 1, 1, None, None),
        limit('3', 1, 1, Some(1), Some('d')),
    ])
    .await;
}

#[tokio::test]
async fn an_unlisted_limit_type_is_evidence_and_not_a_budget() {
    assert_only_evidence(&[
        limit('9', 1, 1, None, None),
        limit('9', 1, 1, Some(1), Some('d')),
        // What the venue sends for a type that only a later binary schema has.
        limit('~', 1, 1, Some(1), Some('d')),
    ])
    .await;
}

/// `LimitResetInterval` and its unit are each optional, and the unit can be one that the
/// pinned schemas do not list. Without both there is no window to count in, whatever number
/// the interval is.
#[tokio::test]
async fn an_order_or_message_limit_without_a_known_interval_is_evidence() {
    for kind in ['1', '2'] {
        assert_only_evidence(&[
            limit(kind, 1, 1, None, None),
            limit(kind, 1, 1, Some(1), None),
            limit(kind, 1, 1, None, Some('d')),
            limit(kind, 1, 1, Some(1), Some('w')),
            limit(kind, 1, 1, Some(1), Some('~')),
            limit(kind, 1, 1, Some(0), None),
            limit(kind, 1, 1, Some(0), Some('w')),
        ])
        .await;
    }
}

/// Entries that hold nothing neither replace the limits stated before them nor hide the ones
/// stated behind them.
#[tokio::test]
async fn stated_limits_stay_in_force_beside_entries_that_are_only_evidence() {
    let evidence = [
        limit('3', 0, 1000, None, None),
        limit('9', 0, 1000, Some(1), Some('d')),
        limit('1', 0, 1000, None, None),
        limit('2', 0, 1000, None, None),
    ];
    // Two of the ten messages are reserved, so one more query fits behind seven.
    let mut limits = evidence.to_vec();
    limits.push(limit('2', 7, 10, Some(1), Some('d')));
    limits.push(limit('1', 1, 1, Some(1), Some('d')));
    for role in ROLES {
        for encoding in ENCODINGS {
            let account = scope();
            let replies = vec![limits.clone(), evidence.to_vec()];
            let mut subject = Running::start(&account, role, encoding, "CLIENT", replies).await;
            let orders = Running::start(
                &account,
                Role::OrderEntry,
                Encoding::Ascii,
                "ORDERS",
                vec![],
            )
            .await;
            subject.query("first").await.unwrap();
            subject.assert_delivered(&limits).await;
            subject.query("second").await.unwrap();
            subject.assert_delivered(&evidence).await;
            assert_held(subject.query("third").await);
            assert_held(orders.order("order").await);
            orders.assert_clean_end(&["A", "5"]).await;
            subject.assert_clean_end(&["A", "XLQ", "XLQ", "5"]).await;
        }
    }
}

/// `NoLimitIndicators` is a repeating group, so one reply can state a limit of the same type
/// for several intervals. Each holds later sends, in whichever order they are stated.
#[tokio::test]
async fn limits_of_one_type_hold_for_every_interval_a_reply_states() {
    // Two messages are reserved and the logout needs one, so eight of ten is used up.
    let used = [
        limit('2', 8, 10, Some(1), Some('d')),
        limit('1', 1, 1, Some(1), Some('d')),
    ];
    let free = [
        limit('2', 0, 1000, Some(1), Some('s')),
        limit('1', 0, 1000, Some(1), Some('s')),
    ];
    for limits in [[used, free].concat(), [free, used].concat()] {
        for role in ROLES {
            for encoding in ENCODINGS {
                let account = scope();
                let replies = vec![limits.clone()];
                let mut subject = Running::start(&account, role, encoding, "CLIENT", replies).await;
                let orders = Running::start(
                    &account,
                    Role::OrderEntry,
                    Encoding::Ascii,
                    "ORDERS",
                    vec![],
                )
                .await;
                subject.query("first").await.unwrap();
                subject.assert_delivered(&limits).await;
                assert_held(subject.query("second").await);
                assert_held(orders.order("order").await);
                orders.assert_clean_end(&["A", "5"]).await;
                subject.assert_clean_end(&["A", "XLQ", "5"]).await;
            }
        }
    }
}

/// A count or maximum below zero is malformed for every limit type, and so is an interval
/// that no window can have. The reply is delivered, and the session then reports the fault.
#[tokio::test]
async fn a_malformed_limit_is_delivered_and_then_reported_as_a_gap() {
    let mut cases = vec![];
    for kind in ['1', '2', '3', '9'] {
        cases.push((Encoding::Ascii, limit(kind, -1, 1, None, None)));
        cases.push((Encoding::Ascii, limit(kind, 1, -1, None, None)));
    }
    for kind in ['1', '2'] {
        cases.push((Encoding::Ascii, limit(kind, 0, 1, Some(-1), Some('s'))));
        cases.push((Encoding::Ascii, limit(kind, 0, 1, Some(-1), None)));
        // Only text can state an interval whose milliseconds overflow: binary has 32 bits.
        for unit in ['s', 'm', 'h', 'd'] {
            let overflowing = limit(kind, 0, 1, Some(i64::MAX), Some(unit));
            cases.push((Encoding::Ascii, overflowing));
        }
        for encoding in ENCODINGS {
            cases.push((encoding, limit(kind, 0, 1, Some(0), Some('s'))));
        }
    }
    // This interval fits, but an order window also needs an end on the clock.
    let endless = limit('1', 0, 1, Some(18_446_744_073_709_551), Some('s'));
    cases.push((Encoding::Ascii, endless));
    for (encoding, entry) in cases {
        for role in ROLES {
            let replies = vec![vec![entry]];
            let mut subject = Running::start(&scope(), role, encoding, "CLIENT", replies).await;
            let sent = subject.query("first").await.unwrap();
            subject.assert_delivered(&[entry]).await;
            let event = subject.next().await;
            let Some(Event::Gap {
                error: Error::Gap(_),
                attempts,
                ..
            }) = event
            else {
                panic!("{role:?} {entry:?}: {event:?}");
            };
            assert_eq!(attempts, [sent]);
            assert!(matches!(subject.next().await, Some(Event::Retired(_))));
            subject.owner.await.unwrap().unwrap();
            assert_eq!(subject.venue.await.unwrap(), ["A", "XLQ"]);
        }
    }
}
