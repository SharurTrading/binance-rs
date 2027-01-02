// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A FIX text message whose repeating group does not hold the number of entries it
//! states is refused, on every session role and for every group of the dictionaries.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]
use binance_client::{
    BudgetLimits, Budgets, Credentials, Error, Outcome, RequestId, Signer, Symbol,
    spot::fix::{
        AccountBudgets, ClientId, CompId, Config, Event, Message, Request, RequestKind, Role,
        Session, Value, WireId, decode,
    },
};
use serde_json::Value as Json;
use std::{collections::BTreeMap, fmt::Write as _, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const ROLES: [Role; 3] = [Role::OrderEntry, Role::DropCopy, Role::MarketData];
/// Entries that [`render`] writes into every group.
const ENTRIES: usize = 2;
const ORDER_LIST: &str = "N";
/// `Text`, `OrdRejReason` and `ErrorCode`: the FIX page lists them for `ListStatus`
/// itself, the dictionary and the binary schema for its orders.
const LISTED_IN_BOTH_PLACES: [u32; 3] = [58, 103, 25016];

/// One field of a message in the official dictionary, with its own fields if it is a group.
struct Node {
    tag: u32,
    value: String,
    required: bool,
    group: Option<Vec<Node>>,
}
/// A message kind and everything its dictionary entry lists, components resolved.
type Layout = (String, Vec<Node>);

fn layouts(role: Role) -> Vec<Layout> {
    let raw = match role {
        Role::MarketData => include_str!("../schema/spot/fix-md.json"),
        _ => include_str!("../schema/spot/fix-oe.json"),
    };
    let root: Json = serde_json::from_str(raw).unwrap();
    let section = |kind: &str| {
        let sections = root["schema"]["children"].as_array().unwrap();
        children(sections.iter().find(|s| s["kind"] == kind).unwrap())
    };
    let named = |kind| -> BTreeMap<&str, &Json> {
        let nodes = section(kind).iter();
        nodes.map(|n| (n["name"].as_str().unwrap(), n)).collect()
    };
    let (fields, components) = (named("fields"), named("components"));
    section("messages")
        .iter()
        .map(|message| {
            (
                message["msgtype"].as_str().unwrap().to_owned(),
                nodes(children(message), &fields, &components),
            )
        })
        .collect()
}
fn children(node: &Json) -> &[Json] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}
fn nodes(
    listed: &[Json],
    fields: &BTreeMap<&str, &Json>,
    components: &BTreeMap<&str, &Json>,
) -> Vec<Node> {
    let mut output = Vec::new();
    for node in listed {
        let name = node["name"].as_str().unwrap();
        if node["kind"] == "component" {
            output.extend(nodes(children(components[name]), fields, components));
            continue;
        }
        let field = fields[name];
        output.push(Node {
            tag: field["number"].as_str().unwrap().parse().unwrap(),
            value: example(field),
            required: node["required"] == "Y",
            group: (node["kind"] == "group").then(|| nodes(children(node), fields, components)),
        });
    }
    output
}
fn example(field: &Json) -> String {
    if let Some(value) = children(field).first() {
        return value["enum"].as_str().unwrap().into();
    }
    match (
        field["name"].as_str().unwrap(),
        field["type"].as_str().unwrap(),
    ) {
        ("Symbol" | "CounterSymbol", _) => "BTCUSDT",
        ("MiscFeeCurr", _) | (_, "CURRENCY") => "BNB",
        (_, "BOOLEAN") => "Y",
        (_, "UTCTIMESTAMP") => "20270101-01:02:03.000001",
        _ => "1",
    }
    .into()
}

