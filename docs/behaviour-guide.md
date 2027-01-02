<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Binance behaviour guide

> The Binance behaviours we had to discover the hard way, in plain words, so you do
> not have to discover them again.

## Who this is for

You are wrapping this client inside a trading platform, a bot or a data pipeline,
and you want to know how Binance actually behaves before you rely on it. The
[README](../README.md) says what the client does; this guide says what the venue
does and what you must do about it.

Most findings come from Binance's own pages, from this client's tests, and from a
small number of USDⓈ-M, COIN-M and Spot Demo sessions recorded in October and
December 2026. Where something was seen only on Demo, or only a few times, the text
says so. Nothing here is a promise about production behaviour.

Prices, fees and profits quoted from a Demo session are stand-ins. They keep what the
text is about, such as the number of decimal places or a difference in the last one.

| Word | Meaning here |
| --- | --- |
| Spot, USDⓈ-M, COIN-M | The three products this guide covers; Convert and Wallet get brief notes, and Margin and Options are not covered |
| Statement | A venue push that states a balance or position (`ACCOUNT_UPDATE`, `outboundAccountPosition`) |
| Fill | One trade on one of your orders, carried in `ORDER_TRADE_UPDATE` or `executionReport` |
| Pool | A rate-limit counter the venue keeps per IP address, shared by every client in your process |

## Connection

### Keys and authentication

| Fact | What to do |
| --- | --- |
| HMAC, RSA and Ed25519 keys all sign REST. WebSocket API session logon needs Ed25519 | Use Ed25519 if you want a logged-on WebSocket API session |
| Error `-2015` covers a bad key, a wrong IP or a missing permission. It does not prove the secret is wrong | Show the operator all three possibilities |
| A cheap signed read proves a key: Spot `GET /api/v3/account` (weight 20, add `omitZeroBalances=true`), USDⓈ-M `GET /fapi/v1/accountConfig` (5), COIN-M `GET /dapi/v1/balance` (1) | Prove the key once at connect, before you open any stream |
| The Spot account reply carries the account `uid`. No signed Futures read we know of returns it | Futures callers must be told the UID; you cannot discover it |
| The Spot `uid` need not match the UID supplied for the same key's USDⓈ-M account, since no Futures read returns one. On Demo (2026-10-16) the Spot `uid` differed from the UID supplied for the USDⓈ-M Demo account on one key. Demo Spot and Futures are separate hosts, and production keys were not compared | Identify a Spot account from its own signed `GET /api/v3/account` reply; do not reuse a Futures UID for it |
| Venue error text can echo URLs, IP addresses or tokens. On REST, the WebSocket API and market-stream controls the client keeps up to 4 KiB of it behind `VenueMessage`, redacted in `Debug` and `Display`. A Spot FIX refusal's `Text (58)` is kept whole as a `SensitiveString`, redacted in `Debug` | Call `expose_sensitive_text()`, or `as_str()` on the FIX field, only when you mean to, and never log or store the result automatically. `VenueMessage::is_truncated()` says when the venue sent more |

### Demo and production

Demo and production are separate hosts with separate rate-limit counters. Demo may
lack features that production has, and its replies can differ: the USDⓈ-M Demo
`testOrder` reply zeroes every field it does not echo (`orderId: 0`, empty symbol).
Pick the hosts with each product's `Environment`; production uses `api`, `fapi` and
`dapi.binance.com`.

The SAPI clients (Wallet, Convert, Margin, Sub Account) have no `Environment`: their configuration
starts at production `api.binance.com`, so point one at Demo with `rest_url`. That
changes only the host: a Demo-pointed SAPI client still shares the process's production
SAPI IP and UID pools unless given its own `budgets`. Seen once on Demo (2026-10-17): `POST /sapi/v1/asset/transfer` (`UMFUTURE_MAIN`, 1 USDT) sent to
`demo-api.binance.com` was answered HTTP 404 with a body that did not decode, which the
client reports as an `Unknown` outcome. Nothing moved: the USDⓈ-M wallet afterwards
equalled the stream's last statement. On 2026-10-17 this own-wallet transfer and its
`ACCOUNT_UPDATE` could not be exercised on Demo; an `Unknown` transfer still needs fresh
wallet evidence before its outcome can be established.

| Product | Demo REST | Demo streams | Demo WebSocket API |
| --- | --- | --- | --- |
| Spot | `demo-api.binance.com` | `demo-stream.binance.com` | `demo-ws-api.binance.com` |
| USDⓈ-M | `demo-fapi.binance.com` | `demo-fstream.binance.com` | `testnet.binancefuture.com/ws-fapi/v1` |
| COIN-M | `demo-dapi.binance.com` | `demo-dstream.binance.com` | `testnet.binancefuture.com/ws-dapi/v1` |

### Rate limits

