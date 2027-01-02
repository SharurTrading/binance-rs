<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Spot FIX and SBE protocols

The FIX dictionaries were read on **2026-11-20**; the API and FIX SBE schemas and
their production lifecycle files on **2026-12-24**. These are
initial protocol implementations with deterministic synthetic fixtures. Pinned
schema counts do not prove every template's conformance or live execution readiness.
No live FIX connection, private read, or mutation probe was run. The probes that are ready
for the operator are in [live checks](live-checks.md#checks-that-need-the-operator).

## Sources and pinned facts

| Protocol | Pinned schema | Official source |
| --- | --- | --- |
| REST and WebSocket API SBE | 3:6 | [API schema](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_6.xml) |
| SBE market streams | 1:0 | [Market schema](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/stream_1_0.xml) |
| FIX SBE | 1:2 | [FIX binary schema](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot-fixsbe-1_2.xml) |
| FIX ASCII order entry/drop copy | FIX 4.4 | [Order-entry dictionary](https://github.com/binance/binance-spot-api-docs/blob/master/fix/schemas/spot-fix-oe.xml) |
| FIX ASCII market data | FIX 4.4 | [Market dictionary](https://github.com/binance/binance-spot-api-docs/blob/master/fix/schemas/spot-fix-md.xml) |

Behavior comes from the [FIX API contract](https://developers.binance.com/en/docs/products/spot/fix-api),
[SBE API FAQ](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md),
and [SBE market-stream contract](https://developers.binance.com/en/docs/products/spot/sbe-market-data-streams).
A REST request, a WebSocket API connection and a FIX message name the pinned version,
whatever newer schema file exists. An SBE market stream has no version parameter: Binance
alone chooses the version it sends.

Binance's production lifecycle files list both pins as the latest:
[API 3:6](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/sbe_schema_lifecycle_prod.json) since 2026-11-12, with 3:5
deprecated that day and 3:4 retired on 2027-01-07, and
[FIX SBE 1:2](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/sbe_fix_schema_lifecycle_prod.json) since 2026-11-16, with
1:1 deprecated that day. On 2026-12-24 the convenience pointer
[`spot_prod_latest.xml`](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_prod_latest.xml) still named 3:5; the pin
follows the lifecycle file and the
[changelog](https://github.com/binance/binance-spot-api-docs/blob/master/CHANGELOG.md#2026-11-11).

### Newer versions of a pinned schema

Once a schema is deprecated, Binance
[answers requests for it in the highest compatible schema](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support),
on REST, the WebSocket API and FIX. On 2026-12-24 an unsigned `GET /api/v3/time` naming
3:4, 3:5 or 3:6 was answered in 3:6. Binance documents nothing of the kind for the market
streams; reading a newer version of their schema rests on the
[SBE extension rules](https://github.com/FIXTradingCommunity/fix-simple-binary-encoding/blob/master/v1-0-STANDARD/doc/05SchemaExtensionMechanism.md#constraints)
alone. All three decoders read the pinned version and any newer version of the same schema
ID. Another ID, or an older version, is refused.

In a newer version:

| The message has | The client |
| --- | --- |
| More fields in a block than the pinned schema lists | Skips them, by the block length that the message or the group states |
| A block shorter than the known fields | Refuses it |
| Groups or variable data after the last known element | Leaves them unread. In the pinned version, leftover bytes are refused |
| A group before the known variable data of the message | Refuses it in most cases. Binance's header does not count groups, so the group's own header is read as the data. The client refuses the message when that puts a zero byte in a text, or makes the first data empty and leaves bytes unread at the end |
| A filter or execution rule of a new kind | Keeps the rest of the list. The filter is `Unknown`, with `NON_REPRESENTABLE` as its type and the `templateId` |
| Any other message that the pinned schema does not list, such as a new user event | Refuses it, with the template |

What a refusal ends depends on the connection. On REST it is the error of that call. On the
WebSocket API, a reply whose status, rate limits and request ID still decode fails its own
request at once with `TransportFailure::BinaryDecodeFailed`, as [API SBE](#api-sbe)
describes. Any other refused message there, and every one on the market streams, is one
`RecordLoss`. The socket stays open in all these cases, except after
[a reply that also ends the generation](behaviour-guide.md#sbe-replies-that-end-the-generation),
such as the `401` for a revoked API key. On FIX a refusal ends the session, with
`Event::Gap` and then `Event::Retired`.

Refusing an empty first element has a cost. A message whose first variable data is really
empty looks the same, so it is refused if the newer version also appended data to it. The
messages from Binance whose first variable data may be empty are:

| Protocol | Message, and the first variable data that it may lack |
| --- | --- |
| FIX | `ExecutionReport` and `ExecutionReportAck` without `ClOrdID` |
| FIX | `ListStatus` without `ClListID` |
| FIX | `Heartbeat` without `TestReqID`, `Reject` without `RefMsgType`, `Logout` without `Text` |
| API | Session status or logout of a connection without an API key, and an order test without a discount asset |
| API | Cancel-replace without `cancelResponse`. The schema allows it; every documented reply has one |
| API | A WebSocket API reply without a request ID, such as the 401 for a revoked API key. The [schema file](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_6.xml) says that a null ID is sent as an empty text. That 401 still ends the session, and a 418 or 429 still holds the pool |

So if Binance appends variable data to the FIX `ExecutionReport`, one report without a
`ClOrdID` ends the order session. The `Gap` lists the requests that this session sent. Read
the state of those orders, and of any other order whose reports the session delivered, from
the venue. No API version from 3:0 to 3:6, and no FIX version from 1:0 to 1:2, appended
variable data to an existing message.

An empty element after the first one costs nothing. In the API order replies and events the
client order ID comes after the symbol. In FIX `ExecutionReport` and `ExecutionReportAck` it
comes first.

Nothing in a message tells the client of these changes, and it can then return wrong or
missing values without an error:

- Fields removed from or moved in a block that did not get shorter.
- Variable data reordered, replaced or inserted before the known elements, when the bytes
  still read as the known ones. In an order reply this can exchange the symbol,
  `origClientOrderId` and `clientOrderId`.
- Groups reordered, replaced or inserted before a known group, in a message without
  variable data. In a depth reply this can exchange bids and asks.
- A group or variable data added inside a group entry.
- A group before the known variable data whose header has no zero byte where the client
  reads the text. One case is a FIX group with a one-byte block length and a one-byte count.
  Another is a group of one-byte entries before a text with a two-byte length, such as an
  error message. The FIX SBE decoder also refuses control characters in a symbol or ID, so
  such a FIX group passes as one only with 32 entries or more.

Binance's policy is to give a change that an older decoder cannot read
[a new schema ID](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support).
It is not a guarantee. Version 3:1 removed the first two fields, `priceExponent` and
`qtyExponent`, from a `relatedOrders` entry of the amend reply (template 317) of
[3:0](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_0.xml)
and appended four others, so the entry grew from 118 to 127 bytes and a 3:0 decoder reads
every fixed field in it from the wrong place
([3:1](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_1.xml)).
Compare a new version with the pinned one when Binance releases it, and move the pin.

An enumerated value that the pinned schema does not list is reported as the venue's own
number or character, in any version: `OrderStatus::Unknown("12")`, `"11"` in
`expiry_reason`, or `Value::Code` in a FIX SBE message. An unlisted bit of a set, such as a
symbol's order types, is reported as its bit number. It is never mapped to a known value.
A boolean other than 0 or 1 is refused.

Binance sends
[`NonRepresentableMessage`](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/sbe_faq.md#regarding-legacy-support)
(template 999) in place of a message that only a later schema has. In a list of filters or
execution rules it is one unknown item, as in the table above with `templateId` 999, in any
version. Anywhere else, such as in place of an order reply, it is refused.

A pin still has to move before Binance retires its version, at least six months after the
next one, because requests for a retired version fail. Until it moves, callers do not see
what the newer version adds.

What the pinned schemas add to API 3:4 and FIX SBE 1:1, and where it goes:

| Schema | Added | In this client |
| --- | --- | --- |
| API 3:5 | `symbolStatus` value `CANCEL_ONLY` | `SymbolStatus::CancelOnly` on exchange information |
| API 3:6 | `quoteNotionalLimit` on order placement, status, open and all orders, cancel, order-list and amend replies, and `Qq` on `executionReport` | `quote_notional_limit` and `qq`, exact `Decimal`, also on each of an amend reply's `related_orders` |
| API 3:6 | `effectiveSelfTradePreventionMode` on `preventedMatches[]`, and `eV` on `executionReport` | `effective_self_trade_prevention_mode` and `e_v` as `SelfTradePreventionMode` |
| API 3:6 | `expiryReason` values `EXHAUSTED` and `INSUFFICIENT_QUOTE_NOTIONAL_LIMIT` | The exact text of `expiry_reason` and `e_r` |
| API 3:6 | `opoAllowed`, `marketQuoteNotionalLimitAllowed`, `limitQuoteNotionalLimitAllowed` on each symbol | The three optional booleans of the exchange information symbol |
| API 3:6 | `shutdownTime` on `ServerShutdownEvent` | `shutdown_time` of `ApiEvent::ServerShutdown`, in microseconds |
| FIX 1:2 | `QuoteNotionalLimit (25057)` on `NewOrderSingle`, `NewOrderList` legs, `OrderCancelRequestAndNewOrderSingle` and `ExecutionReport` | `Value::Amount`, sent and received. The binary field shares the price exponent, so a limit finer than the instrument's price increment is refused, never rounded |
| FIX 1:2 | `EffectiveSelfTradePreventionMode (25058)` and `ExpiryReason (25056)` values `9` and `10` on `ExecutionReport` | `Value::Code` with the venue's code, as in FIX ASCII |

A field the venue does not state arrives as an SBE null and reads as `None`, as an
omitted JSON member does. A binary request refuses a field its message has no place
for instead of leaving it out.

The ASCII dictionaries follow the 2026-11-11 files. Order entry carries
`QuoteNotionalLimit (25057)` on new orders, list legs, cancel-replace and execution
reports, `EffectiveSelfTradePreventionMode (25058)` on execution reports, and
`ExpiryReason (25056)` values `9` and `10`. The dictionary types tag 25057 as a
price; it is a quote-asset amount and decodes and encodes as `Value::Amount`. A
request refuses it on a SELL order, beside `CashOrderQty (152)`, with
`ExecInst (18)` `6` and with `SOR (25032)`, as the
[FIX API](https://github.com/binance/binance-spot-api-docs/blob/master/fix-api.md#newordersingle-d)
documents. The market-data dictionary no longer defines the unused tag 25056.

An order states only the fields of its
[type](spot-coinm-coverage.md#spot-order-types), alone, in a cancel-replace and in a list.
`ExecInst (18)` `6` makes a limit order, pegged or not, a `LIMIT_MAKER`, and is refused on a
market or stop order and on any order with a trigger. `Price (44)` and `MaxFloor (111)` are
refused with `OrdType (40)` `1` and `3`, and the trigger fields with `1` and `2`. That section
also says why a `TimeInForce (59)` that the type does not require, and `SOR (25032)` on any
type, are sent as given.

A request with `PegPriceType (1094)` follows the
[pegged orders page](https://developers.binance.com/en/docs/products/spot/faqs/pegged_orders),
alone, in a cancel-replace and in a list. That page gives `OrdType (40)` `P` as the FIX
form of a pegged order, so the field is refused with any other order type, and with
`SOR (25032)`. A `LIMIT_MAKER`, which is a limit order with `ExecInst (18)` `6` and no
trigger, is refused as `MARKET_PEG`; any other pegged order without a trigger is refused as
`PRIMARY_PEG` when its `TimeInForce (59)` is not GTC. With `OrdType (40)` `P`, the other
fields the [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api)
requires of a limit or stop-limit order stay required: `PegMoveType (835)`,
`TimeInForce (59)` unless the order is a `LIMIT_MAKER`, and a complete trigger once the
order has any trigger field. A complete trigger has `TriggerPrice (1102)` or
`TriggerTrailingDeltaBips (25009)`.

`PegOffsetValue (211)` and `PegOffsetType (836)` go together and need
`PegPriceType (1094)`, as on REST and the WebSocket API. The FIX page states no limit for
`PegOffsetValue (211)`, so its value is sent as given. `PegMoveType (835)` also needs
`PegPriceType (1094)`: an order with only the move type has lost its peg.

An order with `MaxFloor (111)` is an
[iceberg](spot-coinm-coverage.md#spot-iceberg-orders), alone, in a cancel-replace and in a
list. [Error `-1160`](https://developers.binance.com/en/docs/products/spot/errors) asks GTC
of it, so it is refused with any other `TimeInForce (59)`, and without one. Only a
`LIMIT_MAKER`, priced or pegged, may leave the field out.

A `NewOrderList <E>` follows the pair and side rules of the
[other Spot order lists](spot-coinm-coverage.md#spot-order-lists) and the table "Supported
Order List Types" of the [FIX page](https://developers.binance.com/en/docs/products/spot/fix-api).
It is refused before sending unless its orders are one of these, in this sequence:

| List | `ContingencyType (1385)` | Orders |
| --- | --- | --- |
| OCO | `1` | The pair: the order below, then the order above, both on one side |
| OTO, OPO | `2` | The working order, then the pending order |
| OTOCO, OPOCO | `2` | The working order, then the pair |

The working order is `LIMIT` or `LIMIT_MAKER`, pegged or not. With `OPO (25046)` set, it
buys and the pending orders sell. Those state neither `OrderQty (38)` nor
`CashOrderQty (152)`, because the
[OPO page](https://developers.binance.com/en/docs/products/spot/faqs/opo) takes their
quantity from the fill of the working order; every other order states one. In a pair,
`TriggerPriceDirection (1109)` tells a stop-loss (`U` when it buys, `D` when it sells)
from a take-profit. A trigger without it, possible only when the order trails without a
trigger price, is a take-profit.

The table leaves `TAKE_PROFIT_LIMIT` out of an OCO and an OTOCO, but the
[2024-12-09 change log entry](https://github.com/binance/binance-spot-api-docs/blob/master/CHANGELOG.md#2024-12-09)
adds it to both for `NewOrderList <E>`, so the client accepts it. The table also cancels
the pending orders of an OTOCO or OPOCO when the working order fills, with
`ListTriggerAction (25013)` `2`, where its OTO row releases them with `1`. Which one Binance
acts on is not seen: no such list has been sent, and
[`list_trigger_actions_on_a_pending_pair`](live-checks.md#checks-that-need-the-operator) sends
each of them. The client checks only that each instruction names another order of the list and
sends it as given.

`schema/spot/*.json` retains normalized protocol facts, original XML SHA-256 and
source URLs. `scripts/codegen/normalize_binary.py` accepts operator-supplied XML
and performs no network access; `scripts/codegen/synthesize_binary.py` then builds the
binary corpus from the snapshots. Examples, comments and descriptive provider prose
are excluded. The runtime uses these pinned facts offline. Other schema IDs, older
versions, non-representable messages other than a filter or execution rule, and malformed
fields are explicit errors; there is no guessed fallback schema.

## API SBE

`spot::RestClient::new_sbe` selects `Accept: application/sbe` and `X-MBX-SBE: 3:6`.
`spot::WsClient::connect_sbe` selects binary responses while sending normal JSON
requests. Both use the existing native requests/models, signing, caller deadlines,
shared budgets and safe outcome handling. Timestamp provenance is microseconds;
REST/WebSocket receive-window inputs remain decimal milliseconds.

A successful reply in JSON is refused, because it is not in the format that the client asked for.
Over REST and the WebSocket API its request fails with
`TransportFailure::UnexpectedContentType`, the received status and the rate evidence, which also
counts for the pool. A mutation's outcome is `Unknown`. The WebSocket API delivers the whole
frame as an `Unknown` event and then ends the generation with a `Gap`. It does the same with an
account event or a shutdown notice in JSON. Binance
[says](https://developers.binance.com/en/docs/products/spot/faqs/sbe_faq) that every reply on a
WebSocket connection that negotiated SBE is in SBE.
JSON negotiation errors
retain status, venue code and rate evidence. The client reads the `retryAfter` of a refusal in JSON
in the unit that the connection asked for with
[`timeUnit`](https://developers.binance.com/en/docs/products/spot/web-socket-api#general-api-information).
That is microseconds on an SBE connection and after `Config::time_unit(TimeUnit::Microseconds)`,
and milliseconds otherwise. A failed/truncated binary mutation is uncertain and is
never retried. Correlated binary WebSocket replies and late answers pass through
the same generation owner as JSON replies. A WebSocket reply states its status, rate limits
and request ID ahead of its result. When these decode and the result does not, the request
settles with them and `TransportFailure::BinaryDecodeFailed`. A mutation's outcome is then
`Unknown` whatever the status, because the refusal, if there was one, was not read. The socket
stays usable, unless the reply
[also ends the generation](behaviour-guide.md#sbe-replies-that-end-the-generation). Any other frame that does not decode is a `RecordLoss`, as
[the socket lifecycle](behaviour-guide.md#socket-lifecycle-and-failure-causes) describes.

Ahead of the status stands only the flag for a deprecated schema. An unreadable flag fails
the request like an unreadable result, and hides neither the status nor the request ID. The
rate limits and the request ID come after the status. A 418 or 429 therefore holds the pool
even when these do not decode, although that frame names no request and is a `RecordLoss`.
The hold lasts as long as the `retryAfter` of the error says. If that was not read, it lasts
until the caller releases it. Binance says that replies of [both statuses include
`retryAfter`](https://developers.binance.com/en/docs/products/spot/web-socket-api), but the
page's example of a 429 to a cancel-replace (code `-1015`, unfilled order count) has none.
So timing that was not read may not have been there, and the client holds because it cannot
tell. A 429 that does decode and has no `retryAfter` holds nothing. A ban without retry
timing refuses further outbound attempts rather than fabricating a cooldown.

The comment above the response ID in the
[schema file](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_6.xml)
says that SBE sends an integer ID as text and a null ID as the empty string. The client reads
the empty string as the null that JSON has. Binance
[reports a revoked API key](https://developers.binance.com/en/docs/products/spot/web-socket-api)
with status 401, code `-2015` and a null ID. In both formats that reply ends the generation
with a `Gap` and then `Retired`. When the SBE reply does not decode but these three do, a
`RecordLoss` comes first.

The [schema file](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot_3_6.xml)
states some fields that the JSON pages do not show for the same reply. The native models have
them as optional fields: `orderCapacity` on orders (`y` on an execution report), `tradeGroupId`
on a placement and on the account, `matchType` and `allocId` on every fill, the account's
`reduceOnlyAssets`, an allocation's `sourceTradeId`, `sourceAllocationId` and `sourceSymbol`, a
subscription's `expirationTime`, and `serverTime`, `retryAfter` and `data` on a refused half of a
cancel-replace. The binary reply to an order through smart order routing or to a legacy OCO
also has room for `quoteNotionalLimit`. Such an order
[cannot have one](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/quoteNotionalLimit.md),
so that field stays with the unknown ones.

Mantissas and exponents become exact Decimal strings before native deserialization;
no float or rounding intervenes. Nullable fields retain documented null/default
semantics. User events retain their event kind and subscription identity. Partial
balance deltas do not replace accounts. Binary candles omit JSON's reserved final
column; the native `Kline::reserved` is explicitly null for this omission.
Embedded response envelopes cannot recursively contain the same template.

## SBE market streams

`spot::sbe::MarketConfig` requires caller-provided Ed25519 credentials. Only the API
key is sent in the sensitive handshake header; public stream subscription does not
sign a timestamp. WSS is mandatory except exact loopback fixtures. The four native
streams preserve trades, best bid/ask, finite top-20 snapshots and incremental depth
as separate payloads. Their timestamps are microseconds.

Initial subscriptions are explicit and checked against the venue's 1024-stream
limit. Shared Spot budgets count the documented IP connection attempts. Pongs echo
ping payloads and count against five control messages per second. The caller runs
and joins the returned driver, drains accepted ingress in source order and observes
24-hour/transport retirement. A malformed complete binary message reports
`RecordLoss` with no `stream`, since an SBE frame names none; undecodable JSON text
names the stream its envelope carried. Later messages keep the same generation
without acknowledgement.
Consumer lag never drops data or causes renewal.
Venue best-price auto-culling is distinct from client loss; skipped best-price IDs
alone do not establish a gap. This module exposes depth evidence and does not claim
an automatically bootstrapped or complete order book.

## FIX sessions and execution evidence

`spot::fix` owns private validated component/client/opaque identities, native typed
fields, repeating groups, ASCII framing and little-endian SOFH binary framing.
Prices, base quantities, quote spend and commission assets remain distinct. Optional
binary fields use native null values. Instrument-derived `Precision` is required
for binary financial requests; unrepresentable inputs are refused without rounding.
Missing instrument evidence does not receive inferred precision.

`Config` selects order entry, drop copy or market data, with ASCII, ASCII requests /
SBE replies, or SBE in both directions. TLS verifies the hostname and certificate;
no ambient proxy or hidden runtime is used. Logon signs the exact documented Ed25519
payload once and requests sequential processing. Authentication/control traffic is
owned by the single writer. Negotiated heartbeats, exact TestRequest echoes,
sequence checks, maintenance News and Logout remain visible. `TestReqID (112)` is an
[arbitrary string](https://developers.binance.com/en/docs/products/spot/fix-api#testrequest),
so the client echoes any printable ASCII, spaces included, unchanged. Silence triggers a
probe; only an unanswered probe deadline establishes heartbeat failure. Binary
headers omit component IDs, so standalone decoding retains that omission. Session
events attribute the authenticated local component separately.

The text decoder checks every repeating group, nested ones included, against the count it
states. It refuses an entry beyond the count, a count above the entries present, and a group
field whose count is missing. The [dictionaries](#sources-and-pinned-facts) decide which
fields those are: a field that a message lists only in a group is refused outside that group.
A field that the dictionary does not know is kept, and one behind the fields of an entry is
kept with that entry. Outside the groups, a known field that the message lists nowhere is
kept too. [What a session delivers](#what-a-session-delivers-and-what-ends-it) covers a repeating
group that the dictionary does not know.

The sources describe the orders of `ListStatus <N>` differently. The
[FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#liststatus) lists
`OrdRejReason (103)`, `ErrorCode (25016)` and `Text (58)` for the message itself; the
dictionary and the binary schema list them for each order in `NoOrders (73)`. The decoder
takes them in both places, and reads one directly behind an order's fields as that order's,
so look for a rejection in both. The page also starts each order with `Symbol (55)`, where
the dictionary starts it with `ClOrdID (11)`. An entry may therefore open with any field that
the dictionary requires of it, and every further entry of the group must open with the same.

Application builders expose native single/list placement, cancellation,
cancel/replace, cancel-all, quantity reduction, limits, instruments and market-data
requests. Callers own every client/list/leg ID and contingent instruction. That includes
`CancelClOrdID (25034)` on a cancel/replace, which the
[FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#ordercancelrequestandnewordersingle)
leaves optional: a report names a request only by its IDs, so without this one the report of the
cancel could not be given back to its request. Required
fields, enum values, quantities, trigger constants, original identities and group
relationships are validated before send; symbol filters and current order state
remain venue evidence, not inferred consumer policy.

A market-data request takes `MarketDepth (264)` `1` for the book ticker, or `2` to
`7500` for diff depth, where it sets how many levels a side the first
`MarketDataSnapshot <W>` holds
([FIX market data](https://developers.binance.com/en/docs/products/spot/fix-api#marketdatarequest)).
A text snapshot names its `MDReqID` and lists both sides in `NoMDEntries`. A binary one
names only its symbol, and lists them in `MDEntriesBids` and `MDEntriesAsks`.

`Session::send` completes after a socket write. It does not wait for acceptance or
claim that a mutation succeeded. `SendFailure` distinguishes pre-send refusal from
uncertain writes and retains identities and typed causes. Queued cancellation or
expiration prevents a late send; no mutation is replayed after any failure.
`Event::Message` retains all local attribution candidates for the generation,
including reused wire IDs and late replies. Successful cancel/replace legs and
independent rejection records remain separate source-ordered evidence; one record
never completes the other leg. Future status/error codes cannot prove acceptance.

### What a session delivers and what ends it

By default, an order-entry session receives all of the account's successful
`ExecutionReport <8>` and `ListStatus <N>` messages, including those for orders placed in other
FIX sessions and through other APIs
([Response Mode](https://developers.binance.com/en/docs/products/spot/fix-api#response-mode)).
This client does not change that mode. A
[drop-copy session](https://developers.binance.com/en/docs/products/spot/fix-api#fix-api-drop-copy-sessions)
receives the account's reports too, one second later. A market data session receives none. One
report can be the only word of a fill, so the client delivers each message of the session that it
has read and can decode as `Event::Message`, also when that message ends the session or stands
behind the one that did. The one exception is what it has read behind a broken frame, the last row
of this table:

| Received | What the client does |
| --- | --- |
| An identity that its type refuses, such as a `ClOrdID (11)` outside `^[a-zA-Z0-9-_]{1,36}$`, or an empty one | Delivers the message with the text as sent, in `Value::Unreadable`. The session goes on |
| In text, a repeating group whose tags the dictionary does not know | Keeps every field of it, its count included, in source order in `Fields::fields()`, as unnamed `Value::Text`. It states no entries, because nothing says where one starts. The session goes on |
| In text, a second field with a tag that the dictionary knows, within one message, of whatever kind, or one group entry | `Event::Gap` without the message: it cannot be told from a wrong count of a known group |
| In text, a new group that uses a known tag, and uses it once | What the tag would mean without the group. Behind an entry of a known group that permits the tag, it is a field of that entry. If the message lists the tag only in one of its groups, such as `Symbol (55)` in `ListStatus <N>`, or if more entries of a known group were to follow, `Event::Gap` without the message. Otherwise it is a field of the message itself, and a second one if the message states it too |
| A sequence number other than the next one | Delivers the message, then `Event::Gap` with `Error::FixSequence`. The missing numbers run from `expected` up to the one before `received`; if `received` is behind, none is missing and the message may be a repeat. The same holds for a message behind a `Logout <5>` |
| A `TestRequest <1>` whose `TestReqID` is empty or holds anything but printable ASCII | Delivers it, then `Event::Gap`, because no permitted answer mirrors it. Nothing is sent. In a newer SBE version, one with a control character does not decode |
| A text message that names another session in `SenderCompID (49)` or `TargetCompID (56)` | `Event::Gap` without the message, which may be another account's. Its sequence number is not counted in this session |
| A whole message that does not decode | `Event::Gap` with the fault, without the message. It counts with the sequence number that its header states, or as the next one if none can be read |
| A broken frame: in text, a wrong start, `BodyLength (9)` or `CheckSum (10)`; in SBE, a wrong length or encoding in the framing header (SOFH) | `Event::Gap` without the message. Nothing says where the next message starts, so everything that the client has read behind it is discarded, and no `Gap` says what that was. A length that is too large looks like a message whose rest has not arrived, so the client waits for it |

`Event::Retired` follows the last `Event::Gap`. Whole messages that the client had already read
behind the one that ended the session are delivered before the first `Gap`, as far as the first
broken frame. One that does not decode or that names another session does not stop this: it gets
its `Gap`, and the ones behind it are delivered. They are evidence only: the client answers none
and applies no limit from them. Each further failure that they show has a `Gap` of its own, in
the order found. So a jump in `header.sequence` can be seen before the `Gap` that reports it. Do
not apply market data across it.

The client reads nothing more once the session has ended, and one read takes at most 8 KiB.
Messages that had reached the machine but not the client are lost. So are those that arrive
after `Session::shutdown`. Nothing reports this, except that a venue `Logout <5>` with part of a
message behind it gives a `Gap`. Treat everything after the last delivered `header.sequence` as
unknown, and read the state of your orders from the venue after every `Retired`, also without a
`Gap`.

Within one session, a `header.sequence` that came before marks a possible repeat. Across
sessions, compare an execution report by `ExecID (17)` together with `Symbol (55)` and
`OrderID (37)`: the
[FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#executionreport) does not
say how far an `ExecID` is unique. It also says that the report of a rejected order has none.

The identities that are kept as sent are the client order, list, cancel and market request IDs,
`Symbol (55)`, `CounterSymbol (25028)`, `MiscFeeCurr (138)`, `TestReqID`, `ReqID (6136)`,
`InstrumentReqID (320)`, `UUID (25037)`, `ExecID`, `ListID (66)` and `TradeID (1003)`. The sources
disagree on the last three: the dictionaries type them as integers, and the
[FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#executionreport)
types them as strings in order entry. An integer arrives as `Value::Integer`, and any other text
as `Value::Unreadable`. Both sources type `OrderID (37)` as an integer, and one that is not is
refused. So is text that is not UTF-8. In a newer version of the SBE schema, so is an identity
with a control character, which can be
[the header of an unknown group](#newer-versions-of-a-pinned-schema). In SBE an empty optional
identity is an absent one. Requests keep the documented grammar, and refuse `Value::Unreadable`.

### Account budgets and limits

`AccountBudgets` must be shared across sessions for the same account. Binance tracks
the unfilled order count per account and
[shares it across all IP addresses, API keys and APIs](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/order_count_decrement.md),
so the scope counts orders against the account's Spot owner, shared with its
HTTP/WebSocket clients. `AccountBudgets::new` takes that owner explicitly.
`AccountBudgets::with_pools_for_account(environment, &pools, &key)`, or
`new_for_account(environment, &key)` for the process's registry, returns the scope
the registry keeps for an `AccountKey`: it is built on the Spot account owner that
`spot::Config::with_pools_for_account` draws for the same key, keeps the Spot pool's
IP state, and is the same scope, with the same connection limits, for every draw of
that key. Connection limits are per account and shared between FIX and FIX SBE
([connection limits](https://github.com/binance/binance-spot-api-docs/blob/master/fix-api.md#connection-limits)).
Every outbound application/control attempt counts against role-specific message
quotas. Account connection attempts, concurrent connections and unique components
use the documented role limits. The venue also checks connection attempts per IP
address, independently of the account, so each attempt additionally counts against
an IP window every FIX scope of one Spot pool shares — the registry's scopes for
its keys, and every owner of an explicit scope's `Budgets` IP owner — per role and
per the same documented limits; an attempt over the IP window is refused unsent
with its retry delay and consumes no account attempt. Closed connections retain
their count for two heartbeat intervals; unclean closure also retains component exclusion.

A `LimitResponse <XLR>` arrives whole as `Event::Message`. An order limit in it then
holds later orders of every client sharing the Spot owner, and a message limit holds
later messages of the session. Counter floors are held for a full observed interval
instead of guessing its reset origin. Limits are kept per interval, and a send must fit
every one. The role's documented message limit is in force from the start. What each entry
of `NoLimitIndicators (25003)` does:

| Entry | Effect |
| --- | --- |
| `LimitType (25004)` `1` or `2` with a positive interval and a listed unit | Sets the order or message budget for that interval, in place of an earlier one for the same interval and beside those for others |
| `LimitType` `1` or `2` without `LimitResetInterval (25007)` or `LimitResetIntervalResolution (25008)`, or with an unlisted unit, unless the interval is negative | None. Both fields are optional, and no interval is assumed. The budgets in force stay |
| `LimitType` `3`, a subscription limit | None. By its name it is neither an order nor a message limit, and Binance does not document what one unit of it is. The client counts the streams of a connection itself, as described below |
| Any other `LimitType` | None. What it counts is unknown |
| Any type with a negative `LimitCount (25005)` or `LimitMax (25006)` | `Event::Gap`, then `Event::Retired` |
| `LimitType` `1` or `2` with a negative interval, whatever its unit | `Event::Gap`, then `Event::Retired` |
| `LimitType` `1` or `2` with a listed unit and an interval that is zero, or whose length (for `1`, also its end on the clock) overflows 64-bit milliseconds | `Event::Gap`, then `Event::Retired` |

The sources list different types. The
[FIX page](https://developers.binance.com/en/docs/products/spot/fix-api#limitresponse) and the
order-entry dictionary have `1`, an order limit, and `2`, a message limit. The
[market dictionary](https://github.com/binance/binance-spot-api-docs/blob/master/fix/schemas/spot-fix-md.xml)
has `2`, `MESSAGE_LIMIT`, and `3`, `SUBSCRIPTION_LIMIT`. Only the
[binary schema](https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/spot-fixsbe-1_2.xml)
has all three, with `3` as `SubscriptionLimit`.

FIX market subscriptions reserve the documented 1000-stream allowance. The venue
contract defines no success acknowledgment for an unsubscribe - only a
`MarketDataRequestReject <Y>` for an invalid request - so confirmation is defined
by operator policy ([issue #11](https://github.com/SharurTrading/binance-rs/issues/11)):
**an unsubscribe written without error is treated as confirmed removal, and the
inference belongs to consuming clients.** The library therefore releases the
subscription slot on a clean write, the freed identity is immediately reusable,
and a late `<Y>` for the released identity is still delivered as ordinary message
evidence (the consuming client re-evaluates; the venue may still stream until it
acts). A write that fails releases nothing.

The caller spawns/runs `SessionDriver::run`, requests shutdown, drains through
`Retired`, and joins its task. Dispatch and ingress ownership are separate. No
connection is replaced automatically, and no accepted record is discarded because
of queue depth or age.

## Verification and remaining blockers

`tests/sbe_contract.rs` exercises independent wire fixtures, truncations, exact
prices/quantities, schema rejection, event identity, nullable candle provenance,
recursive envelopes, REST/WS negotiation, correlated replies, bans, binary ingress,
ping servicing and ordered retirement. `tests/sbe_newer_version_contract.rs` reads every
message of the binary corpus in a synthesized next version of its schema, with fields
added to every block. `tests/spot_sbe_json_parity_contract.rs` shows
one message decoding to equal native values from JSON and from SBE, and the fields the
pinned schema added on every order reply. On 2027-01-01 two unsigned production
replies, `GET /api/v3/time` and a 7,500-level `GET /api/v3/depth`, were decoded from SBE
with the current pin. On 2027-01-02 the production WebSocket API answered `time`,
`exchangeInfo`, `depth` of up to 7,500 levels and a refused `depth` in SBE 3:6, and the client
decoded each. No live SBE order reply or market-stream frame has been decoded, and no FIX
message: those need a key, and [live checks](live-checks.md#checks-that-need-the-operator) says
how to run them. `tests/fix_contract.rs` exercises framing,
required/financial evidence, commission assets, future-code uncertainty, exact
binary encoding, both binary session modes, Logon signing, reused IDs, control
servicing and joined teardown. `tests/fix_group_count_contract.rs` gives every group of both
dictionaries a wrong count, and shows each session role reporting the lost message.
`tests/fix_delivery_contract.rs` sends every session role the messages in the table of
[what a session delivers](#what-a-session-delivers-and-what-ends-it), in text and SBE unless the row
is about text.
`tests/fix_limit_evidence_contract.rs` sends each kind of limit entry in the table above to every session role.
`tests/fix_account_key_contract.rs` shows a keyed scope sharing order counts, `LimitResponse` order windows and connection limits
with its key, and IP state with its pool. Private controlled-time tests reproduce queued
expiration/cancellation, heartbeat probes, observed quota floors and delayed leases.
These tests establish their named invariants, not exhaustive venue conformance.

The COIN-M algo request/response/quota contracts and the funding-info quota that
[issue #11](https://github.com/SharurTrading/binance-rs/issues/11) originally
tracked are pinned from their catalog pages plus the operator-authorized demo
probe; the FIX unsubscribe question is closed by the operator's confirmation
policy above. Execution/credential changes require human
review. `publish = false` remains; no release or live trading is authorized.
