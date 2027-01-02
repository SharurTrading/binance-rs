// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::{
    Fields, Header, Role, Value,
    codec::{
        Dictionary, MISSING, Rules, dictionary, missing_required, native_tag, validate_value,
        wire_value,
    },
    order_fields, order_lists,
};
use crate::{Decimal, Error, core::zeroized::written};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};
use zeroize::Zeroizing;

/// Documented client application messages. Authentication/control traffic is
/// owned by the session driver, so callers cannot inject a second Logon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestKind {
    /// Place one native Spot order.
    NewOrderSingle,
    /// Place OCO/OTO/OTOCO/OPO/OPOCO with caller-owned leg/list IDs. The orders follow the
    /// sequence the venue documents: the working order first, and the order below before
    /// the order above. The pending orders of an OPO or OPOCO state no quantity, because
    /// it comes from the fill of the working order.
    NewOrderList,
    /// Cancel an order/list by native identity.
    CancelOrder,
    /// Cancel and place; both legs have independent outcomes.
    CancelReplace,
    /// Cancel every account order on a symbol.
    CancelAll,
    /// Reduce order quantity, preserving priority when the venue permits.
    AmendKeepPriority,
    /// Query current native quotas.
    Limits,
    /// Query native instrument metadata and filters.
    Instruments,
    /// Subscribe/unsubscribe native market data.
    MarketData,
}
impl RequestKind {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::NewOrderSingle => "D",
            Self::NewOrderList => "E",
            Self::CancelOrder => "F",
            Self::CancelReplace => "XCN",
            Self::CancelAll => "q",
            Self::AmendKeepPriority => "XAK",
            Self::Limits => "XLQ",
            Self::Instruments => "x",
            Self::MarketData => "V",
        }
    }
    pub(super) fn mutation(self) -> bool {
        matches!(
            self,
            Self::NewOrderSingle
                | Self::NewOrderList
                | Self::CancelOrder
                | Self::CancelReplace
                | Self::CancelAll
                | Self::AmendKeepPriority
        )
    }
}
/// Validated provider request. No method assigns or changes a caller order ID.
#[derive(Clone, Debug)]
pub struct Request {
    pub(super) kind: RequestKind,
    pub(super) fields: Fields,
}
/// Native dictionary builder. More than two optional settings remain explicit;
/// financial fields must use their typed Decimal variants.
#[derive(Clone, Debug)]
#[must_use = "build and validate the request before dispatch"]
pub struct RequestBuilder {
    kind: RequestKind,
    fields: Fields,
}
impl Request {
    /// Start a builder for the intended native session role.
    pub fn builder(role: Role, kind: RequestKind) -> RequestBuilder {
        RequestBuilder {
            kind,
            fields: Fields::new(role),
        }
    }
    /// Native message kind.
    #[must_use]
    pub fn kind(&self) -> RequestKind {
        self.kind
    }
    /// Borrow the exact validated fields.
    #[must_use]
    pub fn fields(&self) -> &Fields {
        &self.fields
    }
    /// Encode one checksum/body-length-correct FIX frame using a caller-supplied
    /// header. Authentication and send-time authority belong to the session driver.
    /// The returned bytes are redacted by ownership discipline and zeroized on drop.
    ///
    /// # Errors
    /// Refuses invalid header identities/timestamps or unrepresentable wire values.
    pub fn encode(&self, header: &Header) -> Result<Zeroizing<Vec<u8>>, Error> {
        encode(
            self.fields.role,
            self.kind.code(),
            &self.fields,
            header,
            None,
        )
    }
    /// Number of native order placements charged by this request.
    ///
    /// # Errors
    /// Refuses an invalid list group.
    pub fn order_count(&self) -> Result<u64, Error> {
        match self.kind {
            RequestKind::NewOrderSingle | RequestKind::CancelReplace => Ok(1),
            RequestKind::NewOrderList => match self.fields.get("NoOrders") {
                Some(Value::Group(entries)) => {
                    u64::try_from(entries.len()).map_err(|_| Error::Validation("FIX list count"))
                }
                _ => Err(Error::Validation("FIX list orders")),
            },
            RequestKind::CancelOrder
            | RequestKind::CancelAll
            | RequestKind::AmendKeepPriority
            | RequestKind::Limits
            | RequestKind::Instruments
            | RequestKind::MarketData => Ok(0),
        }
    }
    /// Whether the venue cancels for this request even when the order limit refuses its new
    /// order: `OrderRateLimitExceededMode <25038>` is `2`, `CANCEL_ONLY`.
    /// <https://developers.binance.com/en/docs/products/spot/fix-api>
    pub(super) fn cancels_past_order_limit(&self) -> bool {
        self.kind == RequestKind::CancelReplace
            && self.fields.get("OrderRateLimitExceededMode") == Some(&Value::Code("2".into()))
    }
    /// Caller identities by native field path, retained for outcome attribution.
    #[must_use]
    pub fn identities(&self) -> BTreeMap<String, String> {
        identities(&self.fields)
    }
}
impl RequestBuilder {
    /// Set a native field without normalizing assets, quantities or identities.
    ///
    /// # Errors
    /// Refuses unknown names, duplicate fields and wrong wire value types.
    pub fn field(mut self, name: &str, value: Value) -> Result<Self, Error> {
        self.fields = self.fields.with(name, value)?;
        Ok(self)
    }
    /// Validate required/conditional wire behavior before network admission.
    /// Price and trigger price retain their exact sign; the venue's symbol filters
    /// decide admissibility. Quantity, quote spend and iceberg size remain positive.
    ///
    /// # Errors
    /// Refuses role mismatch, missing caller identities, contradictory quantities,
    /// unsupported enum values, malformed list/trigger relationships, fields that the type
    /// of the order does not have, order lists whose orders or sides the venue does not
    /// document, a `MarketDepth` outside 1 to 7,500, and invalid money.
    ///
    /// When the message, the type of the order or another of its fields needs a field that is
    /// missing, the refusal is an [`Error::FixField`] with the tag of that field. Where any of
    /// several fields would do, none of them is the missing one, and the refusal stays an
    /// [`Error::Validation`]: `OrderQty (38)` or `CashOrderQty (152)` of a market order,
    /// `TriggerPrice (1102)` or `TriggerTrailingDeltaBips (25009)`, and the IDs that name the
    /// order or list to cancel, replace or amend. Every other type of order needs `OrderQty`,
    /// which is the missing field also when `CashOrderQty` stands in its place. Only the
    /// pending orders of an OPO or OPOCO state no quantity.
    pub fn build(self) -> Result<Request, Error> {
        if self.kind.mutation() && self.fields.role != Role::OrderEntry {
            return Err(Error::Validation("FIX execution requires order entry role"));
        }
        if matches!(
            self.kind,
            RequestKind::Instruments | RequestKind::MarketData
        ) && self.fields.role != Role::MarketData
        {
            return Err(Error::Validation("FIX market role required"));
        }
        let dict = dictionary(self.fields.role)?;
        let rules = dict
            .messages
            .get(self.kind.code())
            .ok_or(Error::Validation("FIX request unavailable for role"))?;
        validate_fields(dict, rules, &self.fields)?;
        validate_contract(self.kind, &self.fields)?;
        let ids = identities(&self.fields);
        let unique: BTreeSet<_> = ids.values().collect();
        if unique.len() != ids.len() {
            return Err(Error::Validation(
                "FIX list/leg identities must be distinct",
            ));
        }
        Ok(Request {
            kind: self.kind,
            fields: self.fields,
        })
    }
}
pub(super) fn validate_fields(
    dict: &Dictionary,
    rules: &Rules,
    fields: &Fields,
) -> Result<(), Error> {
    if let Some(tag) = missing_required(rules, fields) {
        return Err(Error::FixField {
            tag,
            reason: MISSING,
        });
    }
    for field in &fields.values {
        let name = field
            .name
            .as_deref()
            .ok_or(Error::Validation("unknown outbound FIX tag"))?;
        let rule = rules
            .entries
            .iter()
            .find(|r| r.name == name)
            .ok_or(Error::Validation("field does not belong to FIX request"))?;
        let meta = dict
            .fields
            .get(name)
            .ok_or(Error::Configuration("FIX field definition"))?;
        validate_value(meta, &field.value, true)?;
        if let Value::Group(entries) = &field.value {
            let children = rule
                .group
                .as_ref()
                .ok_or(Error::Validation("unexpected FIX group"))?;
            for entry in entries {
                validate_fields(dict, children, entry)?;
            }
        }
    }
    Ok(())
}
pub(super) fn code<'a>(fields: &'a Fields, name: &str) -> Option<&'a str> {
    match fields.get(name) {
        Some(Value::Code(c)) => Some(c),
        _ => None,
    }
}
fn positive(fields: &Fields, name: &str) -> Result<(), Error> {
    match fields.get(name) {
        Some(Value::Price(v) | Value::Quantity(v) | Value::Amount(v) | Value::Decimal(v))
            if *v > Decimal::ZERO =>
        {
            Ok(())
        }
        _ => Err(Error::Validation("FIX positive financial field required")),
    }
}
pub(super) fn require(fields: &Fields, names: &[&str]) -> Result<(), Error> {
    require_for(fields, names, "missing conditional FIX field")
}
/// Name the first of these fields that is missing, and say in `reason` what needs it.
fn require_for(fields: &Fields, names: &[&str], reason: &'static str) -> Result<(), Error> {
    match names.iter().find(|n| fields.get(n).is_none()) {
        Some(name) => Err(Error::FixField {
            tag: native_tag(fields.role, name)?,
            reason,
        }),
        None => Ok(()),
    }
}
pub(super) fn order(fields: &Fields) -> Result<(), Error> {
    // "Required fields based on Binance OrderType" asks `OrderQty (38)` of every type, and
    // lets only `MARKET` state `CashOrderQty (152)` in its place:
    // https://developers.binance.com/en/docs/products/spot/fix-api
    if code(fields, "OrdType") != Some("1") {
        require_for(fields, &["OrderQty"], "FIX order type needs OrderQty")?;
    }
    let quote = fields.get("CashOrderQty").is_some();
    if fields.get("OrderQty").is_some() == quote {
        return Err(Error::Validation(
            "FIX base quantity xor quote spend required",
        ));
    }
    positive(fields, if quote { "CashOrderQty" } else { "OrderQty" })?;
    order_terms(fields)
}
/// Everything an order has to satisfy besides stating its quantity.
pub(super) fn order_terms(fields: &Fields) -> Result<(), Error> {
    if fields.get("MaxFloor").is_some() {
        positive(fields, "MaxFloor")?;
    }
    // A quote notional limit caps what a BUY order may spend. The venue refuses it
    // beside a quote spend, on a post-only order, and with smart order routing.
    if fields.get("QuoteNotionalLimit").is_some() {
        positive(fields, "QuoteNotionalLimit")?;
        if code(fields, "Side") != Some("1")
            || fields.get("CashOrderQty").is_some()
            || code(fields, "ExecInst") == Some("6")
            || matches!(fields.get("SOR"), Some(Value::Boolean(true)))
        {
            return Err(Error::Validation("FIX quote notional limit combination"));
        }
    }
    peg(fields)?;
    match code(fields, "OrdType") {
        Some("1") => (),
        Some("2") => {
            require(fields, &["Price"])?;
            if !limit_maker(fields) {
                require(fields, &["TimeInForce"])?;
            }
        }
        Some("3" | "4") => {
            trigger(fields)?;
            if code(fields, "OrdType") == Some("4") {
                require(fields, &["Price", "TimeInForce"])?;
            }
        }
        Some("P") => {
            require(fields, &["PegPriceType", "PegMoveType"])?;
            // The peg replaces only the price. The FIX page requires the rest of a limit
            // order, or of a stop-limit order, which only its trigger fields tell apart:
            // https://developers.binance.com/en/docs/products/spot/fix-api
            if triggered(fields) {
                trigger(fields)?;
            }
            if !limit_maker(fields) {
                require(fields, &["TimeInForce"])?;
            }
        }
        _ => return Err(Error::Validation("unsupported FIX order type")),
    }
    order_fields::validate(fields)?;
    if let Some(Value::Integer(v)) = fields.get("TriggerTrailingDeltaBips")
        && *v <= 0
    {
        return Err(Error::Validation("FIX trailing delta must be positive"));
    }
    if let Some(Value::Integer(v)) = fields.get("TargetStrategy")
        && *v < 1_000_000
    {
        return Err(Error::Validation("FIX target strategy minimum"));
    }
    Ok(())
}
/// Whether this is the order other APIs call `LIMIT_MAKER`: a limit order with
/// `ExecInst (18)` `6`, at its own price or pegged. A trigger makes a pegged order a
/// stop-limit order.
pub(super) fn limit_maker(fields: &Fields) -> bool {
    let limit = match code(fields, "OrdType") {
        Some("2") => true,
        Some("P") => !triggered(fields),
        _ => false,
    };
    limit && code(fields, "ExecInst") == Some("6")
}
// Any one of these fields says that the order waits for a trigger, complete or not.
pub(super) fn triggered(fields: &Fields) -> bool {
    [
        "TriggerType",
        "TriggerAction",
        "TriggerPrice",
        "TriggerPriceType",
        "TriggerPriceDirection",
        "TriggerTrailingDeltaBips",
    ]
    .iter()
    .any(|name| fields.get(name).is_some())
}
fn trigger(fields: &Fields) -> Result<(), Error> {
    if fields.get("TriggerPrice").is_none() && fields.get("TriggerTrailingDeltaBips").is_none() {
        return Err(Error::Validation(
            "FIX trigger price or trailing delta required",
        ));
    }
    require(
        fields,
        &["TriggerType", "TriggerAction", "TriggerPriceType"],
    )?;
    if code(fields, "TriggerType") != Some("4")
        || code(fields, "TriggerAction") != Some("1")
        || code(fields, "TriggerPriceType") != Some("2")
    {
        return Err(Error::Validation("FIX trigger constants required"));
    }
    if fields.get("TriggerPrice").is_some() {
        require(fields, &["TriggerPriceDirection"])?;
    }
    Ok(())
}
// The pegged orders page rules these out for every API, and gives `OrdType (40)` `P` as the
// FIX form of a pegged order. A pegged order with a trigger is a stop-limit order, which
// takes either peg and any time in force:
// https://developers.binance.com/en/docs/products/spot/faqs/pegged_orders
// The offset fields go together and count from the peg, as on the other transports:
// https://developers.binance.com/en/docs/products/spot/fix-api
fn peg(fields: &Fields) -> Result<(), Error> {
    let pair = ["PegOffsetValue", "PegOffsetType"];
    if pair.iter().any(|name| fields.get(name).is_some()) {
        require_for(fields, &pair, "FIX peg offset pair")?;
        require_for(
            fields,
            &["PegPriceType"],
            "FIX peg offset needs PegPriceType",
        )?;
    }
    // On `OrdType` `P` the caller requires the price type, whatever other fields there are.
    if fields.get("PegMoveType").is_some() && code(fields, "OrdType") != Some("P") {
        require_for(
            fields,
            &["PegPriceType"],
            "FIX PegMoveType needs PegPriceType",
        )?;
    }
    let Some(peg) = code(fields, "PegPriceType") else {
        return Ok(());
    };
    if matches!(fields.get("SOR"), Some(Value::Boolean(true))) {
        return Err(Error::Validation("FIX SOR does not support pegged orders"));
    }
    if matches!(code(fields, "OrdType"), Some("1" | "3")) {
        return Err(Error::Validation(
            "FIX market and stop orders cannot be pegged",
        ));
    }
    if code(fields, "OrdType") != Some("P") {
        return Err(Error::Validation(
            "FIX PegPriceType needs the pegged order type",
        ));
    }
    let primary = peg == "5";
    if limit_maker(fields) {
        return if primary {
            Ok(())
        } else {
            Err(Error::Validation(
                "FIX post-only order allows only PRIMARY_PEG",
            ))
        };
    }
    // A missing time in force is a missing field of the order, whatever the price.
    if primary && !triggered(fields) && code(fields, "TimeInForce").is_some_and(|v| v != "1") {
        return Err(Error::Validation(
            "FIX PRIMARY_PEG on a limit order requires GTC",
        ));
    }
    Ok(())
}
fn validate_contract(kind: RequestKind, f: &Fields) -> Result<(), Error> {
    match kind {
        RequestKind::NewOrderSingle => order(f)?,
        RequestKind::CancelReplace => {
            order(f)?;
            // Optional on the page, but the reports that answer over FIX name a request only by
            // its ids. Without this one the report of the cancel could not be given back to it:
            // https://developers.binance.com/en/docs/products/spot/fix-api#ordercancelrequestandnewordersingle
            require(f, &["CancelClOrdID"])?;
            if f.get("OrderID").is_none() && f.get("OrigClOrdID").is_none() {
                return Err(Error::Validation(
                    "FIX cancel/replace original identity required",
                ));
            }
        }
        RequestKind::CancelOrder => {
            if ["OrderID", "OrigClOrdID", "ListID", "OrigClListID"]
                .iter()
                .all(|n| f.get(n).is_none())
            {
                return Err(Error::Validation("FIX cancel original identity required"));
            }
        }
        RequestKind::AmendKeepPriority => {
            positive(f, "OrderQty")?;
            if f.get("OrderID").is_none() && f.get("OrigClOrdID").is_none() {
                return Err(Error::Validation("FIX amend original identity required"));
            }
        }
        RequestKind::NewOrderList => order_lists::validate(f)?,
        RequestKind::MarketData => {
            // `1` is the book ticker, `2` to `7500` the levels of the first diff-depth
            // snapshot. No other value is documented, nor what one would do:
            // https://developers.binance.com/en/docs/products/spot/fix-api#marketdatarequest
            if let Some(Value::Integer(depth)) = f.get("MarketDepth")
                && !(1..=7500).contains(depth)
            {
                return Err(Error::Validation("FIX market depth"));
            }
            if code(f, "SubscriptionRequestType") == Some("1") {
                require(f, &["NoRelatedSym", "NoMDEntryTypes"])?;
            }
            for name in ["NoRelatedSym", "NoMDEntryTypes"] {
                if let Some(Value::Group(entries)) = f.get(name)
                    && entries.is_empty()
                {
                    return Err(Error::Validation("empty FIX market group"));
                }
            }
        }
        RequestKind::Instruments => {
            // `0` asks for a single instrument, which `Symbol (55)` has to name:
            // https://developers.binance.com/en/docs/products/spot/fix-api#instrumentlistrequest
            if code(f, "InstrumentListRequestType") == Some("0") {
                require(f, &["Symbol"])?;
            }
        }
        RequestKind::CancelAll | RequestKind::Limits => (),
    }
    Ok(())
}
pub(super) fn identities(fields: &Fields) -> BTreeMap<String, String> {
    fn visit(fields: &Fields, prefix: &str, out: &mut BTreeMap<String, String>) {
        for field in &fields.values {
            let Some(name) = &field.name else {
                continue;
            };
            let path = format!("{prefix}{name}");
            if matches!(
                name.as_str(),
                "ClOrdID" | "CancelClOrdID" | "ClListID" | "MDReqID" | "ReqID" | "InstrumentReqID"
            ) && let Ok(text) = wire_value(&field.value)
            {
                out.insert(path.clone(), text);
            }
            if let Value::Group(entries) = &field.value {
                for (i, e) in entries.iter().enumerate() {
                    visit(e, &format!("{path}[{i}]."), out);
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(fields, "", &mut out);
    out
}
fn fields_wire(
    dict: &Dictionary,
    rules: &Rules,
    fields: &Fields,
    output: &mut dyn Write,
) -> Result<(), Error> {
    for rule in &rules.entries {
        let Some(value) = fields.get(&rule.name) else {
            continue;
        };
        let tag = dict
            .fields
            .get(&rule.name)
            .and_then(|m| m.attr("number"))
            .ok_or(Error::Configuration("FIX field tag"))?;
        let text = Zeroizing::new(wire_value(value)?);
        for part in [tag, "=", &text, "\x01"] {
            put(output, part.as_bytes())?;
        }
        if let Value::Group(entries) = value {
            let nested = rule
                .group
                .as_ref()
                .ok_or(Error::Configuration("FIX compiled group rule"))?;
            for e in entries {
                fields_wire(dict, nested, e, output)?;
            }
        }
    }
    Ok(())
}
pub(super) fn encode(
    role: Role,
    kind: &str,
    fields: &Fields,
    header: &Header,
    recv_window: Option<Decimal>,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let sender = header.sender.as_ref().ok_or(Error::FixField {
        tag: 49,
        reason: "outbound FIX sender required",
    })?;
    let target = header.target.as_ref().ok_or(Error::FixField {
        tag: 56,
        reason: "outbound FIX target required",
    })?;
    if target.as_str() != "SPOT" {
        return Err(Error::Validation("FIX target must be SPOT"));
    }
    let dict = dictionary(role)?;
    let rules = dict
        .messages
        .get(kind)
        .ok_or(Error::Validation("unsupported outbound FIX message"))?;
    validate_fields(dict, rules, fields)?;
    let start = format!(
        "35={kind}\x0134={}\x0149={}\x0152={}\x0156={}\x01",
        header.sequence,
        sender.as_str(),
        header.sending_time.wire()?,
        target.as_str()
    );
    let window = recv_window.map_or_else(String::new, |window| format!("25000={window}\x01"));
    // A Logon holds the API key and its signature, so each buffer is allocated at its full size:
    // one that grew would leave a copy of them behind.
    let body = written(0, |output| {
        put(output, start.as_bytes())?;
        put(output, window.as_bytes())?;
        fields_wire(dict, rules, fields, output)
    })?;
    let prefix = format!("8=FIX.4.4\x019={}\x01", body.len());
    let sum = |bytes: &[u8]| bytes.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    let checksum = sum(prefix.as_bytes()).wrapping_add(sum(&body));
    let trailer = format!("10={checksum:03}\x01");
    written(0, |output| {
        [prefix.as_bytes(), &body, trailer.as_bytes()]
            .into_iter()
            .try_for_each(|part| put(output, part))
    })
}
/// Write one part of a message.
pub(super) fn put(output: &mut dyn Write, bytes: &[u8]) -> Result<(), Error> {
    output
        .write_all(bytes)
        .map_err(|_| Error::Validation("FIX message encoding"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "synthetic Logon values")]
mod tests {
    use super::*;
    use crate::{
        SensitiveString,
        core::zeroized::assert_zeroized_on_drop,
        core_trading::spot::fix::{CompId, Message, Timestamp, binary, decode, decode_sbe},
    };

    /// Growing would free a buffer with the API key and the signature still in it.
    #[test]
    fn a_logon_is_written_without_moving() {
        let (key, signature) = ("k".repeat(64), "s".repeat(88));
        let logon = |text: bool| {
            let mut fields = Fields::new(Role::OrderEntry)
                .with("EncryptMethod", Value::Code("0".into()))
                .and_then(|fields| fields.with("HeartBtInt", Value::Integer(30)))
                .and_then(|fields| {
                    fields.with("RawData", Value::Text(SensitiveString::new(&*signature)))
                })
                .and_then(|fields| fields.with("ResetSeqNumFlag", Value::Boolean(true)))
                .and_then(|fields| {
                    fields.with("Username", Value::Text(SensitiveString::new(&*key)))
                })
                .and_then(|fields| fields.with("MessageHandling", Value::Code("2".into())))
                .unwrap();
            if text {
                fields = fields.with("RawDataLength", Value::Unsigned(88)).unwrap();
            }
            fields
        };
        let header = Header::request(
            CompId::new("CLIENT").unwrap(),
            1,
            Timestamp::from_micros(1_790_471_000_123_456).unwrap(),
        )
        .unwrap();
        let window = Some(Decimal::from(5_000));
        let text = encode(Role::OrderEntry, "A", &logon(true), &header, window).unwrap();
        let native = binary::encode("A", &logon(false), &header, &[], window).unwrap();
        let check = |bytes: &Zeroizing<Vec<u8>>, message: Message| {
            assert_zeroized_on_drop(bytes);
            assert_eq!(bytes.capacity(), bytes.len());
            for (name, sent) in [("Username", &key), ("RawData", &signature)] {
                let sent = Value::Text(SensitiveString::new(sent.as_str()));
                assert_eq!(message.field(name), Some(&sent));
            }
        };
        check(&text, decode(Role::OrderEntry, &text).unwrap());
        check(&native, decode_sbe(Role::OrderEntry, &native).unwrap());
    }
}