Binance counts request weight per IP address, not per key, and counts orders per
account. The client keeps one pool per venue (Spot, Futures, Options) and environment
for the whole process, so every client you build shares it. The details are in the README's
[Budgets](../README.md#budgets) section; the parts that surprised us are below.

| Behaviour | What it means for you |
| --- | --- |
| USDⓈ-M and COIN-M share one IP weight counter and one order budget per account | A busy COIN-M reader slows USDⓈ-M trading on the same IP |
| The documented limits are examples. Production `exchangeInfo` stated different figures on 2026-10-11 | Read exchange information once per pool before trusting a limit |
| Every reply's `X-MBX-USED-WEIGHT-1M` states the whole IP's usage, including other processes | A second process on the same IP is seen only through this header, one reply late. Run one process per egress IP if you can |
| A `418` ban can last "from 2 minutes to 3 days" with no end signal | Without `Retry-After` the client refuses every send until you call `release_unknown_ban()` |
| Spot documents `429` with `Retry-After` both for too many requests of an address (`-1003`) and for too many orders of an account (`-1015`) | The first holds every client of the pool. The second holds only the orders of that account, so you can still cancel. See [Order limits](../README.md#order-limits) |
| The `Retry-After` of an order limit is documented for Spot only. The Margin page says that its `429` comes without one, and the Futures, Options and Portfolio Margin pages do not mention the header | A `-1015` without `Retry-After` holds nothing. The client sends your next order as soon as its own order windows have room, so stop placing orders yourself |
| All clients on one pool must share one clock | Give every client of a registry the same `Arc<dyn Clock>`, or they charge different windows |
| Futures order limits are per account, across keys and across USDⓈ-M and COIN-M | Give every config for one account the same `AccountKey`, or each gets its own count and you over-send |
| A full USDⓈ-M account read cost 95 weight on Demo (2026-10-16): Account V3 (5), Balance V3 (5), Position Information V3 (5) and both open-order lists, regular and algo, without a symbol (40 each). The symbol-scoped read cost 7: Position Information V3 (5) and both lists with a symbol (1 each), with no balance read. Both matched the documented weights, so you can price your own read. Polled each second, the full read exhausts the documented 2,400-weight Futures minute, which USDⓈ-M and COIN-M share | Poll the symbol, and take the full read only when you need it, such as at connect or after a gap. The scoped read does not refresh balances, so read them separately. An open-order list is documented at 40 weight unscoped and 1 with a symbol |

#### Weight of successful Spot order requests

Binance charges [no weight](https://developers.binance.com/en/docs/products/spot/CHANGELOG#2026-03-27)
for a successful Spot request that places, cancels or replaces orders or order lists, over REST
and the WebSocket API, and the documented weight for a failed one. The client charges the
documented weight when it sends, and gives it back on success, but never counts less than the
reply states. It keeps the charge in these cases:

- The request failed, its answer was lost or not readable, or the client's clock was not
  readable when the answer came.
- A cancel/replace succeeded only in part. Binance answers it with an error and does not say
  that it is free.
- An amendment left its order open. An amendment is free only
  [when it makes the order expire](https://developers.binance.com/en/docs/products/spot/CHANGELOG#2026-04-02).
  The client takes that from the
  [expiry reason](https://developers.binance.com/en/docs/products/spot/enums#expiry-reasons)
  `EXHAUSTED` in the reply. Without that reason it keeps the charge, so it can count more than
  Binance does. An SBE amend reply has no field for the reason.

FIX messages carry no request weight.

#### How long to wait after a refusal

`retry_after` of an `Error::Admission` is the longest wait over every limit that refused the
attempt: weight, raw requests, orders, connections, an endpoint's own limits, stream control
messages, FIX messages, FIX sessions and a cooldown. After the wait the same attempt fits, unless
another one used the shared limit first, or Binance stated a higher count, a lower limit or a new
cooldown.

Two refusals have no wait that is long enough. Their `retry_after` is only an estimate, so do not
retry on it alone:

- The attempt is larger than a whole window allows, for example because your exit reserve takes
  the whole limit. Lower the reserve or split the request.
- Every FIX session that Binance allows is open. Close one first.

A refused attempt is normally not charged. The exceptions are a WebSocket connection and
`change_position_mode_for_recovery`. The client charges them before it connects, and checks them
again just before the first byte of the request. An attempt refused there keeps its charge,
because the client has already opened a connection to Binance and cannot know what Binance
counted for it. `retry_after` allows for that charge.

### Keeping capacity for exits

You can reserve part of each budget for cancellations, position-reducing orders and
the reads an exit makes first with `set_exit_reserve`, described in the README's
[Reserving capacity for exits](../README.md#reserving-capacity-for-exits). Four
things matter when you wrap it:

1. One owner per shared budget. Replacement is last-write-wins, so two profiles of one
   account that each set their own reserve undo each other.
2. A reserve cannot give back quota that is already spent, and it does not beat a
   venue ban or cooldown.
3. On Futures, and for the UM and CM orders of Portfolio Margin, a sell is not an exit. Only an explicit `reduceOnly=true`,
   `closePosition=true`, a pure cancellation, or an exact hedge-mode close
   (`LONG`+`SELL`, `SHORT`+`BUY`), regular or conditional algo, qualifies.
4. A read is not an exit either. An exit that does not yet know what it holds, such
   as one started before your own state was seeded, must read the open orders and
   positions before it can name a cancel or a close. Call the read's `_for_exit`
   method for those reads: USDⓈ-M and COIN-M open orders, open algo orders and
   position risk, and Spot open orders. Other products have none. The ordinary method is never admitted from
   the reserve, so a busy poller cannot spend it, and an exit that uses the ordinary
   read is refused once the ordinary share is spent, before it can cancel anything.
   These are REST methods. WebSocket API cancels are eligible, but its reads, such as
   Spot `openOrders.status` and Futures `account.position`, have no exit variant, so
   an exit over the WebSocket API reads over REST.

For bounded startup or recovery work, use an explicitly named `_for_recovery`
REST method from the README's [recovery-read list](../README.md#reserving-capacity-for-exits).
This admits only the listed account-evidence and startup metadata reads from the
same reserved capacity; metadata still validates and adopts stated venue limits.
A malformed statement changes no limit and returns `ReadFailed` with typed rate
failure and received response metadata, including safe header counters.
Every native weight, deadline and cooldown still applies, with no wait or retry.
The caller controls the finite recovery workload: a recovery read can consume
capacity an exit would otherwise use. Ordinary polling keeps ordinary admission.

The same section lists a separate closed set of account-stream lifecycle APIs.
Futures start, keepalive and close listen-key controls and Spot's recovery socket
handshake, signed subscribe and unsubscribe may spend reserved capacity. They
retain native mutation uncertainty, costs and cooldowns, and never mutate orders
or balances. Other requests on a recovery socket retain ordinary admission. The
caller still owns stream renewal, driver tasks and joined teardown.

WebSocket connection attempts retain rejected HTTP upgrade status and safe rate
headers. A received `429` cooldown or untimed `418` ban refuses the next attempt
locally, whether ordinary or recovery. A single owned deadline covers name lookup,
TCP, TLS and native upgrade validation; no reconnect or retry is hidden. Setup
rechecks the original admission before writing upgrade bytes. An elapsed charged
quota window or backward clock returns `NotSent` without sending the
upgrade, refunding the original attempt or moving its charge into another window.
A cooldown that arrives during setup returns `Admission`, and its
[wait](#how-long-to-wait-after-a-refusal) allows for the charge that stays.
When the receipt clock fails, the response to an upgrade retains its safe metadata
and reports `RateEvidenceFailed`. A REST or WebSocket API reply still
[gives its request the venue's answer](#replies-without-a-readable-clock). The shared
IP pool refuses later attempts with `ReceiptClockHold` when only receipt timing
is unresolved. `CooldownTimingUnknown` reports an unknown venue hold, including
when it also needs a clock reading. The client leaves counters undated and
anchors any retained relative retry delay only to a fresh reading of the caller's
clock.

### User data streams

| Product | How you receive account events |
| --- | --- |
| Spot | WebSocket API subscription (`userDataStream.subscribe`); the old listen-key REST calls are gone |
| USDⓈ-M, COIN-M | A listen key from `POST /fapi/v1/listenKey` or `/dapi/v1/listenKey`, then a private socket |

- A listen key lapses after 60 minutes without a keepalive. Starting a stream while
  one is active returns the same key and extends it. The client does not renew it
  for you.
- A lapsed key arrives as a `listenKeyExpired` event. Treat everything after it as
  unknown until you have read the account again.
- Closing a key has ended the subscription two recorded ways, and the difference is
  not explained. On USDⓈ-M Demo, on 2026-10-15, one run: after
  `DELETE /fapi/v1/listenKey` no `listenKeyExpired` event arrived, and the socket
  closed about 4 ms after the close reply. On USDⓈ-M Demo and COIN-M Demo, on
  2026-12-06, on the routes this client opens (`/private/ws/<listenKey>` for
  USDⓈ-M, `/ws/<listenKey>` for COIN-M), the venue pushed `listenKeyExpired` 2 to
  6 ms after the close reply, and the socket stayed open — 150 s on USDⓈ-M and 12 s
  on COIN-M. The production venues have not been observed. On the Demo environments
  the event time arrives as a string where the documentation shows a number; the
  client decodes both. Treat either the event or a closed socket as the end of that
  subscription, and do not wait for one when the other has arrived.
- Core trading sockets and Portfolio Margin have a documented 24-hour life.
  The client ends those generations with a gap at the limit. Other Advanced
  products use their own documented lifetime; see the
  [Advanced stream policies](advanced-trading-coverage.md#transport-ownership-and-verification).
- Renewing a key is not continuity. Neither is a new socket: nothing is replayed, and
  events sent while you were away are gone from the stream.

### Socket lifecycle and failure causes

Each socket generation reports `Established`, then source-ordered data and loss
notices, then `Retired`. `RecordLoss { generation, stream, error }` reports a
malformed complete WebSocket message or known event. The same generation keeps accepting
and delivering later messages, unless the malformed message is an SBE reply that
[also ends it](#sbe-replies-that-end-the-generation). There is no acknowledgement or
data-discard gate.
A JSON array or native SBE payload is decoded atomically as one message, so a
malformed member does not produce a partially decoded success.

| Event | What happened | What follows |
| --- | --- | --- |
| `RecordLoss` with malformed JSON, binary or known-event evidence | One complete message could not be decoded | Queued and later messages on the same open generation, or `Gap` and `Retired` after an SBE reply that [also ends it](#sbe-replies-that-end-the-generation) |
| `Gap` with socket close, EOF or transport loss | The connection ended or broke | `Retired`; the caller owns replacement |
| `Gap` with the documented 24-hour lifetime | The socket reached its lifetime | `Retired` |
| `Gap` with pong or incoming-message-budget failure | The connection could not fulfil its control duties | `Retired` |
| `Gap` with authentication, control-answer or correlated-response lifecycle failure | Session or request authority could not be maintained | `Retired`; request ambiguity and rate evidence stay explicit |

When the lost record is an event the client knows, `error` is
`Error::MalformedEvent { kind, field, expected }`: the event kind (for a market
record, the stream kind), the path of the field that failed, such as `a.P[0].iw` or
`b[0][1]`, and the type expected there. `field` is `(event)` when no single field is at
fault. A key that no model names, such as an asset that keys a map, shows as `*`, because
the venue chose it. None of the three holds a wire value, and neither do `Display` and
`Debug`. This
covers user events and market records alike, including the `serverShutdown` notice and
an event whose envelope names no usable `subscriptionId`. Other cases read differently:

- An event kind the client does not know is not a loss. It arrives as `Unknown` with its
  payload.
- A field that no model names is kept with its event, or with the reply that holds it.
  A number in such a field keeps every digit, whatever its size.
- An event that reports an order, a fill, a balance, a liability, a position or a liquidation
  is not lost when only a symbol, an asset, a client order ID or the account alias in it is
  unreadable. It arrives with that [identity as sent](#identities-on-stream-events). So do
  Alpha's list of all tokens with an unreadable token name or contract, and three Stocks market
  events with an unreadable asset code.
- A frame with no known event to name, such as one that is not JSON, reports
  `Error::Gap` with a fixed sentence. An SBE frame that does not decode reports
  `Error::BinaryDecode` with its template and byte offset.
- A reply that the client can match to its API request settles that request with what the
  reply did state, even when the client cannot read all of it. The next table shows how. It
  is not a `RecordLoss`, except for an SBE reply that
  [also ends the generation](#sbe-replies-that-end-the-generation).
- A damaged reply that the client cannot match to its request is a `RecordLoss`. That is text
  that is not JSON, or an SBE frame whose header, status, rate limits or request ID does not
  decode. An unreadable deprecation flag does not prevent the match. A `RecordLoss` that arrives
  while an order is pending can therefore be the answer to that order. The request stays
  pending until its own deadline, or until the generation ends if that is sooner. It then
  fails with `failure: None` and `Outcome::Unknown` for a mutation or `Outcome::ReadFailed`
  for a read. Read the order back from the venue; do not send it again.

An API reply that cannot be fully read fails its request with `Error::Transport`, on time or
late. The error keeps the operation, outcome, caller order IDs, status and rate evidence. A
mutation's outcome is `Unknown`, because a refusal that was not read is not a refusal.

| Reply | `failure` | Generation |
| --- | --- | --- |
| The result does not fit the operation's response type | `ResponseDecodeFailed` | Stays open |
| The SBE envelope decodes and the result inside it does not | `BinaryDecodeFailed` | Stays open, except as [below](#sbe-replies-that-end-the-generation) |
| Neither a result nor an error | `ResponseDecodeFailed` | Ends with a `Gap` |
| No usable status | `ResponseDecodeFailed`, with no `meta` | Ends with a `Gap` |

A reply that ends the generation as the table shows, or because the client cannot use a rate
limit that it states, is also an `Unknown` event with the whole reply, between the answer and
the `Gap`. Do not count it as a second answer. An SBE reply that does not fully decode is a
`RecordLoss` instead. If the client's own rate budget fails as it applies a reply, the request
is still answered and the generation ends, but without a `Gap`: the driver's `run` returns the
error.

A malformed answer to a stream subscribe, unsubscribe or list message also ends the
generation with a `Gap`. So does any JSON message on an SBE connection that does not refuse a
request, an account event included. That message first arrives undecoded as an `Unknown` event.

For these failures and for a REST body that does not decode, `malformed` holds the `field` at
fault, such as `fills[1].price`, and the type `expected` there. `field` is `(reply)` when the
reply as a whole is at fault, for example when it is not complete JSON, and `*` stands for a
key as it does in an event. Neither text holds a value received.

A status 418, and a 429 that states when to retry, hold the IP pool before the request settles,
so no client that shares the pool sends in between. This includes a reply that matches no
request, and an SBE reply whose status decodes when its rate limits or request ID do not. An
SBE reply of either status whose retry timing does not decode holds the pool until you release
it. A reply to a pending request that has no usable status still applies the retry timing it
states, and holds the pool until you release it when that timing cannot be used. Without a
pending request, such a reply holds nothing. A 429 that refused an order for the account's
[order limit](../README.md#order-limits) holds only the orders of that account.

A status 401 with code `-2015` and no request ID says that the API key is no longer valid. It
ends the generation with a `Gap`, in JSON and in SBE.

A record-loss notice does not prove account or depth completeness. Consumers
retain the valid suffix while deciding which authoritative reads they need.

On a market socket, `stream` names the subscription whose record was lost: the
combined-stream name its envelope carried, exactly as received, even when the
envelope had no `data`. A depth consumer can therefore tell which book lost a
frame; whether that book's chain still holds is the consumer's check of the next
diff's `U`, `u` and Futures `pu`, which the client keeps. `stream` is `None` when
there is nothing to attribute: a frame that is not JSON, an envelope without a
string `stream`, a native SBE binary frame, an unenveloped notice, or any
user-data socket, whose envelope name could carry a listen key. Advanced trading
products return the name as a redacted `SensitiveString`, as their `Data` does.
The raw payload is never retained.

| Lost frame | `stream` |
| --- | --- |
| Not JSON, or binary SBE | `None` |
| JSON envelope without a string `stream` | `None` |
| Envelope naming a stream whose `data` is missing or does not decode | `Some(name)` |
| Unenveloped shutdown notice, or any user-data record | `None` |

A `RecordLoss` never names a request. When it is a reply that the client could not match,
the request it answers retains its own deadline and ambiguity rather than receiving an
invented answer.
FIX framing, checksum, header, field, sequence and session failures remain terminal. Messages
that the client had read behind the failed one are still delivered if its frame is sound, because
its length then says where the next one starts. Behind a broken frame there is no speculative
byte resynchronization: everything read behind it is discarded. A FIX text message
whose repeating group does not hold the number of entries it states is lost whole, and so is
any other message that does not decode. `Event::Gap` reports it, and `Event::Retired` follows.
A message that shows a sequence gap is delivered before the `Gap`, whose `Error::FixSequence`
states the number expected and the one received. A session can report more than one `Gap` before
`Retired`. What the client had not read when the session ended is lost too, with or without a
`Gap`.
An unreadable identity or an unknown repeating group does not end the session.
[What a session delivers](core-protocols.md#what-a-session-delivers-and-what-ends-it) lists
each case.

`Error::FixDecode` names the field at fault by its tag and never repeats its value. Its
offset counts from the first byte of the lost message, in FIX text and in FIX SBE:

| Fault | `tag` | `offset` |
| --- | --- | --- |
| A malformed value, or a field where it may not stand | The field's | Where the field starts |
| A required field is missing | The missing field's | Where the message or group entry that lacks it ends |
| A group entry does not open with the field that opens each one, and that field is missing | The missing field's | Where the entry starts |
| A group lacks a count that is required | The count's | Where its first entry starts |
| A group states more entries than follow, or its first entry opens with a field that is not required of it | The count's | Where the count starts |
| The message does not begin with tags 8, 9 and 35 | The first one missing | Where it has to stand |
| The bytes state no readable tag | `None` | Where they start |
| The SBE framing header is wrong | `None` | Where its length or its encoding starts |
| The header is cut short | `None` | The end of the input |

A count that is too low, or an optional one that is missing, leaves a field where it may not
stand. The first entry of a group shows which field opens each one. A later entry without
that field starts at the first field that the entry before it already has. A first entry
without it is read as one that opens with its next required field, so the last entry is then
reported as the one that lacks the field.

An SBE message that does not follow its schema reports `Error::BinaryDecode` instead, which
names the field by its path and does not count the six bytes of the framing header.
A request with a malformed or missing field is refused before sending with
`Error::FixField`, which has the tag and no offset, because no message was read. Where any
of several fields would do, such as `OrderQty (38)` or `CashOrderQty (152)` on a market order,
no single one is missing. That refusal is `Error::Validation`, as is a value out of range or a
combination of fields that the venue does not document. Every other type of order needs
`OrderQty`, so its refusal has tag 38, also when `CashOrderQty` stands in its place. Only the
pending orders of an OPO or OPOCO list state no quantity.

A new event kind the client does not model is not a gap: it arrives as
`UserPayload::Unknown` and the socket keeps going. Do the same in your layer. We once
lost continuity because a consumer treated the documented `TRADE_LITE` event as
unsupported and turned it into a gap.

Message ceilings: Spot sockets accept 5 incoming messages a second, Futures 10, and
pongs count. The client keeps the last slot for a pong, so you can send at most four
control messages a second on Spot and nine on Futures. A message past that is
refused unsent with a retry delay.

On REST, an HTTP `200` does not mean the reply arrived. We saw a USDⓈ-M listing fail
after about ten seconds with status `200` while a later read succeeded. Since
[#128](https://github.com/SharurTrading/binance-rs/pull/128) the error's
`TransportFailure` says which step failed: headers, rate evidence, body read, decode
or response model.

A reply outside `2xx` is accepted up to 1 MiB. A longer one is `ResponseBodyTooLarge`: the
client keeps its status and rate headers, drops the body and takes no verdict from it, so
an order sent that way is `Unknown`. The bound is that high because a partly successful
Spot cancel/replace answers `409` with the new order's response, which can list every fill
when the new order uses the `FULL` response type.
[Binance documents](https://developers.binance.com/en/docs/products/spot/rest-api) `FULL` as
the default for `MARKET` and `LIMIT` orders and `ACK` for the rest. Its `409` example shows
no fills, and we have not recorded such a reply. Each leg of that reply keeps the client
order ID the venue returned, unless it is over 4 KiB: then `client_order_id_omitted` is set
and an acknowledged leg is `Unknown`. Query by the ID you sent.

#### Replies without a readable clock

If the client cannot read its clock when a REST reply arrives, the call still returns what the
reply says: an accepted order, a refusal with its code, or both legs of a cancel-replace. A body
that is lost or cannot be decoded fails as it does with a readable clock. The IP pool is held
before the body is read. The counters are in the answer and are not charged to a window, and a
successful request keeps its whole weight. A `Retry-After` starts when the client next reads its
clock for a request on the pool, or for a request of the same account if it came with an
[order limit](../README.md#order-limits). That request can be a cancel or a read, and it starts
the wait even if it is refused.

If the client cannot read its clock when a WebSocket API reply to a pending request arrives,
the request still gets what the reply says, on time or late, in JSON and in SBE:

- An accepted order is a normal `Response`, and a refusal is `Error::Venue` with its code and
  outcome. A reply that cannot be fully read fails as the table above shows.
- The status, the counters, the stated weight limit per minute and the caller order IDs are in
  `meta`, or in the `VenueFailure`. Stated order limits are not: only their counters are. A
  reply without a usable status has no `meta`.
- A retry deadline is reported as `retry_after_unusable`, because the client measures the wait
  from its own clock. The deadline itself is in the `Unknown` event described below. If it is
  later than the time at which the request was admitted, the pool still waits for it after you
  release the clock hold, or only the orders of the account if it came with an
  [order limit](../README.md#order-limits). Any other deadline adds a hold that stands until you release it.
- The IP pool is held before the answer is delivered, so the next send by any client of the
  pool is refused.
- The client still adopts the limits that a reply with a usable status states: the weight limit
  for every client of the pool, and the order limits for every client of the same account
  owner. If one of them is malformed, it adopts none.
- The counters are not charged to a window.
- A successful Spot order request keeps the weight that it was charged when it was sent. With a
  readable clock the client gives that weight back, as
  [Weight of successful Spot order requests](#weight-of-successful-spot-order-requests)
  describes.
- After the answer, the whole reply is also an `Unknown` event, and the generation ends with a
  `Gap`. An SBE reply that does not fully decode is a `RecordLoss` instead, which does not state
  a retry deadline.

#### SBE replies that end the generation

An SBE reply that does not fully decode is also a `RecordLoss`, followed by a `Gap` and
`Retired`, in these cases:

- It reports the revoked API key described above.
- It answers a pending request, and the client cannot read its clock or cannot use a rate
  limit that the reply states. The request still fails with `BinaryDecodeFailed`, before the
  `RecordLoss`.

### Shutdown

1. Call `close()` on the handle.
2. Keep receiving events until `Retired`.
3. Join the driver task you own.

Do not drop the event receiver first. The driver then cannot deliver its final
events, ends with `Closed`, and anything still queued is lost. If the socket already retired itself after a gap,
`close()` returns `Closed`. That is expected once you have drained `Retired` and the
driver joined without error. REST needs no logout.

## Data

### Exchange information and filters

| Fact | Detail |
| --- | --- |
| Tick size | `PRICE_FILTER.tickSize`. Precision digits such as `pricePrecision` are not tick sizes |
| Quantity step | `LOT_SIZE.stepSize`. `minQty` can be zero, which is a valid lower bound |
| Market orders | Have their own `MARKET_LOT_SIZE` bounds |
| Notional | Futures `MIN_NOTIONAL`; Spot `NOTIONAL`, else `MIN_NOTIONAL` |
| Zero bounds | A `minPrice` or `maxPrice` of zero means no bound, not a bound at zero |
| Margin rates | `requiredMarginPercent` and `maintMarginPercent` are percentages; divide by 100 |
| Fees | No listing row states a commission; read the commission-rate endpoint |
| Precision seen | USDⓈ-M Demo ticks went down to `0.00000001` (eight places) on 2026-10-13; all fit `Decimal` |
| Pending contract | A futures listing can include a contract in `PENDING_TRADING`, not yet tradable, whose `PRICE_FILTER.tickSize` is `"0"`. We saw it once: USDⓈ-M Demo's `ELSAUSDT`, inspected on 2026-10-17. Whether other pending contracts, or a production listing, carry zero filters is not recorded. A zero tick is no tick: a row like that cannot be priced, so read the listing again once it trades |

The minimum order quantity moves with the price, because the notional filter is in
quote currency. Work it out from the current price and the filter immediately before
you send. A minimum we derived one day was too small the next.

### Symbols and contract types

- Dated futures on USDⓈ-M and COIN-M are named `<PAIR>_<YYMMDD>` after their UTC
  delivery date (`BTCUSDT_261225`, `BTCUSD_261225`). A USDⓈ-M perpetual keeps the
  plain pair (`BTCUSDT`); a COIN-M perpetual is spelled `<PAIR>_PERP`
  (`BTCUSD_PERP`). A name alone tells a perpetual from a dated contract, but not a
  weekly from a monthly or a quarterly: only the listing row's `contractType` says.
- Two weekly contracts can deliver in one month. Binance documents no delivery day
  for monthlies, so a monthly and a quarterly could share a month.
- Demo listing rows carry `contractType` values that no page lists: `CURRENT_WEEK` and
  `NEXT_WEEK` on USDⓈ-M, and a space-spelled `CURRENT_QUARTER DELIVERING` on both
  markets. The client names these; any other unlisted value stays `Unknown` with the
  exact text ([evidence](enumeration-coverage.md#futures-contract-types-and-statuses)).
- `PERPETUAL_DELIVERING` is a perpetual being delisted. Its `deliveryDate` has no
  documented meaning; do not read it as an expiry.
- The English pages list the statuses `PRE_SETTLE`, `TRADING_HALT` and
  `TRADING_CANCEL_ONLY` without explaining them. The
  [Chinese USDⓈ-M page](https://developers.binance.com/zh-CN/docs/products/derivatives-trading-usds-futures/common-definition)
  gives each only a short label: 预结算 (pre-settlement), 交易暂停 (trading paused) and
  只挂单 (place orders only). The last says the opposite of its name, and the
  [Chinese COIN-M page](https://developers.binance.com/zh-CN/docs/products/derivatives-trading-coin-futures/common-definition)
  has the same label, so what `TRADING_CANCEL_ONLY` allows is unconfirmed.
- USDⓈ-M Demo listed one contract in `PRE_SETTLE` and one in `TRADING_HALT` on
  2026-12-12 and again on 2027-01-01. We have not seen `TRADING_CANCEL_ONLY`.
- `!contractInfo` sends both futures markets' rows on either market's stream. Read `st`
  before you use a row: 1 is USDⓈ-M, 2 is COIN-M ([notice](#sources)). A USDⓈ-M row on
  the COIN-M stream can carry a type or status that no COIN-M page lists, such as
  `TRADIFI_PERPETUAL` or `SETTLING`.
- Binance documents no roll notice. `!contractInfo` pushes listings, settlements and
  bracket changes; whether it pushes a quarterly roll is unknown. Re-read the listing
  to see a roll.

### Prices and quantities

- Prices are signed. A level, settlement or strike can be zero or negative; keep it.
- A depth level is one price and one quantity. An event with any other level is a
  `RecordLoss` that names the level, and none of that event's levels are delivered.
- Futures depth quantities are absolute, so the client refuses a negative one. Spot
  states no such rule, so the client keeps the sign and leaves the decision to you.
- The Spot reference price `r` need not sit on the tick, and `null` means there is no
  reference price at that moment. It is not zero.
- USDⓈ-M aggregate quantity `q` includes Retail Price Improvement trades; `nq`
  excludes them.

### Time fields

| Event | Times it carries |
| --- | --- |
| Spot `trade`, Futures `aggTrade` | `T`, the trade time |
| Spot `bookTicker` | None. Use your own receipt clock |
| Futures `bookTicker` | `T` and update id `u` |
| Spot diff depth | `E` only |
| Futures diff depth | `E` and `T`; use `T` |
| Depth snapshot | Futures replies carry `T`; Spot replies carry no time |
| Kline | Open time; the close time is the last included millisecond (`...999`) |
| Mark price | `E` |
| User events | `E` (event) and `T` (transaction); see [Event order](#event-order-statements-and-fills) |

Klines are UTC. Days open at 00:00 UTC and weeks on Monday 00:00 UTC (documented).
Months opened on the first UTC day in every sample we read, but no page says so.
Spot klines accept a `timeZone` parameter; leave it out to stay on UTC. A live kline
is closed only when `k.x` is true.

### Depth books

The client keeps update ids and exact levels but builds no book. Spot and Futures
use different joining rules, so do not share one routine between them.

| Step | Spot | Futures |
| --- | --- | --- |
| Discard buffered events | Final id `u` at or before `lastUpdateId` | `u` before `lastUpdateId` |
| First kept event | `U` at most `lastUpdateId + 1` | `U` at most `lastUpdateId`, and `u` at least |
| Each next event | `U` at most the book's id + 1 | `pu` equals the previous event's `u` |
| Extra check | Re-fetch if the snapshot is older than the first buffered event | — |

A 1,000-level snapshot costs 50 weight on Spot and 20 on Futures. Spot snapshots reach
7,500 levels a side, at weight 500. Levels deeper than the snapshot appear once they
change.

### Trades and history

| Question | Spot | USDⓈ-M and COIN-M |
| --- | --- | --- |
| Live prints | Individual trades (`trade`) | Aggregates only (`aggTrade`); no individual-trade stream |
| What an aggregate groups | Fills of one taker order at one time and price | Market trades within 100 ms at one price on one taking side |
| `aggTrades` by time | `startTime` alone works, any age | Only the past 48 hours; with both `startTime` and `endTime`, under one hour, which the client checks |
| Individual history | `historicalTrades`, 1,000 a page, no key needed | `historicalTrades`, 500 a page, weight 200, key header required, last "one month" only |
| Left out | — | Insurance-fund and ADL trades, from both live and history |

Trade ids rise with time within a symbol, and an aggregate's `f` and `l` are the
first and last individual trade ids it covers. That lets you join history to a live
feed by trade id with no double counting: note the first live `f`, keep history below
it, take live from it.

Past 48 hours on Futures there is no index from time to trade id. You must search the
id space page by page, and each page costs 200 weight, so a deep search can spend
more than a minute's budget.

When a history page is full, the next page can repeat or skip prints that share the
last millisecond. Drop the newest millisecond from a full page and ask again from it.

## Execution

### Order types and modes

| Topic | Behaviour |
| --- | --- |
| Client order ids | The client requires `newClientOrderId` on every new order on USDⓈ-M, COIN-M and Spot, and `clientAlgoId` on every new algo order on USDⓈ-M and COIN-M (Spot has no algo orders), although the venue treats both as optional (documented). A Spot order list needs `listClientOrderId` and a client id for each leg, and a Spot [amendment](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-amend-keep-priority) needs `newClientOrderId`, which becomes the id of the order. Keep your own and query by it later |
| Ids of Spot cancels | A cancel can have an id of its own: `newClientOrderId` on an order or an [order list](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#delete-order-list), and `cancelNewClientOrderId` on a [cancel-replace](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-cancel-replace). It is optional. Without it the request goes out without one and Binance generates it, so the reply states an id you did not send. An error then names the order or list you asked to cancel and, on a cancel-replace, also the new order by its `newClientOrderId`. Only the id of the cancel is missing. FIX is the exception: the client requires `CancelClOrdID` on a [cancel-replace](core-protocols.md#fix-sessions-and-execution-evidence) |
| USDⓈ-M conditional orders | Stop, take-profit and trailing orders go to the algo endpoint (`/fapi/v1/algoOrder`) with `clientAlgoId`. Regular `newOrder` takes only `LIMIT` and `MARKET` |
| Two namespaces | Regular and algo orders have separate ids and open-order lists, and separate cancel-all calls. Check both lists before you call an account clear |
| COIN-M conditional orders | The client offers `new_algo_order`, `cancel_algo_order` (one order), `query_algo_order` (one order, by `algoId` or `clientAlgoId`), `open_algo_orders` and `query_all_algo_orders` (history). `cancel_all_algo_open_orders` cancels all of them on one symbol, and its reply names none ([what it proves](#conditional-orders-and-cancel-all)). The WebSocket API places and cancels one order with `new_algo_order` and `cancel_algo_order`. Both cancels are admitted from the exit reserve |
| Post-only | Futures `GTX`; Spot uses order type `LIMIT_MAKER` instead of a time in force |
| GTD | USDⓈ-M only: no COIN-M order page lists it, so the client refuses it there. Expiry must be more than 600 seconds after venue time; the client rechecks just before sending |
| GTC lifetime | Futures GTC orders live one calendar year ([2024-04-09 change log](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/change-log#2024-04-09)) |
| `RPI` | A USDⓈ-M time in force open only to approved accounts |
| Futures batches | At most five orders to place or modify, and ten to cancel. A cancel names either order ids or client order ids, [not both](coverage.md#batch-cancels). Each member succeeds, fails or stays unknown on its own; never replay the whole batch |
| Spot amend | Only reduces quantity ([keep priority](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/order_amend_keep_priority.md)) |
| Self-trade prevention | Futures modes and defaults are per product; Spot reads them per symbol from exchange information. A missing reported mode is unknown, not `NONE` |

### One-way and hedge mode

| | One-way | Hedge |
| --- | --- | --- |
| `positionSide` | `BOTH` | `LONG` or `SHORT` on orders; COIN-M position and account reads also list a `BOTH` row per symbol ([Reading account state](#reading-account-state)) |
| How to close | `reduceOnly=true` on the opposite side | `LONG`+`SELL` or `SHORT`+`BUY`; `reduceOnly` is forbidden and the client refuses it |
| `closePosition=true` | Cannot be combined with `quantity` or `reduceOnly` | Same, and the client refuses a `BUY` on the `LONG` side and a `SELL` on the `SHORT` side |

Since the CM migration, USDⓈ-M and COIN-M share one position-mode setting: changing
it on one flips both.

Seen once in hedge mode on USDⓈ-M Demo (`BTCUSDT`, 2026-10-17): LONG 0.0007 and SHORT
0.0007 opened, SHORT closed, then LONG closed, with `MARKET` orders.

| Fact | What to do |
| --- | --- |
| Each `ACCOUNT_UPDATE` carried one position row, for the side that order changed; the closed side was stated at `pa` 0 | Key a statement by symbol and `positionSide`; a push says nothing of the other side |
| No `ACCOUNT_UPDATE` on the stream carried a `BOTH` row, flat or not, unlike COIN-M's hedge-mode position and account reads ([Reading account state](#reading-account-state)) | Do not wait for a `BOTH` row on the stream in hedge mode |
| The closes were sent without `reduceOnly`, which hedge mode forbids, and their `ORDER_TRADE_UPDATE` rows came back with `R` true | Read `R` as stated; do not infer from it that you sent `reduceOnly` |
| Each statement's `T` equalled its fill's and arrived before it, as in one-way mode | Place statements by `T` ([Event order](#event-order-statements-and-fills)) |

Futures have no close request. In one-way mode a close is a `reduceOnly` order, so a
refused close there is a refused `reduceOnly` order. We recorded none. In the client's
copies of Binance's documented USDⓈ-M and COIN-M REST response samples, the only
reduce-only refusal is `-2022` `ReduceOnly Order is rejected.`, a failed member of a
batch order (on Spot, the client's tests use `-2022` for a failed cancel-replace, which
is not a reduce-only refusal). The client's copies of the USDⓈ-M user-data-stream samples
also show a conditional order cancelled with `rm` `Reduce Only reject` in an
`ALGO_UPDATE`. Neither says anything about the position. Do not read either as "the
position is already flat": read the position, from the stream's statement or Position
Information, before you decide what the account holds.

### Conditional orders and cancel-all

Seen on Demo on 2026-10-16: USDⓈ-M in one-way mode on `BTCUSDT`, and Spot. The COIN-M
cancel-all row is documented, not seen.

| Fact | What to do |
| --- | --- |
| A resting `STOP_MARKET` sent with `reduceOnly=true` and a quantity equal to the whole position was not cancelled when another order closed the position. It stayed working on the flat position for the 30 seconds we watched, until we cancelled it. A `closePosition=true` stop was not recorded | After any close that did not go through the protective order, cancel the protection yourself, then read the algo open-order list |
| `ALGO_UPDATE` arrived on the USDⓈ-M user stream when a conditional order was placed and when it was cancelled. We recorded no other transition (trigger, expiry or trigger reject), and whether an `ORDER_TRADE_UPDATE` also arrived for the placement or the cancel is not recorded | Handle it as its own event: it arrives as `UserPayload::AlgoUpdate` on USDⓈ-M and on COIN-M, where Demo pushed it for a placement on 2026-12-12 |
| USDⓈ-M `DELETE /fapi/v1/allOpenOrders` and `DELETE /fapi/v1/algoOpenOrders` each answer `{"code":200,"msg":...}` with no order list. The cancellations show only on the user stream | Keep the stream open across the call and take the cancellations from it, then read both open-order lists and the position. Two empty lists do not show that an order was cancelled: one that [triggered](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams#event-algo-order-update) or filled first can be in neither |
| COIN-M [`DELETE /dapi/v1/algoOpenOrders`](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#cancel-all-algo-open-orders) is documented to answer `{"code":200,"msg":...}` and nothing else. It has not been recorded | Read the reply as "the venue accepted the request". It does not prove which orders were cancelled, that any was open, that none is open now, or that none triggered first. It says nothing about regular orders, other symbols or the position. Take each order's status from `ALGO_UPDATE`, read `open_algo_orders_for_exit` and `current_all_open_orders_for_exit`, then read `position_information_for_exit` with the symbol's `pair` or `marginAsset`, because a read with neither [may leave out a contract that is not in `TRADING` status](#reading-account-state). Two empty lists do not show that a stop was cancelled: one that [triggered and filled](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams#event-algo-order-update) (`FINISHED`) is in neither, and it changed the position. For an order with no `CANCELED` event, read `query_algo_order` by its id. Without an id, read `query_all_algo_orders`, which [covers only the latest seven days](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#query-all-algo-orders) unless you send `startTime` and `endTime` (less than seven days per request) and returns 500 orders unless `limit` asks for up to 1000. Not finding the order proves nothing: both queries also leave out an order created over 90 days ago, and one that ended `CANCELED` or `EXPIRED` without a fill and was created over three days ago. Neither draws on the exit reserve. After a timeout or a lost reply the outcome is `Unknown` and the client does not send again: make the same reads, the position included, before you do |
| Spot `DELETE /api/v3/openOrders` answers with cancelled orders and one entry for each cancelled order list. A list entry carries no `orderId` | Match `BatchResult::Success` as `DeleteOpenOrdersResponseItem::Order` or `OrderList`. List receipts retain their member orders and reports. Unknown future or malformed members remain `BatchResult::Unknown`; resolve those members with venue reads |
| Spot WebSocket API `openOrders.cancelAll` answers with the same two kinds of entry | Match `OpenOrdersCancelAllResponseItem::Order` or `OrderList` inside each successful batch member. Keep failures and unknown receipts alongside the known receipts |

### Event order: statements and fills

On the USDⓈ-M user stream, a fill produces a compact `TRADE_LITE`, a balance and
position statement (`ACCOUNT_UPDATE`) and the full fill (`ORDER_TRADE_UPDATE`).

> [!IMPORTANT]
> In every USDⓈ-M and COIN-M Demo sample we recorded (2026-10-13 to 2026-10-17), the
> statement arrived before its full fill, by under two milliseconds (0.2 to 1.7 ms as
> received, over the 27 pairs counted below). This is a small Demo sample, not a guarantee: do
> not depend on either order or on a bound for the gap.

What held in every sample:

- Across the 25 USDⓈ-M statement and fill pairs we recorded, the statement's
  transaction time `T` equalled its fill's in 21 and was one millisecond after the
  fill's in the other four (two on 2026-10-13, two on 2026-10-14). It was never before
  the fill's. Their event time `E` matched in all 25. The two COIN-M pairs
  (`BTCUSD_PERP`, 2026-10-17) had the same shape: `T` one millisecond after the entry's
  fill and equal to the exit's, `E` matching, the statement first by 0.38 and 0.31 ms.
- A statement covered every fill stamped at or before its own `T`. Place statements
  by `T`, not by the order they arrive in.
- One market order filled in two parts. Both parts had the same `E` and `T` but
  distinct trade ids `t`, prices and fees. Deduplicate by trade id, never by time.
- `TRADE_LITE` arrived earlier still. It has no fee and no realised PnL, so book
  money only from `ORDER_TRADE_UPDATE`, and do not count the same trade twice.

COIN-M has `ACCOUNT_UPDATE` and `ORDER_TRADE_UPDATE` but no `TRADE_LITE`, and its user
events name the account by its alias in a root `i` field, which USDⓈ-M's do not. One
COIN-M round trip is recorded (2026-10-17), so partial fills and bursts are not.

Spot has no positions. Seen once on Spot Demo (`BTCUSDT`, a market buy and sell,
2026-10-17): each order's `executionReport` `NEW`, then its `TRADE`, arrived before one
`outboundAccountPosition`, and within each leg the report's `E` and `T` and the push's
`E` and `u` were the same millisecond. The push listed the leg's base and quote asset and
BNB at zero, which had not changed, but not the rest of the wallet: it never replaces your
whole balance list.

### Identities on stream events

An event that reports an order, a fill, a balance, a liability, a position or a liquidation
can be the only push that does. Its symbols, assets and client order IDs are therefore
`StatedIdentity` values: one that the type refuses is `Unreadable`, holds the value as sent,
and the rest of the event arrives with it. The table lists every such field, and the few on
Stocks and Alpha market events that are kept for the reason given there.

| Product | Identities kept as sent |
| --- | --- |
| [USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams), [COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams) | `ORDER_TRADE_UPDATE` (`s`, `c`, `N`), `TRADE_LITE` (`s`, `c`; USDⓈ-M only), `ALGO_UPDATE` (`s`, `caid`), `CONDITIONAL_ORDER_TRIGGER_REJECT` (`s`), `ACCOUNT_UPDATE` (each balance's `a`, each position's `s`, and `S`, the symbol of a funding fee), `MARGIN_CALL` (each position's `s`), the liquidation streams' `forceOrder` (`s`, and the pair `ps` where the stream states one), and `ma` on position rows and on COIN-M order rows |
| [Portfolio Margin](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/user-data-streams) | `ORDER_TRADE_UPDATE` (`s`, `c`, `N`), `CONDITIONAL_ORDER_TRADE_UPDATE` (`s`, `c`), `ALGO_UPDATE` (`s`, `caid`), `executionReport` (`s`, `c`, `C`, `N`, `Cs`), `ACCOUNT_UPDATE` (each balance's `a`, each position's `s`, and `S`, the symbol of a funding fee), `outboundAccountPosition`, `balanceUpdate`, `liabilityChange` (`a`) |
| [Options](https://developers.binance.com/en/docs/products/derivatives-trading-options/user-data-streams) | `ORDER_TRADE_UPDATE` (`s`, `c`, `N`), `BALANCE_POSITION_UPDATE` (each balance's `a`, each position's `s`) |
| [Spot](https://developers.binance.com/en/docs/products/spot/user-data-stream) | `executionReport` (`s`, `c`, `C`, `N`, `Cs`), `listStatus` (`s`, `C`, and each order's `s` and `c`), `outboundAccountPosition`, `balanceUpdate`, `externalLockUpdate` (`a`) |
| Margin ([trades](https://developers.binance.com/en/docs/products/margin-trading/trade-data-stream), [risk](https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream)) | `executionReport` and `listStatus` as on Spot, `outboundAccountPosition`, `balanceUpdate`, `USER_LIABILITY_CHANGE`, `liabilityChange` (`a`) |
| [Stocks](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/ws-streams/user-streams#order-report-stream) | `orderReport` (`ai`, `b`, `q`), and the internal asset code, which Binance marks as [reference only](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/ws-streams/market-streams), of `price` (each rate's `ac`), `tradability` and `tradingStatus` (`assetCode`) |
| [Alpha](https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/ws-streams) | `tickerList` (each token's `s` and `ca`): one push lists every token, and a token's name and contract are not Binance's choice |

A Spot FIX message keeps its identities in the same way, as `Value::Unreadable`;
[what a session delivers](core-protocols.md#what-a-session-delivers-and-what-ends-it) lists the
fields.

Every other symbol and asset on an event, such as the symbol of a price, a depth update or a
leverage change, is a `Symbol` or an `Asset`, and one that the type refuses makes the event a
`RecordLoss` that names the field. Portfolio Margin Pro's events carry none of these
identities: their `s` is a risk level. On a Stocks `orderReport`, `s` is the order's status.

The account alias `i` of COIN-M's `ACCOUNT_UPDATE`, `MARGIN_CALL` and `ORDER_TRADE_UPDATE`, and
of Portfolio Margin's `ACCOUNT_UPDATE` and `ORDER_TRADE_UPDATE`, is kept as sent too. Binance
[documents it](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams)
as text without a grammar, and Portfolio Margin
[shows it empty](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/ws-streams)
for UM, so any text is `Named` and only other JSON is `Unreadable`. The `accountAlias` of the
USDⓈ-M and COIN-M balance replies, over REST and the WebSocket API, is kept the same way.

An Alpha stream states a token's contract `ca` as `address@chain`, which is a `TokenContract`. On
a contract's candle it is refused like the symbol of any other price. The
[token list](https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/rest-api/market-data#token-list)
read over REST also keeps each token's `symbol` as sent. It states a `contractAddress` without a
chain, as Wallet's
[coin list](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#all-coins-information)
does. Neither page gives an address a grammar, so any text is `Named` there as well.

Order ids are plain numbers, with two exceptions that are plain text: the order id `i` of a
Stocks `orderReport`, and `ai` on the `ALGO_UPDATE` of
[USDⓈ-M](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams),
[COIN-M](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams) and
[Portfolio Margin](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/ws-streams).
There `ai` is the id of the ordinary order that exists once the algo order has triggered. The
pages' examples, each of a cancelled algo order, show it empty. An order id of the wrong JSON
type makes its event a `RecordLoss`.

`Symbol` and `Asset` refuse an empty value and control characters, and so do the client
order IDs of Spot and Margin. Options symbols and client order IDs also refuse spaces. On
Futures and Portfolio Margin, `ClientOrderId` takes the 1 to 36 characters that a request
may carry: `A-Z a-z 0-9 . - _ : /`. That is a rule for requests. An order event can carry an
id that the venue made, such as `adl_autoclose`, or one that another client chose.

These replies keep an asset as sent too, because one that the type refuses would cost the whole
account, list or answer:

- the account and balance replies that list assets: those of Spot, USDⓈ-M, COIN-M, Options,
  Portfolio Margin and Portfolio Margin Pro, Margin's
  [cross account](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-cross-margin-account-details),
  a sub-account's [Spot assets](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#query-sub-account-assets-asset-management)
  and [Futures accounts](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#get-detail-on-sub-accounts-futures-account-v2),
  and Wallet's [daily snapshot](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#daily-account-snapshot),
  [user assets](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#user-asset),
  [funding wallet](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#funding-wallet),
  [P2P wallet](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#p2p-funds-wallet),
  [wallet balances](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-wallet-balance) and
  [coin list](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#all-coins-information),
  which states your balance of each coin: there the `coin` of each network is kept as well;
- the margin asset of each USDⓈ-M position and the quote asset of each
  [Options position](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/rest-api/trade#option-position-information);
- the other statements of what you owe or hold whose requests cannot choose that asset: Margin's
  [liquidation loan](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-liquidation-loan)
  and [small liabilities](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#get-small-liability-exchange-coin-list),
  Portfolio Margin Pro's [bankruptcy loan](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/account#query-portfolio-margin-pro-bankruptcy-loan-amount),
  and Wallet's dust that can be converted, [to any asset](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-convertible-assets)
  or [to BNB](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-assets-that-can-be-converted-into-bnb).
  The `targetAsset` of the first dust request is the asset to receive, and filters nothing;
- the exchange information of [USDⓈ-M](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#exchange-information),
  [COIN-M](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/market-data#exchange-information),
  [Options](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/rest-api/market-data#exchange-information)
  and [Alpha](https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/rest-api/market-data#get-exchange-info),
  which cannot be asked for one contract;
- Margin's [lists of assets](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/market-data#get-all-margin-assets):
  all margin assets, the collateral ratios, the risk-based liquidation ratios, the listing and
  delisting schedules and the restricted assets;
- the other listings whose requests can name neither an asset nor a contract: Convert's
  [precision of each asset](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/market-data#query-order-quantity-precision-per-asset)
  and [open limit orders](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#query-limit-open-orders),
  Copy Trading's [lead symbols](https://developers.binance.com/en/docs/catalog/advanced-trading-copy-trading/api/rest-api/future-copy-trading#get-futures-lead-trading-symbol-whitelist),
  Portfolio Margin Pro's [leverage](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/market-data#get-portfolio-margin-asset-leverage)
  and three [collateral rate](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/market-data#portfolio-margin-collateral-rate)
  lists, the [tokenized assets](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/market-data#tokenized-assets)
  and [open orders](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/trade#current-open-orders)
  of Stocks, and Wallet's [asset tags](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-spot-asset-tags);
- the histories whose requests can name neither, so no filter by asset or contract could
  leave the odd row out:
  Convert's [trades](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#get-convert-trade-history),
  Margin's [liquidation loan repayments](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-liquidation-loan-repay-history)
  and [small liability exchanges](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#get-small-liability-exchange-history),
  Portfolio Margin's [automatic exchanges of a negative balance](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-user-negative-balance-auto-exchange-record),
  Portfolio Margin Pro's [bankruptcy loan repayments](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/account#query-portfolio-margin-pro-bankruptcy-loan-repay-history),
  the sub-orders of a [Futures](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api/future-algo#query-sub-orders-future-algo)
  or [Spot](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api/spot-algo#query-sub-orders-spot-algo) algo order,
  the [tokenized conversions](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/tokenized#tokenized-convert-history) of Stocks and its corporate actions
  for [equities](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/tokenized#corporate-action-records)
  and [bStocks](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/tokenized#bstocks-corporate-action-records),
  a master account's [universal transfers](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#query-universal-transfer-history),
  and Wallet's [dust log](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dustlog)
  and [universal transfers](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-universal-transfer-history),
  whose request names a contract only for an isolated margin account;
- the answers to a repayment, a manual liquidation and a dust conversion, because the venue has
  answered the request by then and refusing the reply would hide what it says: `asset` and
  `specifyRepayAssets` of Portfolio Margin's
  [`margin/repay-debt`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#margin-account-repay-debt),
  `asset` of Margin's [liquidation loan repayment](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#liquidation-loan-repay),
  `asset` and `liabilityAsset` of its [manual liquidation](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-manual-liquidation),
  and each `fromAsset` of Wallet's [dust transfer](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-transfer)
  and [dust conversion](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-convert).
  An `Ok` is not yet a settled debt. Read `status` of a liquidation loan repayment: it can still
  be `PENDING`, and the [repayment history](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-liquidation-loan-repay-history)
  lists it by the same `repayId`. Read `success` of `margin/repay-debt`.

Apart from the account alias and the contract address described above, only assets are kept this
way. Another identity in these replies, such as the symbol of an Options position or the
`network` of a coin, still refuses the reply when its type refuses it.

Any other reply, such as a page of one contract's trades, is refused for such an asset, and the
error names the field. So is the answer to a new order, which leaves its outcome
[`Unknown`](#unknown-outcomes-and-cancels): query the order with your client order id. The
exceptions are:

- Alpha's token list, described above;
- a batch, which keeps the member as `BatchResult::Unknown`;
- a Spot cancel-replace, over [REST](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade#order-cancel-replace)
  and the [WebSocket API](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/trade#order-cancel-replace).
  The call returns `Ok`, and no error names the field. A new order whose fill has such a
  `commissionAsset` is `BatchResult::Unknown` in `new_order_response`, as sent, and the
  cancelled leg and both results arrive as stated. The new order can exist: query it with your
  client order id before you send another;
- Margin's [isolated accounts](margin-coverage.md), where only the account with that asset is
  unreadable.

Margin's [available inventory](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/market-data#query-margin-available-inventory)
has no filter by asset either, but it is a map whose keys are the assets, and a name that is no
`Asset` refuses it.

`named()` returns the validated identity, or `None` for an `Unreadable` one. Treat `None` as
an order you cannot match by that field, not as an order without one: book the fill by its
order id `i` and trade id `t`. An order event that leaves out an identity its model requires
is still a `RecordLoss`.

On an account, balance or history row, `None` is an amount in an asset you cannot name, not an
asset you do not hold: keep the row apart, and add it to no other asset.

An `executionReport` requires neither `c` nor `C`. `c` is `None` when the venue sends `null`,
which [it does](spot-coinm-coverage.md#provenance) for the side of an OCO that it ends
itself, and also when the report leaves `c` out; the two read the same. Binance documents
`C` as the ID of the order being cancelled, and its examples of other reports show it empty:
an empty or absent `C` is `None`.

### Fees, PnL and balances

| Field | Meaning |
| --- | --- |
| `n`, `N` | The fill's commission and its asset; the asset can differ from the pair's. The pages of the [Margin](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/ws-streams/~schemas#executionreport) and [Portfolio Margin](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/ws-streams/~schemas#executionreport) `executionReport` print `N` as the text `"null"` when there is no commission, so the client reads that text there as `None`, like a null. It reads any other spelling, such as `NULL`, as an asset |
| `rp` | Realised PnL the venue states for that fill |
| `ep` | Entry price in the position statement. It was rounded to eight places in our samples (see [Entry price precision](#entry-price-precision)), so work out averages from the fills yourself |
| `wb` | Wallet balance in the statement |
| `ma` | Margin asset of a position row in the statement, typed as `ma` on `AccountUpdateEventAUpperPItem` in both futures markets. It was `USDT` in all 19 USDⓈ-M Demo position rows we recorded (2026-10-13 to 2026-10-16) and `BTC` on the COIN-M capture of 2026-10-11 ([#144](https://github.com/SharurTrading/binance-rs/issues/144)) |

USDⓈ-M `ORDER_TRADE_UPDATE` carries no margin asset. `N` is the commission's asset,
which can differ from the contract's, and `rp` names no currency: it is in the
contract's margin asset. These USDⓈ-M payloads state that asset, and we recorded each:

- the listing row (`marginAsset`);
- each position row of an `ACCOUNT_UPDATE` (`ma`, see the table above);
- each Position Information V3 row (`marginAsset`);
- each `userTrades` row (`marginAsset`).

The client's Account V3 position row has no margin asset field. A fill that arrives
with none of these at hand needs the listing before its money can be booked.

Both clients type `ma` as a `MarginAsset`, which is a
[`StatedIdentity`](#identities-on-stream-events), so one row's unreadable margin asset
never loses the whole partial statement. Binance's documentation lists no `ma` on a position row
([USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams#event-balance-and-position-update),
[COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams#event-balance-and-position-update)),
so the field is optional: `None` means the row stated no margin asset. Our COIN-M `ACCOUNT_UPDATE` captures of
2026-10-11 and 2026-10-17 show it on a position row (`BTC` on `BTCUSD_PERP`). COIN-M's
`ORDER_TRADE_UPDATE` also carries `ma` on the order row (`BTC` on 2026-10-17), which the
COIN-M client models; USDⓈ-M's does not.

In our USDT-margined samples, and in the BTC-margined COIN-M round trip, the wallet moved
by exactly the stated `rp` minus the fee on every fill. Use the venue's figures as stated
and compute derived values from exact inputs, not from rounded statement fields.

`rp` is stated to eight places after the venue's own arithmetic, so it need not equal
the exact figure from the fills. In stand-in figures, a USDⓈ-M SHORT 0.0007 closed from
80000 at 80003.3 (exactly -0.00231) was stated `-0.00230999`, a partial close of 0.0001
(exactly -0.00054) `-0.00053999`, and a COIN-M inverse close of one 100 USD contract from
79972.5 at 79950.5 (about -0.000000344081 BTC) `-0.00000034`. In the three recorded closes
the stated figure was within one unit of its eighth place of the figure computed from the
fills; an exact comparison reported all three as differences.

Seen once on USDⓈ-M Demo (`BTCUSDT`, long 0.0007, cross margin, 2026-10-17): the 16:00
UTC funding fee arrived as one `ACCOUNT_UPDATE` with `m` `FUNDING_FEE`, a single `USDT`
balance row whose `bc` was the fee (stated to eight places, like `-0.00123456`), `a.S` naming the symbol, and an empty
`P`: no position was restated. Its `T` was 511 ms after the funding time and its `E`
205 ms after that. Binance's [USDⓈ-M balance and position update documentation](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams#event-balance-and-position-update)
says an isolated position's funding update also carries that position's row; that was
not recorded.

### Entry price precision

Seen on USDⓈ-M Demo (`BTCUSDT`, 2026-10-13 to 2026-10-16): Binance stated a position's
average entry price at different precisions on different endpoints, and did not keep
one spelling for one number. After three market entries on 2026-10-14, the same long was
stated twice. The values here and below are stand-ins with the recorded number of places:

| Source | Field | Value | Decimals |
| --- | --- | --- | --- |
| Private stream `ACCOUNT_UPDATE` after the third entry | `ep` | `80000.14285714` | 8 |
| REST Position Information V3, read after it | `entryPrice` | `80000.14285714286` | 11 |

The statement after the second entry's second partial fill states
`80001.28571429`, also eight places. The stream's break-even price `bep` was stated at
eleven places on 2026-10-13 (`80010.12345000002`), at ten on 2026-10-14
(`80020.1234567143`) and at eleven on 2026-10-16 (`80030.12345333335`), so one row does
not hold one precision either. Trailing zeros were not kept consistently: on 2026-10-14
the stream stated `80040` where both REST reads of the same position stated `80040.0`,
and on 2026-10-16 stream and REST both stated `80050.1`, as the SDK decoded them.

So a consumer can neither assume one precision nor read it from the digits sent.
Compare a stated average with one derived from the fills within a tolerance, never for
equality.

### Reading account state

| Read | Behaviour |
| --- | --- |
| USDⓈ-M Position Information V3 | Returns only symbols with a position or an open order, so a flat account gives an empty list. Pair it with both open-order lists before you call the account flat |
| COIN-M Position Information | Takes `marginAsset` or `pair`, not both, which the client refuses. Sent without either, it returns only symbols in `TRADING` status by the English note, while the Chinese note says every listed symbol and those that are settling. Rely on neither: a position on a contract that is delivering, settling or halted may be left out ([endpoint page and connector](#sources)). Any contract can leave `TRADING` after your last exchange information read: a quarterly entering its delivery window, or a perpetual settling before a delisting or halted. So read once per margin asset (or pair) of every listed contract you may hold before you call the account flat. That such a read lists contracts outside `TRADING` is inferred from the notes, not recorded live. In hedge mode the read also lists each symbol's `BOTH` row beside `LONG` and `SHORT`, as COIN-M Account Information does; treat a flat row of the side the mode does not use as no position |
| USDⓈ-M Account V3 | Balances; its position rows have no entry price, so use position risk for that |
| Portfolio Margin [`cm/positionRisk`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-cm-position-information) | Sent without `marginAsset` or `pair`, it may leave out a position on a contract that is not in `TRADING` status, as COIN-M Position Information does, so read it once per margin asset or pair as well. Its English and Chinese notes disagree on this and on the `BOTH` row in hedge mode ([both notes](advanced-trading-coverage.md#portfolio-margin)) |
| Position `updateTime` | A position row in USDⓈ-M Position Information V3 and Account V3 carries `updateTime`. On USDⓈ-M Demo (2026-10-14 to 2026-10-16), 26 of the 28 non-empty position reads (14 of each endpoint) carried an `updateTime` equal to the transaction time `T` of the latest `ACCOUNT_UPDATE` that stated that position, even where that `T` was one millisecond after the fill's. The other two, one of each, followed a fill made after we closed the listen key, so no statement was recorded for it; their `updateTime` equalled that fill's trade time. COIN-M Position Information and Account Information rows have the same field in the client's models, but no COIN-M row was recorded. The client models it as optional, so treat a row without it as unstamped |
| Separate reads | Account, positions, orders and trades are separate requests with no shared instant. A trade page read during a fill can end before that fill |
| `userTrades` (Futures) | Seven days at most per request, which the client checks, past three months only, 1,000 rows; send `fromId` or a time range, since the client refuses `fromId` beside either time. COIN-M needs a `symbol` or a `pair`, not both, and takes `fromId` and `orderId` with a `symbol` only |
| `myTrades` (Spot) | 24 hours at most per request, in milliseconds or microseconds, 1,000 rows; the client refuses a longer range, and `fromId` or `orderId` beside either time |
| Other history reads | Most pages state a longest range. The client refuses a longer one before sending. Some pages also state how far back a read reaches, which the client does not check unless its page here says so. Both are listed: [USDⓈ-M](coverage.md#documented-limits), [COIN-M](spot-coinm-coverage.md#coin-m-catalogs-of-2027-01-02), [Spot](spot-coinm-coverage.md#spot-catalogs-of-2027-01-02), [Margin](margin-coverage.md), [Wallet](wallet-coverage.md#sources-and-verification), [Options](options-coverage.md#rest-and-execution), [Convert](convert-coverage.md#sources-and-verification), [Sub Account](sub-account-coverage.md#settling-a-lost-answer), [Portfolio Margin](advanced-trading-coverage.md#portfolio-margin) and [Portfolio Margin Pro](advanced-trading-coverage.md#portfolio-margin-pro). Read a longer period in several requests |
| Parameters that exclude each other | The client refuses a combination that a page rules out, such as `symbol` with `pair`, before sending. The lists say what it refuses and what it leaves to the venue: [USDⓈ-M](coverage.md#parameter-combinations), [COIN-M](spot-coinm-coverage.md#coin-m-parameter-combinations), [Spot](spot-coinm-coverage.md#spot-parameter-selection) |
| A full page | Proves only that the limit was reached, not that you have everything |
| Time-range bounds | Send `startTime` and `endTime` as whole milliseconds. A page covers trades stamped up to its own `endTime`, not up to when the reply leaves the venue: seen once on USDⓈ-M Demo (2026-10-15), a page whose reply arrived after an exit fill still omitted that fill, because the fill was stamped after the page's `endTime` |
| COIN-M income | On Demo (2026-12-23) `GET /dapi/v1/income` returned the USDⓈ-M rows of the account, with the same `tranId`, `BTCUSDT` and `USDT`, and none for `symbol=BTCUSD_PERP` although the account had COIN-M trades. No real COIN-M income row has been observed, on Demo or production. Check that a row names a COIN-M contract before you count it |
| COIN-M income `tranId` | Documented as text; USDⓈ-M documents and sends an integer. The client takes both and returns the same exact text. The form COIN-M sends has not been observed |
| A position opened and closed between two reads | Position Information V3 never names it, because the symbol has no position at either read; only the trade pages and the user stream show it |

Assume venue ids can repeat across accounts. Key orders, trades and positions by
account as well as by id.

### Unknown outcomes and cancels

| Outcome | Meaning |
| --- | --- |
| `NotSent` | Refused before sending: validation, credentials, budget or an expired deadline |
| Definitive rejection | A documented error code that proves the venue did not act |
| `Partial` | The venue did part of the request: a Spot cancel-replace with one leg done, or a Stocks cancel-all that cancelled only some orders |
| `Unknown` | Timeout, disconnect, truncated or undecodable reply, or an unknown code. The order may exist |

- The client sends each mutation once and never retries it. A timeout does not cancel
  an order. Resolve `Unknown` by querying with your client order id.
- Every product has an official error-code page and classifies a reply below HTTP 500,
  except `408`, from the codes that page documents as refusals. They are pinned in
  `schema/*-error-codes.json` beside the codes that stay unknown, each with the reason:
  an unknown execution, an internal error or a timeout, a request rate limit or a ban, a
  busy or unavailable system, a failure with no stated cause, a partial, pending or
  aggregate batch result, and on Spot also the FIX session and SBE encoding layer.
  COIN-M also refuses with `-5022`, a post-only order that would take, which its page
  leaves out and its Demo venue states. Margin also refuses with `-1209`, `-3086`,
  `-3116` and `-3118`, and Wallet with `-30106` and `-31002`, which only their other pages
  document. A Futures batch member is refused only on a code both Futures pages document.
- Two operations can report more than their code says. A Spot cancel-replace that reports
  a result for both legs is settled by the legs, not by its own `-2021` or `-2022`, under
  the `400`, `409` and `429` its
  [page](https://developers.binance.com/en/docs/products/spot/rest-api) documents. Code
  `486447` is `Partial` on a Stocks cancel-all and `Unknown` on any other operation.
- On Margin and Portfolio Margin a code that refuses a repayment, such as `-3041` or
  `51017`, is a rejection only for an operation that is itself a repayment. An order can
  repay after it is cancelled or executes, so on a cancel or an order the code leaves the
  outcome `Unknown`.
- A rejection is about the request it answers. One for a duplicate client id says this
  request placed nothing; an earlier order with that id can exist.
- In every product an HTTP `408` leaves a mutation `Unknown`, whatever code the body
  carries, and a read `ReadFailed`. The [USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/general-info)
  and [COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/general-info)
  pages document it as a timeout while waiting for the venue's backend server. No other
  product's page mentions it:
  [Spot](https://developers.binance.com/en/docs/products/spot/rest-api),
  [Margin](https://developers.binance.com/en/docs/products/margin-trading/general-info),
  [Options](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info),
  [Wallet](https://developers.binance.com/en/docs/products/wallet/general-info),
  [Convert](https://developers.binance.com/en/docs/products/convert/general-info),
  [Sub Account](https://developers.binance.com/en/docs/products/sub-account/general-info),
  [Algo](https://developers.binance.com/en/docs/products/algo/general-info),
  [Copy Trading](https://developers.binance.com/en/docs/products/copy-trading/general-info),
  [Portfolio Margin](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info),
  [Portfolio Margin Pro](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin-pro/general-info),
  [Alpha](https://developers.binance.com/en/docs/products/alpha/general-info), and
  [Stocks](https://developers.binance.com/en/docs/products/stocks/general-info) with the
  [SAPI page](https://developers.binance.com/en/docs/products/common/sapi/general-info) it refers to.
  Most of them call `4XX` a malformed request, but so do the two Futures pages, so that
  sentence does not make a `408` a refusal.
- On Futures, a `503` with "Service Unavailable.", "Internal error; unable to process
  your request. Please try again." or "Request throttled by system-level protection.
  Reduce-only/close-position orders are exempt. Please try again." is documented as not
  accepted. [Portfolio Margin](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info#http-503-status-message-variants--handling)
  and [Options](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info)
  document the first two the same way. On Portfolio Margin any `503` with code `-1008`
  is a rejection too. Every other `503` and `5xx` reply, and every `5xx` reply of another
  product, is unknown.
- Before trusting a cancel, check that the reply names your order and a cancelled
  status. Otherwise query the order.
- An order gets the venue's answer, accepted or refused, even when the client cannot apply the
  rates that the reply states. Over the WebSocket API the generation then ends. See
  [Replies without a readable clock](#replies-without-a-readable-clock).

### Convert and Wallet

- A Convert quote is not an exchange. An accepted or processing status is not a
  completed one; confirm with status or history.
- The Funding wallet read leaves out the P2P Funds wallet, which has its own read.
- Wallet universal transfer has no caller transaction id. Its `tranId` receipt is not
  a booked transfer; confirm through the paginated history.

## Wrapping the SDK

What this client deliberately leaves to you:

| You own | Why |
| --- | --- |
| The Tokio runtime and every driver task | The client starts no tasks. Run each driver, drain to `Retired`, join it |
| Credentials and the account UID | The client loads nothing from files or the environment, and Futures cannot tell you the UID |
| Client order ids | Generate unique ids and keep them, so `Unknown` outcomes can be resolved |
| Listen-key renewal and reconnects | Neither happens automatically, and nothing is resubscribed |
| Recovery after any gap | Re-read balances, positions, both order lists and recent trades; do not assume the stream caught up |
| Server time | Not synced automatically; inject an adjusted clock |
| Filters at send time | Check tick, step, notional and price bands against fresh exchange information |
| Order books | Join snapshots and diffs yourself, with the right rule for each product |
| Your budget owner | One `AccountKey` per real account, one clock per pool, one reserve owner per budget |
| Logging | Never log secrets, signed URLs, account payloads or exposed venue text |

## Known gaps

| Gap | Status |
| --- | --- |
| Statement-to-fill lag | Seen at 0.2 to 1.7 milliseconds on Demo only; no bound is known |
| Fills during a lost connection | What the stream drops and what history then returns is not proven |
| COIN-M and Spot fill order | One round trip recorded on each (2026-10-17); partial fills and bursts are not |
| Transfer updates | An own-wallet transfer attempt answered 404 on Demo on 2026-10-17; no `ASSET_TRANSFER` or `MARGIN_TRANSFER` update is recorded |
| Hedge-mode closes | Accepted hedge-mode `MARKET` closes recorded once (USDⓈ-M Demo, 2026-10-17); a refused hedge-mode close is not recorded |
| Refused reduce-only close | Not recorded; neither `-2022` `ReduceOnly Order is rejected.` nor an `ALGO_UPDATE` `rm` `Reduce Only reject` says why the order was refused |
| COIN-M positions outside `TRADING` | That a `marginAsset` or `pair` position read, on COIN-M or Portfolio Margin, lists a delivering, settling or halted contract is inferred from Binance's notes, not recorded live. The English and Chinese notes disagree about a read without either |
| Algo order events | No COIN-M transition beyond placement is recorded, nor any USDⓈ-M transition beyond placement and cancel, or whether an `ORDER_TRADE_UPDATE` accompanies them |
| `closePosition=true` stop on a flat position | Not recorded; the stop seen on Demo used `reduceOnly=true` |
| Futures roll notices | Unknown whether `!contractInfo` pushes a roll |
| Contract types and statuses | The [evidence](enumeration-coverage.md#futures-contract-types-and-statuses) lists what is recorded. No `!contractInfo` frame is: none came on either market in the [minutes we listened](live-checks.md#public-reads-of-2027-01-02) on 2027-01-02. What `TRADING_CANCEL_ONLY` allows is unconfirmed: its name and its [Chinese label](#symbols-and-contract-types) disagree |
| Old Trades Lookup reach | "One month" has no stated length; the edge has not been measured |
| COIN-M WebSocket API weight | The pages do not say whether it counts against the USDⓈ-M WebSocket limit; the client charges both |
| Travel Rule V2 withdrawal history weight | The change log once called it a UID weight; the client follows the endpoint page, IP weight 1. The [evidence](wallet-coverage.md#travel-rule-v2-withdrawal-history-weight) includes how a signed reply would settle it, and the operator can [run that read](live-checks.md#checks-that-need-the-operator) |
| Production rate headers | Demo header accounting may differ from production |
| Margin v2 connection limit | The pages do not say which counter it charges; the client counts it with Spot's connections and applies the host's holds to the Futures pool |
| Margin v2 user-data stream | No recorded evidence; the [published gaps](margin-coverage.md#what-binance-does-not-publish) include the account of an order or balance event |
| Monthly kline opens | Observed on the first UTC day, not documented |

[Live checks](live-checks.md#checks-that-need-the-operator) has the gaps that a ready probe can
close, with its command.

## Sources

- This repository: [README](../README.md), [USDⓈ-M coverage](coverage.md),
  [Spot and COIN-M coverage](spot-coinm-coverage.md),
  [Order window evidence](order-window-evidence.md),
  [Convert coverage](convert-coverage.md), [Wallet coverage](wallet-coverage.md)
- Binance: [USDⓈ-M general info](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/general-info),
  [USDⓈ-M user data streams](https://developers.binance.info/docs/derivatives/usds-margined-futures/user-data-streams),
  [USDⓈ-M account trade list](https://developers.binance.info/docs/derivatives/usds-margined-futures/trade/rest-api/Account-Trade-List),
  [USDⓈ-M aggregate trades](https://developers.binance.info/docs/derivatives/usds-margined-futures/market-data/rest-api/Compressed-Aggregate-Trades-List),
  [Spot REST API](https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md),
  [Spot streams](https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-streams.md),
  [UM/CM integration notice](https://developers.binance.info/docs/derivatives/coin-margined-futures/Important-CM-UM-Integration-Notice),
  [COIN-M Position Information](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#position-information)
  and its note as fetched from Binance's
  [COIN-M connector](https://github.com/binance/binance-connector-java/blob/4fb3c790b7450f7595515f414d9ee0052bb1413a/clients/derivatives-trading-coin-futures/src/main/java/com/binance/connector/client/derivatives_trading_coin_futures/rest/api/TradeApi.java#L3354-L3360),
  [COIN-M Account Information](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/account#account-information)
  and its
  [connector note](https://github.com/binance/binance-connector-java/blob/4fb3c790b7450f7595515f414d9ee0052bb1413a/clients/derivatives-trading-coin-futures/src/main/java/com/binance/connector/client/derivatives_trading_coin_futures/rest/api/AccountApi.java#L201-L205)
