// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Provider-native FIX framing, groups, decimals, identity and session contracts.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "synthetic protocol assertions"
)]
use binance_client::{
    Decimal,
    spot::fix::{Role, Value, decode},
};

fn frame(body: &str) -> Vec<u8> {
    let body = body.replace('|', "\x01");
    let mut message = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
    let sum = message.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    message.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    message
}
#[test]
fn execution_report_keeps_decimal_quantities_and_fee_asset() {
    let bytes = frame(
        "35=8|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|11=owned_1|37=123|38=0.125|40=2|54=1|44=123.00000001|55=BTCUSDT|150=F|14=0.125|32=0.125|39=2|136=1|137=0.0000123|138=BNB|139=4|",
    );
    let m = decode(Role::OrderEntry, &bytes).unwrap();
    assert_eq!(m.header.sequence, 2);
    assert!(
        matches!(m.field("CumQty"),Some(Value::Quantity(v)) if *v == "0.125".parse::<Decimal>().unwrap())
    );
    let Some(Value::Group(fees)) = m.field("NoMiscFees") else {
        panic!("fees")
    };
    assert!(matches!(fees[0].field("MiscFeeCurr"),Some(Value::Asset(a)) if a.as_str()=="BNB"));
    assert!(
        matches!(fees[0].field("MiscFeeAmt"),Some(Value::Amount(v)) if *v=="0.0000123".parse::<Decimal>().unwrap())
    );
    let mut corrupt = bytes.clone();
    corrupt[30] ^= 1;
    assert!(decode(Role::OrderEntry, &corrupt).is_err());
    for n in 0..bytes.len() {
        assert!(decode(Role::OrderEntry, &bytes[..n]).is_err());
    }
}
/// A venue error code is never overruled by an accept-shaped status pair, and an
/// undocumented code is never read as either acceptance or a documented rejection.
#[test]
fn a_venue_error_code_is_never_overruled_by_an_accept_shaped_status() {
    use binance_client::Outcome;
    // ExecutionReport tag 150 carries ExecType, tag 39 carries OrdStatus.
    let report = |tail: &str| {
        let bytes = frame(&format!(
            "35=8|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|11=owned_1|55=BTCUSDT|40=2|54=1|44=0.125|60=20260927-01:02:03.123456|{tail}"
        ));
        decode(Role::OrderEntry, &bytes).unwrap()
    };
    let accepted_pair = "150=0|14=0.125|32=0.125|39=0|";
    // A definitive documented code stays a rejection whatever the status pair says.
    for code in ["-2011", "-2015", "-1100"] {
        let message = report(&format!("{accepted_pair}25016={code}|"));
        assert_eq!(
            message.outcome(),
            Outcome::Rejected,
            "{code} must not read as acceptance"
        );
        assert_eq!(
            message.field("ErrorCode"),
            Some(&Value::Integer(code.parse().unwrap()))
        );
    }
    // An undocumented or execution-unknown code is not promoted to a rejection.
    for code in ["-1007", "-999999", "7000"] {
        assert_eq!(
            report(&format!("{accepted_pair}25016={code}|")).outcome(),
            Outcome::Unknown,
            "{code}"
        );
    }
    // Without an error code the status pair is the only evidence.
    assert_eq!(report(accepted_pair).outcome(), Outcome::Accepted);
    assert_eq!(
        report("150=F|14=0.125|32=0.125|39=2|").outcome(),
        Outcome::Accepted
    );
    assert_eq!(report("150=8|14=0|32=0|39=8|").outcome(), Outcome::Rejected);
    // A non-ExecutionReport kind carries no execution evidence at all.
    let heartbeat = frame("35=0|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|112=probe|");
    assert_eq!(
        decode(Role::OrderEntry, &heartbeat).unwrap().outcome(),
        Outcome::Unknown
    );
}

#[test]
fn missing_required_and_malformed_money_never_become_defaults() {
    for suffix in ["150=0|14=bad|32=0|39=0|", "150=0|32=0|39=0|"] {
        let bytes = frame(&format!(
            "35=8|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|40=2|54=1|55=BTCUSDT|{suffix}"
        ));
        assert!(decode(Role::OrderEntry, &bytes).is_err());
    }
}