/// The fields of a message as written, and where each group and its entries start.
#[derive(Default)]
struct Body {
    fields: Vec<(u32, String)>,
    groups: Vec<Written>,
}
struct Written {
    /// Index of the field that states the count.
    count: usize,
    /// Index of the first field of each entry.
    entries: Vec<usize>,
}
/// Write the listed fields in dictionary order, each group with [`ENTRIES`] entries.
/// Without `optional`, only groups and required fields are written.
fn render(listed: &[Node], optional: bool, body: &mut Body) {
    for node in listed {
        if let Some(group) = &node.group {
            let count = body.fields.len();
            body.fields.push((node.tag, ENTRIES.to_string()));
            let mut entries = Vec::new();
            for _ in 0..ENTRIES {
                entries.push(body.fields.len());
                render(group, optional, body);
            }
            body.groups.push(Written { count, entries });
        } else if optional || node.required {
            body.fields.push((node.tag, node.value.clone()));
        }
    }
}
/// Move the groups nested in an entry directly behind the field that opens it, so that the
/// entry's other required fields follow them.
fn nested_groups_first(listed: &mut [Node]) {
    for group in listed.iter_mut().filter_map(|node| node.group.as_mut()) {
        group[1..].sort_by_key(|node| node.group.is_none());
        nested_groups_first(group);
    }
}
fn header(kind: &str, sequence: u32) -> String {
    format!("35={kind}|34={sequence}|49=SPOT|56=CLIENT|52=20270101-01:02:03.000001|")
}
fn frame(body: &str) -> Vec<u8> {
    let body = body.replace('|', "\x01");
    let mut message = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
    let sum = message.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    message.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    message
}
fn message(kind: &str, fields: &[(u32, String)]) -> Vec<u8> {
    let mut body = header(kind, 2);
    for (tag, value) in fields {
        write!(body, "{tag}={value}|").unwrap();
    }
    frame(&body)
}
/// Byte offset of one field, counted from the start of the frame.
fn offset(frame: &[u8], fields: &[(u32, String)], index: usize) -> usize {
    let tail: usize = fields[index..]
        .iter()
        .map(|(tag, value)| tag.to_string().len() + value.len() + 2)
        .sum();
    frame.len() - "10=000|".len() - tail
}
/// The refusal names the field at fault and where it stands.
fn assert_refused(role: Role, kind: &str, fields: &[(u32, String)], at: usize, case: &str) {
    let frame = message(kind, fields);
    let expected = (Some(fields[at].0), offset(&frame, fields, at));
    match decode(role, &frame) {
        Err(Error::FixDecode { tag, offset, .. }) => {
            assert_eq!((tag, offset), expected, "{role:?} {kind} {case}");
        }
        other => panic!("{role:?} {kind} {case}: {other:?}"),
    }
}

