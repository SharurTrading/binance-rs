// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! A loopback Spot venue with one account, for the offline runs of `demo_spot_orders.rs`. It
//! answers REST in JSON or SBE, the WebSocket API in SBE, and FIX as Binance's pages document,
//! and only what those probes ask.

use super::loopback::{Loopback, Reply, Request, json};
use binance_client::Decimal;
use binance_client::spot::fix::{self, Message, Role};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// What the venue makes of the orders and the sessions of a probe.
#[derive(Clone, Copy, PartialEq)]
pub enum Conduct {
    /// Fills an order or lets it rest, as its type says, and answers every request.
    Normal,
    RefusesLogons,
    RefusesLists,
    /// Fills half of the working order of a list. The rest stays open, and the pair pending.
    FillsHalf,
    /// Carries out a list and an order that rests, but never says so: FIX closes, and REST
    /// answers that it timed out.
    LosesReplies,
    /// Refuses every cancel, and the order stays open.
    KeepsOrders,
}

struct Account {
    conduct: Conduct,
    /// `None` leaves the asset out of the balances.
    bitcoin: Option<Decimal>,
    /// The open orders, as the page "Current open orders" shows them.
    open: Vec<Value>,
    /// The method of each WebSocket API request, and the kind of each FIX message, that came.
    socket: Vec<String>,
    fix: Vec<String>,
}

pub struct SpotVenue {
    pub rest: Loopback,
    /// The endpoint of the WebSocket API, and of FIX.
    pub socket: String,
    pub fix: String,
    account: Arc<Mutex<Account>>,
    sessions: [JoinHandle<()>; 2],
}

impl SpotVenue {
    /// An account without an order, that holds this much BTC; with `None` the venue states no
    /// balance of it.
    pub async fn new(bitcoin: Option<Decimal>, conduct: Conduct) -> Self {
        let account = Arc::new(Mutex::new(Account {
            conduct,
            bitcoin,
            open: Vec::new(),
            socket: Vec::new(),
            fix: Vec::new(),
        }));
        let shared = account.clone();
        let rest = Loopback::new(move |request| shared.lock().unwrap().rest(request)).await;
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fix = TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self {
            rest,
            socket: format!("ws://{}", socket.local_addr().unwrap()),
            fix: format!("tcp://{}", fix.local_addr().unwrap()),
            sessions: [
                tokio::spawn(websocket_api(socket, account.clone())),
                tokio::spawn(fix_sessions(fix, account.clone())),
            ],
            account,
        }
    }

    /// How many orders are open, and the BTC of the account.
    pub fn holds(&self) -> (usize, Option<Decimal>) {
        let account = self.account.lock().unwrap();
        (account.open.len(), account.bitcoin)
    }

    /// The method of each WebSocket API request that came, in order.
    pub fn socket_methods(&self) -> Vec<String> {
        self.account.lock().unwrap().socket.clone()
    }

    /// The kind of each FIX message that came, in order.
    pub fn fix_messages(&self) -> Vec<String> {
        self.account.lock().unwrap().fix.clone()
    }
}

impl Drop for SpotVenue {
    fn drop(&mut self) {
        self.sessions.iter().for_each(JoinHandle::abort);
    }
}

fn decimal(text: &str) -> Decimal {
    text.parse().unwrap()
}

impl Account {
    fn rest(&mut self, request: &Request) -> Reply {
        let body = match request.route.as_str() {
            "GET /api/v3/account" => {
                let mut balances = vec![json!({"asset": "USDT", "free": "1000", "locked": "0"})];
                if let Some(bitcoin) = self.bitcoin {
                    balances.push(json!({"asset": "BTC", "free": bitcoin, "locked": "0"}));
                }
                json!({ "balances": balances })
            }
            "GET /api/v3/openOrders" => json!(self.open),
            "GET /api/v3/ticker/bookTicker" => {
                json!({"symbol": "BTCUSDT", "bidPrice": "50000.00", "bidQty": "1",
                    "askPrice": "50000.01", "askQty": "1"})
            }
            "POST /api/v3/order" => return self.place(&request.parameters, request.sbe),
            "DELETE /api/v3/order" | "DELETE /api/v3/openOrders"
                if self.open.is_empty() || self.conduct == Conduct::KeepsOrders =>
            {
                return refusal(400, -2011, request.sbe);
            }
            "DELETE /api/v3/order" => {
                let cancelled = self.cancel(&request.parameters);
                return (200, "application/sbe", cancelled);
            }
            "DELETE /api/v3/openOrders" => json!(std::mem::take(&mut self.open)),
            other => panic!("not a request of these probes: {other}"),
        };
        json(&body.to_string())
    }