#[tokio::test]
async fn session_signs_once_services_control_and_preserves_reused_id_candidates() {
    use binance_client::{
        BudgetLimits, Budgets, Credentials, Error, RequestId, Signer,
        spot::fix::{AccountBudgets, CompId, Config, Event, Session},
    };
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::net::TcpListener;
    struct Synthetic(Arc<Mutex<Vec<Vec<u8>>>>);
    impl Signer for Synthetic {
        fn sign(&self, payload: &[u8]) -> Result<String, Error> {
            self.0.lock().unwrap().push(payload.to_vec());
            Ok("synthetic-signature".into())
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let (control_tx, control_rx) = tokio::sync::oneshot::channel();
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(session_peer(listener, control_tx, reply_rx));
    let signed = Arc::new(Mutex::new(vec![]));
    let credentials =
        Credentials::external_ed25519("synthetic-key", Arc::new(Synthetic(signed.clone())))
            .unwrap();
    let config = Config::new(
        Role::OrderEntry,
        CompId::new("CLIENT").unwrap(),
        credentials,
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .endpoint(&address)
    .unwrap()
    .heartbeat(5)
    .unwrap();
    let (session, mut events, driver) = Session::connect(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    let first = events.recv().await;
    assert!(
        matches!(first, Some(Event::Established { .. })),
        "{first:?}"
    );
    for local in ["attempt-1", "attempt-2"] {
        let order = limit_order("reused", "1.00000001");
        assert_eq!(
            session
                .send(RequestId::new(local).unwrap(), order)
                .await
                .unwrap()
                .outcome,
            binance_client::Outcome::Unknown
        );
    }
    tokio::time::timeout(Duration::from_secs(3), control_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(events.queue_stats().unwrap().depth >= 1);
    reply_tx.send(()).unwrap();
    let mut receipt = false;
    let mut gap = false;
    let mut retired = false;
    while let Some(event) = events.recv().await {
        match event {
            Event::Message {
                message,
                candidates,
                ..
            } if message.kind.as_str() == "8" => {
                assert_eq!(candidates.len(), 2);
                assert_eq!(message.outcome(), binance_client::Outcome::Accepted);
                receipt = true;
            }
            Event::Gap { .. } => gap = true,
            Event::Retired(_) => retired = true,
            _ => (),
        }
    }
    assert!(receipt && gap && retired);
    owner.await.unwrap().unwrap();
    server.await.unwrap();
    let signatures = signed.lock().unwrap();
    assert_eq!(signatures.len(), 1);
    let text = std::str::from_utf8(&signatures[0]).unwrap();
    assert!(text.starts_with("A\x01CLIENT\x01SPOT\x011\x01"));
}

/// A receipt that names no caller identity is still attributable by the venue's
/// reference to the attempt's sequence number; that evidence path must not be dead.
#[tokio::test]
async fn a_receipt_without_a_caller_id_is_attributed_by_its_reference_sequence() {
    use binance_client::{
        BudgetLimits, Budgets, Credentials, RequestId,
        spot::fix::{AccountBudgets, CompId, Config, Event, Session},
    };
    use std::time::Duration;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(
            decode(Role::OrderEntry, &read_fix(&mut stream).await)
                .unwrap()
                .kind
                .as_str(),
            "A"
        );
        stream
            .write_all(&frame("35=A|34=1|49=SPOT|56=CLIENT|52=20260927-01:02:03.000001|98=0|108=5|25037=synthetic-server|"))
            .await
            .unwrap();
        let request = decode(Role::OrderEntry, &read_fix(&mut stream).await).unwrap();
        assert_eq!(request.kind.as_str(), "D");
        // Tag 45 references the outbound sequence, and no client ID is returned.
        stream
            .write_all(&frame(&format!(
                "35=8|34=2|49=SPOT|56=CLIENT|52=20260927-01:02:03.000002|45={}|37=123|38=1|40=2|54=1|44=1.00000001|55=BTCUSDT|150=0|14=0|32=0|39=0|",
                request.header.sequence
            )))
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
    });
    let credentials =
        Credentials::external_ed25519("synthetic-key", std::sync::Arc::new(FixedSigner)).unwrap();
    let config = Config::new(
        Role::OrderEntry,
        CompId::new("CLIENT").unwrap(),
        credentials,
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .endpoint(&address)
    .unwrap()
    .heartbeat(5)
    .unwrap();
    let (session, mut events, driver) = Session::connect(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("established"),
        Some(Event::Established { .. })
    ));
    assert_eq!(
        session
            .send(
                RequestId::new("attributed-1").unwrap(),
                limit_order("owned", "1.00000001")
            )
            .await
            .unwrap()
            .outcome,
        binance_client::Outcome::Unknown
    );
    let mut attributed = 0;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("session event")
    {
        if let Event::Message {
            message,
            candidates,
            ..
        } = event
            && message.kind.as_str() == "8"
        {
            assert_eq!(message.field("RefSeqNum"), Some(&Value::Integer(2)));
            attributed = candidates.len();
        }
    }
    assert_eq!(attributed, 1, "the receipt is attributed to its attempt");
    owner.await.unwrap().unwrap();
    server.await.unwrap();
}

/// A venue recovery request changes the expected inbound sequence. It is reported
/// as an explicit boundary instead of being silently ignored until a later
/// sequence mismatch is mistaken for the failure.
#[tokio::test]
async fn a_resend_request_is_reported_instead_of_ignored() {
    use binance_client::{
        BudgetLimits, Budgets, Credentials, Error,
        spot::fix::{AccountBudgets, CompId, Config, Event, Session},
    };
    use std::time::Duration;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(
            decode(Role::OrderEntry, &read_fix(&mut stream).await)
                .unwrap()
                .kind
                .as_str(),
            "A"
        );
        stream
            .write_all(&frame("35=A|34=1|49=SPOT|56=CLIENT|52=20260927-01:02:03.000001|98=0|108=5|25037=synthetic-server|"))
            .await
            .unwrap();
        // The venue asks for a resend of what it believes it missed. This session
        // does not implement recovery, so the request must be reported.
        stream
            .write_all(&frame(
                "35=2|34=2|49=SPOT|56=CLIENT|52=20260927-01:02:03.000002|7=1|16=0|",
            ))
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
    });
    let credentials =
        Credentials::external_ed25519("synthetic-key", std::sync::Arc::new(FixedSigner)).unwrap();
    let config = Config::new(
        Role::OrderEntry,
        CompId::new("CLIENT").unwrap(),
        credentials,
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .endpoint(&address)
    .unwrap()
    .heartbeat(5)
    .unwrap();
    let (_session, mut events, driver) = Session::connect(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    let mut delivered = 0;
    let mut reported = None;
    let mut retired = false;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("session event")
    {
        match event {
            // The request itself is still delivered as accepted ingress.
            Event::Message { message, .. } if message.kind.as_str() == "2" => delivered += 1,
            Event::Gap { error, .. } => reported = Some(error),
            Event::Retired(_) => retired = true,
            _ => (),
        }
    }
    assert_eq!(
        delivered, 1,
        "the recovery request is retained before it is reported"
    );
    assert!(
        matches!(
            reported,
            Some(Error::Gap("FIX ResendRequest is unsupported"))
        ),
        "{reported:?}"
    );
    assert!(retired, "the boundary is exposed by an explicit retirement");
    owner.await.unwrap().unwrap();
    server.await.unwrap();
}

fn limit_order(id: &str, price: &str) -> binance_client::spot::fix::Request {
    use binance_client::{
        Symbol,
        spot::fix::{ClientId, Request, RequestKind},
    };
    Request::builder(Role::OrderEntry, RequestKind::NewOrderSingle)
        .field("ClOrdID", Value::ClientId(ClientId::new(id).unwrap()))
        .unwrap()
        .field("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
        .unwrap()
        .field("Side", Value::Code("1".into()))
        .unwrap()
        .field("OrdType", Value::Code("2".into()))
        .unwrap()
        .field("TimeInForce", Value::Code("1".into()))
        .unwrap()
        .field("OrderQty", Value::Quantity("0.125".parse().unwrap()))
        .unwrap()
        .field("Price", Value::Price(price.parse().unwrap()))
        .unwrap()
        .build()
        .unwrap()
}
#[test]
fn sbe_requests_roundtrip_exact_native_values_and_refuse_rounding() {
    use binance_client::{
        Symbol,
        spot::fix::{CompId, Fields, Header, Precision, Timestamp, decode_sbe},
    };
    let instrument = Fields::new(Role::MarketData)
        .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
        .unwrap()
        .with(
            "MinPriceIncrement",
            Value::Price("0.00000001".parse().unwrap()),
        )
        .unwrap()
        .with("MinQtyIncrement", Value::Quantity("0.001".parse().unwrap()))
        .unwrap();
    let precision = Precision::from_instrument(&instrument).unwrap();
    let header = Header::request(
        CompId::new("CLIENT").unwrap(),
        2,
        Timestamp::from_micros(1_790_471_000_123_456).unwrap(),
    )
    .unwrap();
    let request = limit_order("exact", "123.00000001");
    let bytes = request
        .encode_sbe(&header, std::slice::from_ref(&precision))
        .unwrap();
    let message = decode_sbe(Role::OrderEntry, &bytes).unwrap();
    assert_eq!(message.header.sequence, 2);
    assert_eq!(message.header.sending_time, header.sending_time);
    assert!(message.header.sender.is_none() && message.header.target.is_none());
    assert_eq!(message.field("Price"), request.fields().get("Price"));
    assert_eq!(message.field("OrderQty"), request.fields().get("OrderQty"));
    assert!(
        limit_order("rounded", "123.000000001")
            .encode_sbe(&header, std::slice::from_ref(&precision))
            .is_err()
    );
    assert!(request.encode_sbe(&header, &[]).is_err());
    for n in 0..bytes.len() {
        assert!(decode_sbe(Role::OrderEntry, &bytes[..n]).is_err());
    }
}
#[test]
fn future_status_and_codes_never_prove_execution() {
    let root = "35=8|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|11=owned_1|40=2|54=1|55=BTCUSDT|150=0|14=0|32=0|";
    for suffix in ["39=Z|", "39=0|25016=-1007|", "39=0|25016=-999999|"] {
        let message = decode(Role::OrderEntry, &frame(&format!("{root}{suffix}"))).unwrap();
        assert_eq!(message.outcome(), binance_client::Outcome::Unknown);
    }
    for seq in ["+2", "-1", ""] {
        assert!(
            decode(
                Role::OrderEntry,
                &frame(&format!(
                    "35=0|34={seq}|49=SPOT|56=CLIENT|52=20260927-01:02:03.000000|"
                ))
            )
            .is_err()
        );
    }
}
#[test]
fn quote_spend_is_distinct_from_base_quantity_and_role_authority() {
    use binance_client::{
        Symbol,
        spot::fix::{ClientId, Request, RequestKind},
    };
    let market = || {
        Request::builder(Role::OrderEntry, RequestKind::NewOrderSingle)
            .field("ClOrdID", Value::ClientId(ClientId::new("quote").unwrap()))
            .unwrap()
            .field("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap()
            .field("Side", Value::Code("1".into()))
            .unwrap()
            .field("OrdType", Value::Code("1".into()))
            .unwrap()
    };
    assert!(
        market()
            .field("CashOrderQty", Value::Quantity(Decimal::ONE))
            .is_err()
    );
    let quote = market()
        .field("CashOrderQty", Value::Amount("12.3456789".parse().unwrap()))
        .unwrap()
        .build()
        .unwrap();
    assert!(quote.fields().get("OrderQty").is_none());
    assert!(
        market()
            .field("CashOrderQty", Value::Amount(Decimal::ONE))
            .unwrap()
            .field("OrderQty", Value::Quantity(Decimal::ONE))
            .unwrap()
            .build()
            .is_err()
    );
    assert!(
        Request::builder(Role::DropCopy, RequestKind::NewOrderSingle)
            .build()
            .is_err()
    );
}

/// A quote notional limit is a quote-asset amount a BUY order may spend; the venue
/// refuses it beside a quote spend, on a post-only order and with order routing.
#[test]
fn quote_notional_limit_is_a_quote_amount_for_buy_orders_that_may_take() {
    use binance_client::{
        Error, Symbol,
        spot::fix::{ClientId, Request, RequestKind},
    };
    let limit = |side: &str| {
        Request::builder(Role::OrderEntry, RequestKind::NewOrderSingle)
            .field("ClOrdID", Value::ClientId(ClientId::new("limit").unwrap()))
            .unwrap()
            .field("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap()
            .field("Side", Value::Code(side.into()))
            .unwrap()
            .field("OrdType", Value::Code("2".into()))
            .unwrap()
            .field("OrderQty", Value::Quantity(Decimal::TEN))
            .unwrap()
            .field("Price", Value::Price("30".parse().unwrap()))
            .unwrap()
    };
    let notional = Value::Amount("250.5".parse().unwrap());
    assert!(matches!(
        limit("1").field("QuoteNotionalLimit", Value::Price("250.5".parse().unwrap())),
        Err(Error::FixField {
            tag: 25057,
            reason: "FIX field value type"
        })
    ));
    let order = limit("1")
        .field("TimeInForce", Value::Code("1".into()))
        .unwrap()
        .field("QuoteNotionalLimit", notional.clone())
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(order.fields().get("QuoteNotionalLimit"), Some(&notional));
    assert!(matches!(
        limit("2")
            .field("TimeInForce", Value::Code("1".into()))
            .unwrap()
            .field("QuoteNotionalLimit", notional.clone())
            .unwrap()
            .build(),
        Err(Error::Validation("FIX quote notional limit combination"))
    ));
    assert!(matches!(
        limit("1")
            .field("ExecInst", Value::Code("6".into()))
            .unwrap()
            .field("QuoteNotionalLimit", notional.clone())
            .unwrap()
            .build(),
        Err(Error::Validation("FIX quote notional limit combination"))
    ));
    assert!(matches!(
        limit("1")
            .field("TimeInForce", Value::Code("1".into()))
            .unwrap()
            .field("SOR", Value::Boolean(true))
            .unwrap()
            .field("QuoteNotionalLimit", notional.clone())
            .unwrap()
            .build(),
        Err(Error::Validation("FIX quote notional limit combination"))
    ));
    let spend = [
        ("ClOrdID", Value::ClientId(ClientId::new("spend").unwrap())),
        ("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap())),
        ("Side", Value::Code("1".into())),
        ("OrdType", Value::Code("1".into())),
        ("CashOrderQty", Value::Amount("250".parse().unwrap())),
    ]
    .into_iter()
    .fold(
        Request::builder(Role::OrderEntry, RequestKind::NewOrderSingle),
        |order, (name, value)| order.field(name, value).unwrap(),
    );
    spend.clone().build().unwrap();
    assert!(matches!(
        spend.field("QuoteNotionalLimit", notional).unwrap().build(),
        Err(Error::Validation("FIX quote notional limit combination"))
    ));
}

/// An execution report states the order's quote notional limit as an exact amount
/// and the prevention mode the venue applied when it differs from the order's own.
#[test]
fn execution_report_keeps_the_notional_limit_and_the_applied_prevention_mode() {
    let bytes = frame(
        "35=8|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|11=owned_1|37=123|38=0.125|40=2|54=1|44=123.00000001|55=BTCUSDT|150=C|14=0.125|32=0.125|39=C|25056=10|25057=90.00000000|25058=5|",
    );
    let report = decode(Role::OrderEntry, &bytes).unwrap();
    assert!(
        matches!(report.field("QuoteNotionalLimit"), Some(Value::Amount(v)) if *v == "90.00000000".parse::<Decimal>().unwrap())
    );
    assert!(
        matches!(report.field("EffectiveSelfTradePreventionMode"), Some(Value::Code(code)) if code == "5")
    );
    assert!(matches!(report.field("ExpiryReason"), Some(Value::Code(code)) if code == "10"));
}

/// The fields of one BUY limit order, with the quote amount it may spend when stated.
fn buy_leg(id: &str, limit: Option<&str>) -> Vec<(&'static str, Value)> {
    use binance_client::{Symbol, spot::fix::ClientId};
    let mut fields = vec![
        ("ClOrdID", Value::ClientId(ClientId::new(id).unwrap())),
        ("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap())),
        ("Side", Value::Code("1".into())),
        ("OrdType", Value::Code("2".into())),
        ("TimeInForce", Value::Code("1".into())),
        ("OrderQty", Value::Quantity("0.125".parse().unwrap())),
        ("Price", Value::Price("30".parse().unwrap())),
    ];
    if let Some(limit) = limit {
        fields.push(("QuoteNotionalLimit", Value::Amount(limit.parse().unwrap())));
    }
    fields
}

/// The page leaves `CancelClOrdID` optional. The reports name a request only by its ids, so the
/// client asks for it, and says which field is missing.
#[test]
fn a_cancel_replace_without_an_id_for_its_cancel_is_refused_by_name() {
    use binance_client::spot::fix::{ClientId, Request, RequestKind};
    let request = |cancel: Option<&str>| {
        let id = |id: &str| Value::ClientId(ClientId::new(id).unwrap());
        let mut fields = buy_leg("new", None);
        fields.push(("OrigClOrdID", id("old")));
        fields.push((
            "OrderCancelRequestAndNewOrderSingleMode",
            Value::Code("1".into()),
        ));
        fields.extend(cancel.map(|cancel| ("CancelClOrdID", id(cancel))));
        fields
            .into_iter()
            .fold(
                Request::builder(Role::OrderEntry, RequestKind::CancelReplace),
                |request, (name, value)| request.field(name, value).unwrap(),
            )
            .build()
    };
    assert!(request(Some("cancel")).is_ok());
    let refusal = request(None);
    assert!(
        matches!(
            refusal,
            Err(binance_client::Error::FixField { tag: 25034, .. })
        ),
        "{refusal:?}"
    );
}

/// The spending cap must reach the venue on every binary order that can carry it:
/// an order whose cap were dropped would be accepted without one.
#[test]
fn binary_orders_carry_their_quote_notional_limit_exactly() {
    use binance_client::{
        Symbol,
        spot::fix::{
            ClientId, CompId, Fields, Header, Precision, Request, RequestKind, Timestamp,
            decode_sbe,
        },
    };
    let client_id = |id: &str| Value::ClientId(ClientId::new(id).unwrap());
    let instrument = Fields::new(Role::MarketData)
        .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
        .unwrap()
        .with("MinPriceIncrement", Value::Price("0.01".parse().unwrap()))
        .unwrap()
        .with("MinQtyIncrement", Value::Quantity("0.001".parse().unwrap()))
        .unwrap();
    let precision = [Precision::from_instrument(&instrument).unwrap()];
    let header = Header::request(
        CompId::new("CLIENT").unwrap(),
        2,
        Timestamp::from_micros(1_790_471_000_123_456).unwrap(),
    )
    .unwrap();
    let request = |kind, fields: Vec<(&'static str, Value)>| {
        fields
            .into_iter()
            .fold(
                Request::builder(Role::OrderEntry, kind),
                |builder, (name, value)| builder.field(name, value).unwrap(),
            )
            .build()
            .unwrap()
    };
    let group = |fields: Vec<(&'static str, Value)>| {
        fields
            .into_iter()
            .fold(Fields::new(Role::OrderEntry), |entry, (name, value)| {
                entry.with(name, value).unwrap()
            })
    };
    let limit = Value::Amount("250.51".parse().unwrap());
    let sent = |request: &Request| {
        decode_sbe(
            Role::OrderEntry,
            &request.encode_sbe(&header, &precision).unwrap(),
        )
        .unwrap()
    };

    let single = request(RequestKind::NewOrderSingle, buy_leg("one", Some("250.51")));
    assert_eq!(sent(&single).field("QuoteNotionalLimit"), Some(&limit));
    let unlimited = request(RequestKind::NewOrderSingle, buy_leg("one", None));
    assert_eq!(sent(&unlimited).field("QuoteNotionalLimit"), None);

    let mut fields = buy_leg("two", Some("250.51"));
    fields.extend([
        ("CancelClOrdID", client_id("cancel")),
        ("OrigClOrdID", client_id("one")),
        (
            "OrderCancelRequestAndNewOrderSingleMode",
            Value::Code("1".into()),
        ),
    ]);
    let replace = request(RequestKind::CancelReplace, fields);
    assert_eq!(sent(&replace).field("QuoteNotionalLimit"), Some(&limit));

    let list = request(
        RequestKind::NewOrderList,
        vec![
            ("ClListID", client_id("list")),
            ("ContingencyType", Value::Code("2".into())),
            (
                "NoOrders",
                Value::Group(vec![
                    group(buy_leg("working", Some("250.51"))),
                    group(buy_leg("pending", None)),
                ]),
            ),
        ],
    );
    let message = sent(&list);
    let Some(Value::Group(legs)) = message.field("NoOrders") else {
        panic!("order list legs")
    };
    assert_eq!(legs[0].get("QuoteNotionalLimit"), Some(&limit));
    assert_eq!(legs[1].get("QuoteNotionalLimit"), None);

    // One digit more than the instrument's price increment is refused, not rounded.
    let finer = request(RequestKind::NewOrderSingle, buy_leg("one", Some("250.515")));
    assert!(matches!(
        finer.encode_sbe(&header, &precision),
        Err(binance_client::Error::Validation(
            "SBE precision would require rounding"
        ))
    ));
}

/// The same report in text and in binary states the same limit, applied prevention
/// mode and expiry reason. The bytes come from the pinned schema, not from an encoder.
#[test]
fn a_binary_execution_report_states_what_the_text_one_does() {
    use binance_client::spot::fix::decode_sbe;
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/binary-shapes.json")).unwrap();
    let hex = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["id"] == "fix_98_quote_notional_limit_reached")
        .unwrap()["hex"]
        .as_str()
        .unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let binary = decode_sbe(Role::OrderEntry, &bytes).unwrap();
    let text = decode(
        Role::OrderEntry,
        &frame(
            "35=8|49=SPOT|56=CLIENT|34=2|52=20260927-01:02:03.123456|11=owned_1|37=123|38=0.125|40=2|54=1|44=123.00000001|55=BTCUSDT|150=C|14=0.125|32=0.125|39=C|25056=10|25057=90.00000001|25058=5|",
        ),
    )
    .unwrap();
    assert_eq!(
        binary.field("QuoteNotionalLimit"),
        Some(&Value::Amount("90.00000001".parse().unwrap()))
    );
    for name in [
        "QuoteNotionalLimit",
        "EffectiveSelfTradePreventionMode",
        "ExpiryReason",
    ] {
        assert!(binary.field(name).is_some(), "{name}");
        assert_eq!(binary.field(name), text.field(name), "{name}");
    }
}

async fn read_fix(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut bytes = vec![];
    loop {
        let mut b = [0_u8; 1];
        stream.read_exact(&mut b).await.unwrap();
        bytes.push(b[0]);
        if bytes.len() >= 7 && bytes[bytes.len() - 7..].starts_with(b"10=") && b[0] == 1 {
            return bytes;
        }
    }
}

async fn session_peer(
    listener: tokio::net::TcpListener,
    control_tx: tokio::sync::oneshot::Sender<()>,
    reply_rx: tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::io::AsyncWriteExt;

    let (mut stream, _) = listener.accept().await.unwrap();
    let logon = decode(Role::OrderEntry, &read_fix(&mut stream).await).unwrap();
    assert_eq!(logon.kind.as_str(), "A");
    assert_eq!(logon.header.sequence, 1);
    assert_eq!(logon.field("HeartBtInt"), Some(&Value::Integer(5)));
    stream.write_all(&frame("35=A|34=1|49=SPOT|56=CLIENT|52=20260927-01:02:03.000001|98=0|108=5|25037=synthetic-server|")).await.unwrap();
    for seq in [2, 3] {
        let request = decode(Role::OrderEntry, &read_fix(&mut stream).await).unwrap();
        assert_eq!(request.kind.as_str(), "D");
        assert_eq!(request.header.sequence, seq);
    }
    stream
        .write_all(&frame(
            "35=1|34=2|49=SPOT|56=CLIENT|52=20260927-01:02:03.000002|112=probe-1|",
        ))
        .await
        .unwrap();
    let echo = decode(Role::OrderEntry, &read_fix(&mut stream).await).unwrap();
    assert_eq!(echo.kind.as_str(), "0");
    assert!(matches!(echo.field("TestReqID"),Some(Value::Id(v)) if v.as_str()=="probe-1"));
    control_tx.send(()).unwrap();
    reply_rx.await.unwrap();
    stream.write_all(&frame("35=8|34=3|49=SPOT|56=CLIENT|52=20260927-01:02:03.000003|11=reused|37=123|38=1|40=2|54=1|44=1.00000001|55=BTCUSDT|150=0|14=0|32=0|39=0|")).await.unwrap();
    stream.shutdown().await.unwrap();
}

struct FixedSigner;
impl binance_client::Signer for FixedSigner {
    fn sign(&self, _: &[u8]) -> Result<String, binance_client::Error> {
        Ok("synthetic-signature".into())
    }
}
fn native_config(role: Role, endpoint: &str) -> binance_client::spot::fix::Config {
    use binance_client::{
        BudgetLimits, Budgets, Credentials,
        spot::fix::{AccountBudgets, CompId, Config},
    };
    Config::new(
        role,
        CompId::new("CLIENT").unwrap(),
        Credentials::external_ed25519("synthetic-key", std::sync::Arc::new(FixedSigner)).unwrap(),
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .heartbeat(5)
    .unwrap()
    .endpoint(endpoint)
    .unwrap()
}
async fn read_sbe(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let length = stream.read_u32_le().await.unwrap();
    let mut bytes = length.to_le_bytes().to_vec();
    bytes.resize(usize::try_from(length).unwrap(), 0);
    stream.read_exact(&mut bytes[4..]).await.unwrap();
    bytes
}
fn binary_logon_ack() -> Vec<u8> {
    let mut b = vec![0; 6];
    for v in [6_u16, 20_009, 1, 2] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&1_790_471_000_123_456_i64.to_le_bytes());
    b.push(0);
    b.extend_from_slice(&5_u32.to_le_bytes());
    b.push(0);
    b.push(16);
    b.extend_from_slice(b"synthetic-server");
    let len = u32::try_from(b.len()).unwrap();
    b[..4].copy_from_slice(&len.to_le_bytes());
    b[4..6].copy_from_slice(&0xeb50_u16.to_le_bytes());
    b
}

#[test]
fn binary_market_subscription_preserves_symbols_in_zero_fixed_width_entries() {
    use binance_client::spot::fix::decode_sbe;
    // Official FIX schema 1:2, template 202: RelatedSym contains variable
    // Symbol data only. MDEntryTypes has a one-byte fixed block.
    let mut b = vec![0; 6];
    for value in [4_u16, 202, 1, 2] {
        b.extend_from_slice(&value.to_le_bytes());
    }
    b.extend_from_slice(&2_u32.to_le_bytes());
    b.extend_from_slice(&1_790_471_000_123_456_i64.to_le_bytes());
    b.push(b'1'); // subscribe
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.push(1); // aggregated book
    b.extend_from_slice(&0_u16.to_le_bytes());
    b.extend_from_slice(&1_u16.to_le_bytes());
    b.push(7);
    b.extend_from_slice(b"BTCUSDT");
    b.push(1); // MDEntryTypes fixed block width
    b.push(2); // two MDEntryTypes
    b.extend_from_slice(b"01");
    b.push(6);
    b.extend_from_slice(b"book-1");
    let len = u32::try_from(b.len()).unwrap();
    b[..4].copy_from_slice(&len.to_le_bytes());
    b[4..6].copy_from_slice(&0xeb50_u16.to_le_bytes());
    let message = decode_sbe(Role::MarketData, &b).unwrap();
    let Some(Value::Group(symbols)) = message.field("NoRelatedSym") else {
        panic!("missing symbol group");
    };
    assert!(
        matches!(symbols[0].get("Symbol"), Some(Value::Symbol(symbol)) if symbol.as_str() == "BTCUSDT")
    );
}
#[tokio::test]
async fn both_binary_session_modes_authenticate_and_logout_without_invented_header_ids() {
    use binance_client::spot::fix::{Encoding, Event, Session, decode_sbe};
    use tokio::{io::AsyncWriteExt, net::TcpListener};
    for mode in [Encoding::AsciiSbe, Encoding::Sbe] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("tcp://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let logon = if mode == Encoding::Sbe {
                decode_sbe(Role::OrderEntry, &read_sbe(&mut stream).await).unwrap()
            } else {
                decode(Role::OrderEntry, &read_fix(&mut stream).await).unwrap()
            };
            assert_eq!(logon.kind.as_str(), "A");
            if mode == Encoding::AsciiSbe {
                assert_eq!(logon.field("SBESchemaID"), Some(&Value::Integer(1)));
                assert_eq!(logon.field("SBESchemaVersion"), Some(&Value::Integer(2)));
            }
            let ack = binary_logon_ack();
            stream.write_all(&ack[..7]).await.unwrap();
            stream.write_all(&ack[7..]).await.unwrap();
            let logout = if mode == Encoding::Sbe {
                decode_sbe(Role::OrderEntry, &read_sbe(&mut stream).await).unwrap()
            } else {
                decode(Role::OrderEntry, &read_fix(&mut stream).await).unwrap()
            };
            assert_eq!(logout.kind.as_str(), "5");
            stream.shutdown().await.unwrap();
        });
        let config = native_config(Role::OrderEntry, &endpoint)
            .encoding(mode)
            .endpoint(&endpoint)
            .unwrap();
        let (session, mut events, driver) = Session::connect(config).await.unwrap();
        let owner = tokio::spawn(driver.run());
        let first = events.recv().await;
        let Some(Event::Established {
            component,
            acknowledgment,
            ..
        }) = first
        else {
            panic!("{first:?}")
        };
        assert_eq!(component.as_str(), "CLIENT");
        assert!(acknowledgment.header.sender.is_none() && acknowledgment.header.target.is_none());
        assert_eq!(
            acknowledgment.header.sending_time.micros(),
            1_790_471_000_123_456
        );
        session.shutdown();
        assert!(matches!(events.recv().await, Some(Event::Retired(_))));
        owner.await.unwrap().unwrap();
        server.await.unwrap();
    }
}

/// The framing header arrives first and is refused by itself: a wrong one says nothing
/// reliable about how many bytes to wait for. It is the six bytes of the
/// [SBE layout](https://developers.binance.com/en/docs/products/spot/fix-api#fix-sbe-encoding-layout),
/// whose length counts itself and the twenty bytes of the message header.
#[tokio::test]
async fn a_wrong_binary_framing_header_is_reported_with_its_place() {
    use binance_client::{
        Error,
        spot::fix::{Encoding, Event, Session},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    for mode in [Encoding::AsciiSbe, Encoding::Sbe] {
        for (length, encoding, place) in [
            (0_u32, 0xeb50_u16, 0),
            (25, 0xeb50, 0),
            (26, 0x50eb, 4),
            (1_000_000, 0x50eb, 4),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("tcp://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                if mode == Encoding::Sbe {
                    read_sbe(&mut stream).await;
                } else {
                    read_fix(&mut stream).await;
                }
                let framing = [&length.to_le_bytes()[..], &encoding.to_le_bytes()].concat();
                stream.write_all(&framing).await.unwrap();
                // Hold the connection until the client ends it.
                let _ = stream.read_to_end(&mut Vec::new()).await;
            });
            // Choosing an encoding also chooses its port.
            let config = native_config(Role::OrderEntry, &endpoint)
                .encoding(mode)
                .endpoint(&endpoint)
                .unwrap();
            let (_session, mut events, driver) = Session::connect(config).await.unwrap();
            let owner = tokio::spawn(driver.run());
            let first = tokio::time::timeout(std::time::Duration::from_secs(3), events.recv())
                .await
                .expect("the refusal does not wait for the rest of the message");
            assert!(
                matches!(
                    first,
                    Some(Event::Gap {
                        error: Error::FixDecode { tag: None, offset, .. },
                        ..
                    }) if offset == place
                ),
                "{mode:?} {length} {encoding:#x}: {first:?}"
            );
            assert!(matches!(events.recv().await, Some(Event::Retired(_))));
            owner.await.unwrap().unwrap();
            server.await.unwrap();
        }
    }
}

/// An unsubscribe releases its subscription slot once written without error:
/// the venue documents no success acknowledgment, and the operator's policy
/// (issue #11) is that consuming clients may treat the absence of a
/// `MarketDataRequestReject` as confirmation. A late reject for the released
/// identity must still arrive as observable evidence.
#[tokio::test]
async fn an_unsubscribe_releases_its_slot_and_a_late_reject_stays_observable() {
    use binance_client::{
        BudgetLimits, Budgets, Credentials, RequestId, Symbol,
        spot::fix::{
            AccountBudgets, ClientId, CompId, Config, Event, Fields, Request, RequestKind, Session,
            Value,
        },
    };
    use tokio::{net::TcpListener, sync::mpsc};

    fn market(subscription: &str, id: &str) -> Request {
        let symbols = Fields::new(Role::MarketData)
            .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap();
        let entries = Fields::new(Role::MarketData)
            .with("MDEntryType", Value::Code("0".into()))
            .unwrap();
        Request::builder(Role::MarketData, RequestKind::MarketData)
            .field("MDReqID", Value::ClientId(ClientId::new(id).unwrap()))
            .unwrap()
            .field("SubscriptionRequestType", Value::Code(subscription.into()))
            .unwrap()
            .field("MarketDepth", Value::Integer(1))
            .unwrap()
            .field("NoRelatedSym", Value::Group(vec![symbols]))
            .unwrap()
            .field("NoMDEntryTypes", Value::Group(vec![entries]))
            .unwrap()
            .build()
            .unwrap()
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let (sent_tx, mut sent_rx) = mpsc::channel::<bool>(8);
    let server = tokio::spawn(unsubscribe_release_peer(sent_tx, listener));
    let config = Config::new(
        Role::MarketData,
        CompId::new("CLIENT").unwrap(),
        Credentials::external_ed25519("synthetic-key", std::sync::Arc::new(FixedSigner)).unwrap(),
        AccountBudgets::new(Budgets::new(BudgetLimits::spot()).unwrap()),
    )
    .unwrap()
    .endpoint(&address)
    .unwrap()
    .heartbeat(5)
    .unwrap();
    let (session, mut events, driver) = Session::connect(config).await.unwrap();
    let owner = tokio::spawn(driver.run());
    assert!(matches!(
        events.recv().await,
        Some(Event::Established { .. })
    ));
    session
        .send(
            RequestId::new("subscribe-1").unwrap(),
            market("1", "market-1"),
        )
        .await
        .unwrap();
    session
        .send(
            RequestId::new("unsubscribe-1").unwrap(),
            market("2", "market-1"),
        )
        .await
        .unwrap();
    // The freed identity is immediately reusable for a new subscription.
    session
        .send(
            RequestId::new("subscribe-2").unwrap(),
            market("1", "market-1"),
        )
        .await
        .unwrap();
    let mut rejected = false;
    let mut retired = false;
    while let Some(event) = events.recv().await {
        match event {
            Event::Message { message, .. } if message.kind.as_str() == "Y" => {
                assert!(
                    matches!(message.field("MDReqID"), Some(Value::ClientId(v)) if v.as_str()=="market-1")
                );
                rejected = true;
            }
            Event::Retired(_) => retired = true,
            _ => (),
        }
    }
    assert!(rejected && retired);
    owner.await.unwrap().unwrap();
    server.await.unwrap();
    assert!(sent_rx.recv().await.unwrap());
    assert!(sent_rx.recv().await.unwrap());
    assert!(sent_rx.recv().await.unwrap());
}

/// Synthetic FIX market-data peer: acknowledges Logon, reads subscribe,
/// unsubscribe and a re-subscribe reusing the freed identity, then delivers a
/// late `MarketDataRequestReject` for it before retiring the connection.
async fn unsubscribe_release_peer(
    sent_tx: tokio::sync::mpsc::Sender<bool>,
    listener: tokio::net::TcpListener,
) {
    use tokio::io::AsyncWriteExt;
    let (mut stream, _) = listener.accept().await.unwrap();
    let logon = decode(Role::MarketData, &read_fix(&mut stream).await).unwrap();
    assert_eq!(logon.kind.as_str(), "A");
    stream
        .write_all(&frame(
            "35=A|34=1|49=SPOT|56=CLIENT|52=20261003-01:02:03.000001|98=0|108=5|25037=synthetic-server|",
        ))
        .await
        .unwrap();
    for expected in ["1", "2", "1"] {
        let request = decode(Role::MarketData, &read_fix(&mut stream).await).unwrap();
        assert_eq!(request.kind.as_str(), "V");
        assert_eq!(
            request.field("SubscriptionRequestType"),
            Some(&Value::Code(expected.into()))
        );
        sent_tx
            .send(
                request
                    .field("MDReqID")
                    .is_some_and(|v| matches!(v, Value::ClientId(id) if id.as_str() == "market-1")),
            )
            .await
            .unwrap();
    }
    // A late rejection for the released identity remains deliverable.
    stream
        .write_all(&frame(
            "35=Y|34=2|49=SPOT|56=CLIENT|52=20261003-01:02:03.000002|262=market-1|281=0|58=synthetic-late-reject|",
        ))
        .await
        .unwrap();
    stream.shutdown().await.unwrap();
}

#[test]
fn instrument_precision_uses_negative_increment_magnitudes_without_rounding() {
    use binance_client::{
        Symbol,
        spot::fix::{CompId, Fields, Header, Precision, Timestamp, decode_sbe},
    };
    let header = Header::request(
        CompId::new("CLIENT").unwrap(),
        2,
        Timestamp::from_micros(1_790_471_000_123_456).unwrap(),
    )
    .unwrap();
    for (price_increment, qty_increment) in [
        ("-0.00000001", "0.001"),
        ("0.00000001", "-0.001"),
        ("-0.00000001", "-0.001"),
    ] {
        let instrument = Fields::new(Role::MarketData)
            .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap()
            .with(
                "MinPriceIncrement",
                Value::Price(price_increment.parse().unwrap()),
            )
            .unwrap()
            .with(
                "MinQtyIncrement",
                Value::Quantity(qty_increment.parse().unwrap()),
            )
            .unwrap();
        let precision = Precision::from_instrument(&instrument).unwrap();
        let request = limit_order("negative-increment", "123.00000001");
        let bytes = request
            .encode_sbe(&header, std::slice::from_ref(&precision))
            .unwrap();
        let message = decode_sbe(Role::OrderEntry, &bytes).unwrap();
        assert_eq!(message.field("Price"), request.fields().get("Price"));
        assert_eq!(message.field("OrderQty"), request.fields().get("OrderQty"));
        assert!(
            limit_order("rounded", "123.000000001")
                .encode_sbe(&header, &[precision])
                .is_err()
        );
        assert_eq!(
            instrument.get("MinPriceIncrement"),
            Some(&Value::Price(price_increment.parse().unwrap()))
        );
        assert_eq!(
            instrument.get("MinQtyIncrement"),
            Some(&Value::Quantity(qty_increment.parse().unwrap()))
        );
    }
}

#[test]
fn disabled_increment_reports_precision_unavailable_instead_of_an_invented_exponent() {
    use binance_client::{
        Symbol,
        spot::fix::{Fields, Precision},
    };
    for (price_increment, qty_increment, diagnostic) in [
        (
            "0",
            "0.001",
            "FIX price precision unavailable: price filter disabled",
        ),
        (
            "0.01",
            "0",
            "FIX quantity precision unavailable: zero increment",
        ),
    ] {
        let instrument = Fields::new(Role::MarketData)
            .with("Symbol", Value::Symbol(Symbol::new("BTCUSDT").unwrap()))
            .unwrap()
            .with(
                "MinPriceIncrement",
                Value::Price(price_increment.parse().unwrap()),
            )
            .unwrap()
            .with(
                "MinQtyIncrement",
                Value::Quantity(qty_increment.parse().unwrap()),
            )
            .unwrap();
        let error = Precision::from_instrument(&instrument).unwrap_err();
        assert!(matches!(error, binance_client::Error::Validation(reason) if reason == diagnostic));
        assert_eq!(error.outcome(), Some(binance_client::Outcome::NotSent));
        assert_eq!(
            instrument.get("MinPriceIncrement"),
            Some(&Value::Price(price_increment.parse().unwrap()))
        );
        assert_eq!(
            instrument.get("MinQtyIncrement"),
            Some(&Value::Quantity(qty_increment.parse().unwrap()))
        );
    }
}