#[test]
fn every_group_of_every_message_is_refused_when_its_count_is_wrong() {
    for role in ROLES {
        let mut reordered = layouts(role);
        for (_, layout) in &mut reordered {
            nested_groups_first(layout);
        }
        let mut checked = 0;
        for (kind, layout) in layouts(role).into_iter().chain(reordered) {
            for optional in [false, true] {
                let mut body = Body::default();
                render(&layout, optional, &mut body);
                decode(role, &message(&kind, &body.fields))
                    .unwrap_or_else(|error| panic!("{role:?} {kind}: {error}"));
                for group in &body.groups {
                    let mut fields = body.fields.clone();
                    // Too low: the first entry beyond the count is at fault.
                    for stated in 0..ENTRIES {
                        fields[group.count].1 = stated.to_string();
                        let at = group.entries[stated];
                        assert_refused(role, &kind, &fields, at, "count too low");
                    }
                    // Too high: the count is at fault.
                    for stated in [ENTRIES + 1, 1_000_000] {
                        fields[group.count].1 = stated.to_string();
                        assert_refused(role, &kind, &fields, group.count, "count too high");
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "{role:?} has groups");
    }
}

/// Neither the FIX page nor the dictionary lists `NoListTriggeringInstructions` before `ClOrdID`,
/// but a whole message in that order decodes. A wrong count in it is therefore named as such,
/// and not reported as a missing `ClOrdID`.
#[test]
fn a_wrong_count_is_named_when_required_fields_follow_the_nested_group() {
    let triggers = "25011=3|25012=0|25013=1|25011=1|25012=1|25013=2|";
    let status = |count: &str| {
        let order = format!("73=1|55=BTCUSDT|{count}{triggers}11=leg|429=4|431=3|");
        frame(&(header("N", 2) + &order))
    };
    let whole = decode(Role::OrderEntry, &status("25010=2|")).unwrap();
    let Some(Value::Group(entries)) =
        group(&whole, "NoOrders")[0].get("NoListTriggeringInstructions")
    else {
        panic!("the nested group");
    };
    assert_eq!(entries.len(), 2);
    for (count, spilled) in [
        ("25010=1|", "25011=1|"),
        ("25010=0|", "25011=3|"),
        ("", "25011=3|"),
    ] {
        let bytes = status(count);
        let Err(Error::FixDecode {
            tag,
            offset,
            reason,
        }) = decode(Role::OrderEntry, &bytes)
        else {
            panic!("{count}");
        };
        assert_eq!(
            (tag, reason),
            (Some(25011), "FIX group field outside its group"),
            "{count}"
        );
        assert!(
            bytes[offset..].starts_with(spilled.replace('|', "\x01").as_bytes()),
            "{count}"
        );
    }
}

/// Every field of a group, those of the groups nested in it included.
fn tags(group: &[Node], output: &mut Vec<(u32, String)>) {
    for node in group {
        output.push((node.tag, node.value.clone()));
        tags(node.group.as_deref().unwrap_or_default(), output);
    }
}

/// A field listed in a group and around it would let a wrong count pass unnoticed, and the
/// decoder would refuse it behind an entry although it belongs to the level around the group.
#[test]
fn no_group_shares_a_field_with_a_level_around_it() {
    fn check(kind: &str, level: &[Node]) {
        for group in level.iter().filter_map(|node| node.group.as_ref()) {
            let mut grouped = Vec::new();
            tags(group, &mut grouped);
            for (tag, _) in grouped {
                assert!(level.iter().all(|node| node.tag != tag), "{kind} {tag}");
            }
            check(kind, group);
        }
    }
    for role in ROLES {
        for (kind, layout) in layouts(role) {
            check(&kind, &layout);
        }
    }
}

#[test]
fn every_group_field_of_every_message_is_refused_at_message_level() {
    for role in ROLES {
        for (kind, layout) in layouts(role) {
            let mut grouped = Vec::new();
            for group in layout.iter().filter_map(|node| node.group.as_ref()) {
                tags(group, &mut grouped);
            }
            for (tag, value) in grouped {
                let mut body = Body::default();
                body.fields.push((tag, value));
                render(&layout, false, &mut body);
                if kind == ORDER_LIST && LISTED_IN_BOTH_PLACES.contains(&tag) {
                    let decoded = decode(role, &message(&kind, &body.fields)).unwrap();
                    assert_eq!(decoded.body.fields()[0].tag, tag);
                } else {
                    assert_refused(role, &kind, &body.fields, 0, "group field at message level");
                }
            }
        }
    }
}

fn group<'a>(message: &'a Message, name: &str) -> &'a [binance_client::spot::fix::Fields] {
    match message.field(name) {
        Some(Value::Group(entries)) => entries,
        other => panic!("{name}: {other:?}"),
    }
}

#[test]
fn a_snapshot_with_a_count_one_lower_than_its_levels_is_refused() {
    let levels = "269=0|270=100.1|271=2|269=1|270=100.2|271=3|";
    let snapshot = |count| {
        let body = header("W", 2) + &format!("262=depth|55=BTCUSDT|25044=77|268={count}|{levels}");
        frame(&body)
    };
    let whole = decode(Role::MarketData, &snapshot(2)).unwrap();
    assert_eq!(group(&whole, "NoMDEntries").len(), 2);
    let short = snapshot(1);
    let Err(Error::FixDecode {
        tag,
        offset,
        reason,
    }) = decode(Role::MarketData, &short)
    else {
        panic!("a level beyond the count");
    };
    assert_eq!(tag, Some(269));
    assert!(short[offset..].starts_with(b"269=1\x01"));
    assert_eq!(reason, "FIX group field outside its group");
}

#[test]
fn fields_the_message_does_not_list_are_kept_where_they_stand() {
    let body = |count| {
        header("W", 2)
            + &format!(
                "99998=before|60=20270101-01:02:03.000001|262=depth|55=BTCUSDT|268={count}|269=0|270=1|271=2|99999=first|269=1|270=3|271=4|99999=second|"
            )
    };
    let message = decode(Role::MarketData, &frame(&body(2))).unwrap();
    let unknown = |fields: &binance_client::spot::fix::Fields, tag| match fields
        .fields()
        .iter()
        .find(|field| field.tag == tag)
    {
        Some(field) => {
            assert_eq!(field.name, None);
            match &field.value {
                Value::Text(text) => text.as_str().to_owned(),
                other => panic!("{tag}: {other:?}"),
            }
        }
        None => panic!("{tag} is missing"),
    };
    assert_eq!(unknown(&message.body, 99998), "before");
    let levels = group(&message, "NoMDEntries");
    assert_eq!(unknown(&levels[0], 99999), "first");
    assert_eq!(unknown(&levels[1], 99999), "second");
    // The dictionary knows `TransactTime`, and lists it nowhere in a snapshot.
    assert!(matches!(
        message.field("TransactTime"),
        Some(Value::Timestamp(_))
    ));
    // Unknown fields do not hide a wrong count.
    assert!(decode(Role::MarketData, &frame(&body(1))).is_err());
}

#[test]
fn a_message_kind_without_a_dictionary_entry_keeps_its_fields() {
    let body = header("XNEW", 2) + "269=0|270=1|99999=later|";
    let message = decode(Role::MarketData, &frame(&body)).unwrap();
    let tags: Vec<_> = message.body.fields().iter().map(|f| f.tag).collect();
    assert_eq!(tags, [269, 270, 99999]);
}

#[test]
fn an_order_list_keeps_a_rejection_at_either_documented_level() {
    let order = "55=BTCUSDT|37=52|11=leg|";
    let rejection = "103=99|25016=-2010|58=refused|";
    let status = |body: String| decode(Role::OrderEntry, &frame(&(header("N", 2) + &body)));
    let list = status(format!("{rejection}73=1|{order}429=2|431=7|")).unwrap();
    let leg = status(format!("73=1|{order}{rejection}429=2|431=7|")).unwrap();
    for (holder, other) in [
        (&list.body, &group(&list, "NoOrders")[0]),
        (&group(&leg, "NoOrders")[0], &leg.body),
    ] {
        assert_eq!(holder.get("ErrorCode"), Some(&Value::Integer(-2010)));
        for name in ["OrdRejReason", "ErrorCode", "Text"] {
            assert!(holder.get(name).is_some(), "{name}");
            assert!(other.get(name).is_none(), "{name}");
        }
    }
}

/// The [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#liststatus) writes its
/// `ListStatus` orders as `55`, `37`, `11`; the dictionary lists `11` first.
#[test]
fn messages_in_the_field_order_of_the_fix_page_decode() {
    let order_list = "60=20240607-02:19:07.836000|66=25|73=2|55=BTCUSDT|37=52|11=w1717726747805308656|55=BTCUSDT|37=53|11=p1717726747805308656|25010=1|25011=3|25012=0|25013=1|429=4|431=3|1385=2|25014=1717726747805308656|25015=1717726747805308656|";
    let limits = "6136=1718343762723730315|25003=3|25004=2|25005=1|25006=1000|25007=10|25008=s|25004=1|25005=0|25006=200|25007=10|25008=s|25004=1|25005=0|25006=200000|25007=1|25008=d|";
    let instruments = "320=BTCUSDT_INFO|146=1|55=BTCUSDT|15=USDT|562=0.00001000|1140=9000.00000000|25039=0.00001000|25040=0.00000001|25041=76.79001236|25042=0.00000001|969=0.01000000|";
    let trades = "262=TRADE_3|268=2|279=0|269=2|270=10.00000|271=0.01000|55=BNBBUSD|1003=0|60=20241019-05:40:11.464000|279=0|269=2|270=10.00000|271=0.01000|1003=1|60=20241019-05:40:11.464000|";
    for (role, kind, body, name, entries) in [
        (Role::OrderEntry, "N", order_list, "NoOrders", 2),
        (Role::DropCopy, "N", order_list, "NoOrders", 2),
        (Role::OrderEntry, "XLR", limits, "NoLimitIndicators", 3),
        (Role::MarketData, "y", instruments, "NoRelatedSym", 1),
        (Role::MarketData, "X", trades, "NoMDEntries", 2),
    ] {
        let message = decode(role, &frame(&(header(kind, 2) + body)))
            .unwrap_or_else(|error| panic!("{role:?} {kind}: {error}"));
        assert_eq!(group(&message, name).len(), entries, "{kind}");
    }
    let status = decode(Role::OrderEntry, &frame(&(header("N", 2) + order_list))).unwrap();
    let orders = group(&status, "NoOrders");
    for (order, id) in orders
        .iter()
        .zip(["w1717726747805308656", "p1717726747805308656"])
    {
        assert_eq!(
            order.get("ClOrdID"),
            Some(&Value::ClientId(ClientId::new(id).unwrap()))
        );
    }
    assert!(orders[0].get("NoListTriggeringInstructions").is_none());
    assert!(orders[1].get("NoListTriggeringInstructions").is_some());
}

/// Entry boundaries are only known when every entry has the field the first one opens with.
#[test]
fn an_entry_that_opens_with_an_optional_or_unknown_field_is_refused() {
    for opening in ["37=52|", "99999=later|"] {
        let orders = format!("73=1|{opening}55=BTCUSDT|11=leg|429=4|431=3|");
        assert!(matches!(
            decode(Role::OrderEntry, &frame(&(header("N", 2) + &orders))),
            Err(Error::FixDecode { tag: Some(73), .. })
        ));
    }
}

#[test]
fn two_separators_with_no_field_between_them_are_refused() {
    let bytes = frame(&(header("W", 2) + "262=depth|55=BTCUSDT||268=0|"));
    let Err(Error::FixDecode { offset, .. }) = decode(Role::MarketData, &bytes) else {
        panic!("two separators with no field between them");
    };
    assert!(bytes[offset..].starts_with(b"\x01268=0"));
}

/// The FIX page does not rule out a tag without a value, so an empty text is evidence to keep.
#[test]
fn a_text_field_without_a_value_decodes_as_empty_text() {
    let body = header("N", 2) + "73=1|55=BTCUSDT|37=52|11=leg|429=2|431=7|58=|";
    let message = decode(Role::OrderEntry, &frame(&body)).unwrap();
    assert!(matches!(message.field("Text"), Some(Value::Text(text)) if text.as_str().is_empty()));
}

struct FixedSigner;
impl Signer for FixedSigner {
    fn sign(&self, _: &[u8]) -> Result<String, Error> {
        Ok("synthetic-signature".into())
    }
}
async fn read(role: Role, stream: &mut TcpStream) -> Message {
    let mut bytes = vec![];
    while !(bytes.len() >= 7
        && bytes[bytes.len() - 7..].starts_with(b"10=")
        && bytes.last() == Some(&1))
    {
        bytes.push(stream.read_u8().await.unwrap());
    }
    decode(role, &bytes).unwrap()
}
/// Accept the Logon, then answer one request with a whole record, one whose count is one
/// too low, and another whole one.
async fn miscounting_venue(listener: TcpListener, role: Role, kind: &str, fields: [String; 2]) {
    let (mut stream, _) = listener.accept().await.unwrap();
    assert_eq!(read(role, &mut stream).await.kind.as_str(), "A");
    let logon = header("A", 1) + "98=0|108=5|25037=synthetic-server|";
    stream.write_all(&frame(&logon)).await.unwrap();
    read(role, &mut stream).await;
    let [whole, short] = fields;
    // One write, because the client closes the connection at the second record.
    let records = [(2, &whole), (3, &short), (4, &whole)]
        .map(|(sequence, fields)| frame(&(header(kind, sequence) + fields)))
        .concat();
    stream.write_all(&records).await.unwrap();
    // Hold the connection until the client ends it: the refusal is what retires it.
    let _ = stream.read_to_end(&mut Vec::new()).await;
}
fn request(role: Role) -> Request {
    if role == Role::MarketData {
        return Request::builder(role, RequestKind::Instruments)
            .field("InstrumentReqID", Value::Id(WireId::new("first").unwrap()))
            .unwrap()
            .field("InstrumentListRequestType", Value::Code("0".into()))
            .unwrap()
            .field("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap()
            .build()
            .unwrap();
    }
    Request::builder(role, RequestKind::Limits)
        .field("ReqID", Value::Id(WireId::new("first").unwrap()))
        .unwrap()
        .build()
        .unwrap()
}

#[tokio::test]
async fn a_session_reports_the_record_it_lost_to_a_wrong_count_and_retires() {
    let report = "11=leg|37=1|38=1|40=2|54=1|44=1|55=BTCUSDT|150=F|14=1|32=1|39=2|136=COUNT|137=0.1|138=BNB|139=4|137=0.2|138=USDT|139=4|";
    let orders = "73=COUNT|55=BTCUSDT|37=52|11=one|55=BTCUSDT|37=53|11=two|429=4|431=3|";
    let snapshot = "262=depth|55=BTCUSDT|268=COUNT|269=0|270=1|271=1|269=1|270=2|271=1|";
    for (role, kind, body, spilled) in [
        (Role::OrderEntry, "8", report, 137),
        (Role::OrderEntry, "N", orders, 55),
        (Role::DropCopy, "8", report, 137),
        (Role::MarketData, "W", snapshot, 269),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("tcp://{}", listener.local_addr().unwrap());
        let fields = ["2", "1"].map(|count| body.replace("COUNT", count));
        let venue = tokio::spawn(miscounting_venue(listener, role, kind, fields));
        let config = Config::new(
            role,
            CompId::new("CLIENT").unwrap(),
            Credentials::external_ed25519("synthetic-key", Arc::new(FixedSigner)).unwrap(),
            AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
        )
        .unwrap()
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
        assert!(matches!(next().await, Some(Event::Established { .. })));
        let sent = session
            .send(RequestId::new("first").unwrap(), request(role))
            .await
            .unwrap();
        assert_eq!(sent.outcome, Outcome::ReadFailed);

        // The record before the wrong count is delivered, the wrong one is named as lost,
        // and nothing after it is read.
        let Some(Event::Message { message, .. }) = next().await else {
            panic!("{role:?} {kind}: the whole record");
        };
        assert_eq!((message.kind.as_str(), message.header.sequence), (kind, 2));
        let Some(Event::Gap {
            generation,
            error,
            attempts,
        }) = next().await
        else {
            panic!("{role:?} {kind}: the lost record");
        };
        assert_eq!(generation, session.generation());
        assert!(
            matches!(
                error,
                Error::FixDecode { tag, offset, reason: "FIX group field outside its group" }
                    if tag == Some(spilled) && offset > 0
            ),
            "{role:?} {kind}: {error:?}"
        );
        assert_eq!(attempts, [sent]);
        assert!(matches!(next().await, Some(Event::Retired(g)) if g == generation));
        assert!(next().await.is_none());
        owner.await.unwrap().unwrap();
        venue.await.unwrap();
    }
}