    /// Fills a `MARKET` order at once and lets any other rest. Every type but `MARKET` and `LIMIT`
    /// is answered with an `ACK` unless the request asks for more:
    /// <https://developers.binance.com/en/docs/products/spot/rest-api#new-order-trade>
    fn place(&mut self, asked: &BTreeMap<String, String>, sbe: bool) -> Reply {
        let (kind, id) = (asked["type"].as_str(), asked["newClientOrderId"].as_str());
        let mut reply = json!({"symbol": asked["symbol"], "orderId": 1, "orderListId": -1,
            "clientOrderId": id, "transactTime": 1});
        let mut order = reply.clone();
        order["type"] = json!(kind);
        order["status"] = json!("NEW");
        order["timeInForce"] = json!("GTC");
        order["price"] = json!(asked.get("price"));
        order["icebergQty"] = json!(asked.get("icebergQty"));
        if kind == "MARKET" {
            order["status"] = json!("FILLED");
            self.bitcoin = self.bitcoin.map(|held| held - decimal(&asked["quantity"]));
        } else {
            self.open.push(order.clone());
            if self.conduct == Conduct::LosesReplies {
                return refusal(504, -1007, sbe);
            }
        }
        let full = match asked.get("newOrderRespType") {
            Some(stated) => stated != "ACK",
            None => ["MARKET", "LIMIT"].contains(&kind),
        };
        if sbe {
            let price = asked.get("price").filter(|_| full);
            return (200, "application/sbe", placed_in_sbe(id, price));
        }
        if full {
            reply = order;
        }
        json(&reply.to_string())
    }

    /// The SBE reply to the cancel of an order that is open.
    fn cancel(&mut self, asked: &BTreeMap<String, String>) -> Vec<u8> {
        let id = json!(asked["origClientOrderId"]);
        let open = self.open.len();
        self.open.retain(|order| order["clientOrderId"] != id);
        assert_eq!(self.open.len() + 1, open, "no open order {id}");
        sbe("api_305_empty")
    }

    /// What a FIX `NewOrderList <E>` leads to: each execution report on its working order, or the
    /// list status that refuses it. The pair of a filled list rests if its action is to release
    /// it, and is gone if it is to cancel it.
    fn list(&mut self, list: &Message) -> Vec<String> {
        let text = |value: Option<&fix::Value>| match value {
            Some(fix::Value::ClientId(id)) => id.as_str().to_owned(),
            Some(fix::Value::Code(code)) => code.clone(),
            other => panic!("not a code or an ID: {other:?}"),
        };
        let id = text(list.field("ClListID"));
        if self.conduct == Conduct::RefusesLists {
            return vec![format!("35=N|25014={id}|429=2|431=7|25016=-1013|")];
        }
        let Some(fix::Value::Group(orders)) = list.field("NoOrders") else {
            panic!("a list without orders")
        };
        let Some(fix::Value::Group(first)) = orders[1].field("NoListTriggeringInstructions") else {
            panic!("a pair without instructions")
        };
        let half = self.conduct == Conduct::FillsHalf;
        if half {
            let working = json!({"symbol": "BTCUSDT", "orderId": 1, "type": "LIMIT",
                "status": "PARTIALLY_FILLED"});
            self.open.push(working);
        } else if text(first[0].field("ListTriggerAction")) == "1" {
            for kind in ["STOP_LOSS", "LIMIT_MAKER"] {
                self.open.push(
                    json!({"symbol": "BTCUSDT", "orderId": 2, "type": kind, "status": "NEW"}),
                );
            }
        }
        // 0.001 or 0.002 BTC less a commission of 0.1%.
        let bought = decimal(if half { "0.000999" } else { "0.001998" });
        self.bitcoin = self.bitcoin.map(|held| held + bought);
        let id = text(orders[0].field("ClOrdID"));
        let reports = [("0", "0", "0"), ("F", "1", "0.001"), ("F", "2", "0.002")];
        reports[..if half { 2 } else { 3 }]
            .iter()
            .map(|(execution, status, filled)| {
                format!("35=8|11={id}|38=0.002|40=2|54=1|55=BTCUSDT|150={execution}|14={filled}|32=0.001|39={status}|")
            })
            .collect()
    }
}

/// An error with this code, in the format that was asked for.
fn refusal(status: u16, code: i16, in_sbe: bool) -> Reply {
    if in_sbe {
        // `ErrorResponse`, in which the code comes right after the header.
        let mut reply = sbe("api_100_empty");
        reply[8..10].copy_from_slice(&code.to_le_bytes());
        return (status, "application/sbe", reply);
    }
    let body = json!({"code": code, "msg": "synthetic"}).to_string();
    (status, "application/json", body.into())
}

/// A message of the pinned SBE schema, from the corpus that the decoder is tested with.
fn sbe(case: &str) -> Vec<u8> {
    let corpus: Value =
        serde_json::from_str(include_str!("../fixtures/binary-shapes.json")).unwrap();
    let mut cases = corpus["cases"].as_array().unwrap().iter();
    let hex = cases.find(|row| row["id"] == case).unwrap()["hex"]
        .as_str()
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

/// `NewOrderFullResponse` with this price, or without one `NewOrderAckResponse`, which states
/// none. Both end in the client order ID.
fn placed_in_sbe(id: &str, price: Option<&String>) -> Vec<u8> {
    const SAMPLE_ID: &[u8] = b"\x07audit-1";
    let mut reply = sbe(if price.is_some() {
        "api_302_empty"
    } else {
        "api_300_empty"
    });
    if let Some(price) = price {
        // The header, two exponents (the price has two decimals), two IDs and a time come first.
        let cents = i64::try_from(decimal(price) * Decimal::ONE_HUNDRED).unwrap();
        reply[34..42].copy_from_slice(&cents.to_le_bytes());
    }
    assert!(reply.ends_with(SAMPLE_ID));
    reply.truncate(reply.len() - SAMPLE_ID.len());
    reply.push(u8::try_from(id.len()).unwrap());
    reply.extend(id.bytes());
    reply
}

/// Answers one connection in SBE until it is closed.
async fn websocket_api(listener: TcpListener, account: Arc<Mutex<Account>>) {
    use tokio_websockets::{Message, ServerBuilder};
    let (stream, _) = listener.accept().await.unwrap();
    let (_, mut peer) = ServerBuilder::new().accept(stream).await.unwrap();
    while let Some(Ok(frame)) = peer.next().await {
        let Some(text) = frame.as_text() else {
            continue;
        };
        let request: Value = serde_json::from_str(text).unwrap();
        let asked = request["params"].as_object().unwrap().iter();
        let asked = asked
            .map(|(name, value)| {
                let text = value.as_str().map(str::to_owned);
                (name.clone(), text.unwrap_or_else(|| value.to_string()))
            })
            .collect();
        let method = request["method"].as_str().unwrap();
        let result = {
            let mut account = account.lock().unwrap();
            account.socket.push(method.to_owned());
            match method {
                "order.place" => account.place(&asked, true).2,
                "order.cancel" => account.cancel(&asked),
                other => panic!("not a request of these probes: {other}"),
            }
        };
        // `WebSocketResponse` with status 200 and no rate limits, around the result.
        let id = request["id"].as_str().unwrap();
        let mut reply = [3_u16, 50, 3, 6].map(u16::to_le_bytes).concat();
        reply.push(0);
        reply.extend([200_u16, 19, 0].map(u16::to_le_bytes).concat());
        reply.push(u8::try_from(id.len()).unwrap());
        reply.extend(id.bytes());
        reply.extend(u32::try_from(result.len()).unwrap().to_le_bytes());
        reply.extend(result);
        peer.send(Message::binary(reply)).await.unwrap();
    }
}

/// The next FIX message, or `None` once the client has closed the connection.
async fn read_fix(stream: &mut TcpStream) -> Option<Message> {
    let mut bytes = Vec::new();
    loop {
        bytes.push(stream.read_u8().await.ok()?);
        if let Some(tail) = bytes.len().checked_sub(8)
            && bytes[tail..].starts_with(b"\x0110=")
            && bytes.ends_with(b"\x01")
        {
            return Some(fix::decode(Role::OrderEntry, &bytes).unwrap());
        }
    }
}

/// Answers one FIX session after another.
async fn fix_sessions(listener: TcpListener, account: Arc<Mutex<Account>>) {
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut sent = 0;
        while let Some(message) = read_fix(&mut stream).await {
            let (replies, closes) = {
                let mut account = account.lock().unwrap();
                account.fix.push(message.kind.as_str().to_owned());
                let replies = match message.kind.as_str() {
                    "A" if account.conduct == Conduct::RefusesLogons => vec!["35=5|".to_owned()],
                    "A" => vec!["35=A|98=0|108=30|25037=synthetic-server|".to_owned()],
                    "E" => account.list(&message),
                    _ => Vec::new(),
                };
                let lost = account.conduct == Conduct::LosesReplies;
                (replies, lost && message.kind.as_str() == "E")
            };
            if closes {
                break;
            }
            let client = message.header.sender.unwrap();
            for reply in replies {
                sent += 1;
                let (kind, rest) = reply.split_once('|').unwrap();
                let body = format!(
                    "{kind}|49=SPOT|56={}|34={sent}|52=20270102-01:02:03.000001|{rest}",
                    client.as_str()
                );
                let body = body.replace('|', "\x01");
                let mut frame = format!("8=FIX.4.4\x019={}\x01{body}", body.len()).into_bytes();
                let sum = frame.iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
                frame.extend(format!("10={sum:03}\x01").bytes());
                stream.write_all(&frame).await.unwrap();
            }
        }
    }
}
