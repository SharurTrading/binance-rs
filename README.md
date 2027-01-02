<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Binance Rust Client

[![CI](https://github.com/SharurTrading/binance-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/SharurTrading/binance-rs/actions/workflows/ci.yml)

> [!IMPORTANT]
> Read the [behaviour guide](docs/behaviour-guide.md) before wrapping this client. It
> explains, in plain words, the venue behaviours an integrator must handle.

An **unofficial**, independent Rust inner client for Binance APIs, maintained by
[SharurTrading](https://github.com/SharurTrading). This project is not affiliated with or endorsed by Binance.

> [!WARNING]
> Unreleased and untested for live trading. This crate is under active development
> and is not ready for production use. Ordinary CI uses loopback servers, synthetic
> fixtures, recorded Demo frames and recorded public data. Read-only public probes and
> credentialed Demo captures run only when explicitly invoked. None of this
> [evidence](#development-and-verification) establishes live trading readiness.
> `publish = false` remains in force.

External-wallet withdrawals and withdrawal destination/configuration APIs are
excluded from this crate. Internal Binance transfers and read-only withdrawal
history/status remain available. A platform withdrawal shield also requires API
credentials without withdrawal permission.

The [response-shape audit](docs/response-shape-audit.md) records source-linked
fixtures for every supported JSON method, market route and private event kind,
plus the pinned SBE and FIX definitions.

Eight separate JSON product clients are available under `binance_client::core_trading`:

| Product | REST | WebSocket API | Market streams | User event kinds |
| --- | ---: | ---: | ---: | ---: |
| USDⓈ-M | 95 | 18 + 3 session methods | 21 | 10 |
| Spot (JSON catalog) | 48 | 52 + 3 session methods | 15 | 6 |
| Wallet | 44 | — | — | — |
| Convert | 9 | — | — | — |
| Sub Account | 5 | — | — | — |
| COIN-M (initial coverage) | 70 | 12 + 3 session methods | 19 | 9 |
| Margin | 70 bindings | Listen-token subscription | V2 user-data, risk and execution streams | Native Margin events |
| Options | 44 | — | 10 | 6 |

Advanced Trading clients are available under `binance_client::advanced_trading`:

| Product | REST | Market stream definitions | User event kinds |
| --- | ---: | ---: | ---: |
| Portfolio Margin | 114 | — | 12 |
| Portfolio Margin Pro | 25 | — | 2 |
| Algo Trading (Spot/Futures TWAP and VP) | 12 | — | — |
| Copy Trading | 2 | — | — |
| Alpha Trading | 6 | 13 | — |
| Stocks Trading | 18 | 6 | 1 |

[Advanced Trading coverage](docs/advanced-trading-coverage.md) records the native
routes, protocol sources, quota rules and synthetic verification limits.
Institutional Loan is outside the crate's retail trading scope.

[USDⓈ-M coverage](docs/coverage.md) and
[Spot/COIN-M coverage](docs/spot-coinm-coverage.md), and
[Wallet coverage](docs/wallet-coverage.md), and
[Convert coverage](docs/convert-coverage.md),
[Sub Account coverage](docs/sub-account-coverage.md),
[Margin coverage](docs/margin-coverage.md), and
[Options coverage](docs/options-coverage.md) record official sources and
verification limits. Margin's open OTO/OTOCO query is gated to its 2026-10-14
start. Token issuance uses the documented API-key-only `USER_STREAM` contract, as
do the v2 listen-key operations behind `margin::UserDataStream`. That stream
carries cross and isolated events together and Binance does not say which account
an order or balance event belongs to, so each event reports
[`EventAccount::Unknown`](docs/margin-coverage.md#the-account-an-event-belongs-to)
unless its kind is documented as cross only. Never treat it as cross.
Advanced Spot JSON bindings include order lists, SOR, amend,
cancel/replace partial evidence, and explicit microsecond units.
Spot OCO requests accept independent decimal display quantities on the two
legs, as specified for [REST](https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#new-order-list---oco-trade)
and [WebSocket](https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#place-new-order-list---oco-trade).
An order list whose legs or sides the venue's documentation rules out is refused before
sending. Spot and Margin document different rules; see
[Spot order lists](docs/spot-coinm-coverage.md#spot-order-lists) and
[Margin order lists](docs/margin-coverage.md#order-lists). An order with a field that its type
does not have is refused too, for [Spot](docs/spot-coinm-coverage.md#spot-order-types),
[Margin](docs/margin-coverage.md#order-types) and
[Portfolio Margin](docs/advanced-trading-coverage.md#portfolio-margin-orders).
The evidence for COIN-M conditional orders and their user events is in
[Spot/COIN-M coverage](docs/spot-coinm-coverage.md).
[Spot FIX/SBE protocols](docs/core-protocols.md) add native ASCII/binary sessions,
SBE API responses and four binary market streams, with explicit fixture limits.

## Boundary and architecture

The caller owns the Tokio runtime, credentials, client order IDs, and recovery
of uncertain mutations. The client owns transport, signing, exact provider-native
DTOs, deadline/rate admission, safe outcome evidence, and streaming lifecycle.
Trading decisions, canonical instruments, risk, persistence, and portfolio
accounting belong to consumers. There is no dependency on a consuming platform.

```text
src/
├── core/: shared identities, credentials, time, transport and rate budgets
└── core_trading/
    ├── usdm/: linear Futures models, requests, streams
    ├── wallet/: native balances, networks, histories, internal transfers, SAPI scopes
    ├── convert/: native quote/limit amounts, expiry authority, SAPI endpoint scopes
    ├── sub_account/: own sub-accounts, transfers between them, transfer history
    ├── margin/: cross/isolated balances, borrowing, orders, execution/risk events
    ├── options/: native option contracts, Greeks, orders, routed streams
    ├── spot/: balances, base quantity/quote spend, depth updates, FIX and SBE
    └── coinm/: inverse Futures models, requests, streams, depth updates

```

`core_trading` groups the existing products within this single crate. Future API
sections can sit alongside it, and `core` remains independent shared infrastructure.
Root imports such as `binance_client::spot` remain compatible re-exports of the
same modules and types; new code can use `binance_client::core_trading::spot`.

Spot and COIN-M reuse the core through separate product modules. Asset balances,
linear versus inverse settlement, position modes, and product routes stay native.
Portfolio Margin Pro is another API/account product, not a USDⓈ-M configuration
switch. It can reuse transport and signing without pretending its account or order
models are interchangeable. Current CM migration can share position-mode settings
with UM; distinct API modules do not imply independent account settings. No OMS Toolkit, rebates, or platform policy is included.

## Public demo metadata

Create one client at application startup and reuse it for subsequent requests.
The application owns the Tokio runtime. This example uses Tokio's `macros` and
`rt` features with a current-thread runtime. It is compiled with `no_run` because
it contacts the external Binance Demo service; normal tests stay local and
credential-free.

```rust,no_run
use binance_client::Error;
use binance_client::core_trading::usdm::rest_requests::{CheckServerTime, ExchangeInformation};
use binance_client::core_trading::usdm::{Config, Environment, RestClient};
use std::time::Duration;
use tokio::time::Instant;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let client = RestClient::new(Config::new(Environment::Demo)?)?;
    let metadata = client
        .exchange_information(
            &ExchangeInformation::new(),
            Instant::now() + Duration::from_secs(10),
        )
        .await?;
    println!("Symbol definitions: {:?}", metadata.data.symbols);

    let server_time = client
        .check_server_time(
            &CheckServerTime::new(),
            Instant::now() + Duration::from_secs(10),
        )
        .await?;
    println!("Server time: {:?}", server_time.data.server_time);
    Ok(())
}
```

Financial fields use `Decimal`, parsed without floats or silent rounding. Every JSON
depth level is an exact `PriceLevel` of one price and one quantity, in diff and partial
depth events and in order-book replies. Any other level, or a value outside Decimal
coefficient or scale limits, fails decoding. Request builders validate
required/conditional inputs on `build()` and again at dispatch.
Outgoing enum values are checked; unknown incoming fields remain open to provider
additions. Contract status and contract type (USDⓈ-M and COIN-M), Spot symbol status
and the USDⓈ-M funding rate type decode to typed enums in each product's `enums`
module: one variant per documented or recorded value, with the exact venue spelling
kept on encode, and `Unknown(String)` holding any other value.
Mapping these to trading meaning is the consumer's. Other enum-valued fields remain
strings ([#77](https://github.com/SharurTrading/binance-rs/issues/77),
[#78](https://github.com/SharurTrading/binance-rs/issues/78)). Callers use current exchange filters to check tick,
lot, notional, and other symbol-dependent rules; precision digits are not tick sizes.

## Execution and ownership

- Every operation requires a caller deadline. Validation, credentials, budget, and
  unsent expiration failures return `Outcome::NotSent`. REST response headers and
  body share the earlier of that absolute deadline and the configured per-attempt
  transport timeout; receiving headers never renews the response budget.
  REST and WebSocket deadlines use the configured `Clock::monotonic_now` and
  `Clock::wait_until`. Their defaults use Tokio time. A custom implementation
  overrides both methods together and constructs request deadlines from that
  same clock; advancing the injected clock then expires pending transport work.
- Mutations are attempted once. Timeout, disconnect, malformed/truncated replies,
  and unknown future errors remain `Outcome::Unknown` unless documented evidence
  proves rejection. Query venue truth; a timeout does not cancel an order.
- Responses/errors retain safe status, venue code, rate counters, retry timing, and
  caller order IDs (parameter paths identify nested batch members).
  `Error::Transport.failure` provides an optional `TransportFailure` category for
  HTTP failures: response headers, rate evidence, body read, body size, JSON/binary
  decoding, content type, or response model decoding. `SymbolNotListed` means a futures
  single-symbol exchange information read got a complete listing without its symbol.
  The category holds no raw dependency error, response body, or URL. An
  `Error::Transport` from a WebSocket upgrade always names a category. After the
  upgrade, WebSocket transport errors use `None`, with these exceptions:
  `UnexpectedContentType` for a JSON reply on an SBE connection that does not refuse its
  request,
  `ResponseDecodeFailed` for a reply matched to its API request, on time or late, whose
  result does not fit the operation's response type, or which states no usable status or
  neither a result nor an error, `BinaryDecodeFailed` for such a reply
  whose SBE result does not decode, and `RateEvidenceFailed` when a Spot
  `exchange_info` result states an unusable limit or a Spot `account_rate_limits_orders`
  result states an unusable limit or count. For the three decode failures,
  `Error::Transport.malformed` names the field at fault and the type expected there, such as
  `fills[1].price` and `an exact decimal`, and never the value received.
  Adding these public fields changes
  exhaustive `Error::Transport` matches and construction literals; callers should use `..` when
  matching and continue to use `Outcome` to decide whether a mutation needs venue
  reconciliation. When the rate evidence of a REST or WebSocket API reply cannot be
  applied, the request still gets the venue's answer. A WebSocket API
  generation then ends. It ends with a `Gap` when the client cannot read its clock or
  cannot use a limit that the reply states. When the client's own rate budget fails, there is
  no `Gap` before `Retired`, and the driver's `run` returns the error. A reply can fail with
  `RateEvidenceFailed` instead only if it answers a read of the venue's limits: exchange
  information or an account's order counts.
  The client accepts at most 1 MiB for the body of a reply whose status is outside `2xx`.
  A longer one fails as `ResponseBodyTooLarge` with its status and rate headers: none of
  the body is kept or classified, the connection is not reused with bytes unread, and a
  mutation stays `Outcome::Unknown` even if the part received looked like a refusal.
  `2xx` bodies and WebSocket messages have no such bound.
  Venue failures and market-stream control refusals also retain an optional
  venue explanation as `VenueMessage`. This covers REST, the WebSocket API and
  market-stream controls. It keeps the exact text up to
  4 KiB; a longer one is cut there and `is_truncated()` says so. `VenueFailure` cuts its
  string code and service status the same way and sets `text_truncated` when any of the
  three was cut. Codes and outcomes are read before the cut. A Spot cancel/replace leg
  never cuts the client order ID the venue returned: one over 4 KiB is left out and
  `client_order_id_omitted` is set, and an acknowledged leg without its ID is `Unknown`.
  `VenueMessage` is redacted in error formatting and debugging; it may echo a URL, IP
  address, or token. Access through
  `expose_sensitive_text()` is explicit and caller-owned: do not automatically log
  or persist the returned text. A Spot FIX refusal is a `fix::Message`, not a
  `VenueFailure`: its `Text (58)` field arrives whole as a redacted `SensitiveString`,
  with no size bound or truncation marker.
  Batch results preserve input order and each member's success/refusal/uncertainty.
  Malformed members retain redacted `BatchResult::Unknown` evidence without hiding
  successful receipts. Resolve uncertain members with venue reads; never replay
  the entire batch because one member failed to decode.
- WebSocket connections return a handle/events and a **caller-owned driver**.
  Run its future alongside calls, request close, drain through `Retired`, and join
  the task you own. The client starts no runtime or socket task. Do not abort the
  driver as normal shutdown. [Example](examples/demo_ws.rs).
  One timeout covers DNS, TCP, TLS and the upgrade; no connection is retried.
  Rejected upgrades retain their HTTP status and safe rate headers in `ResponseMeta`.
  A `429` cooldown or untimed `418` ban governs later connection attempts sharing
  the pool, including recovery connections. `WebSocketHandshakeRejected` identifies
  a non-101 response; `WebSocketHandshakeInvalid` identifies a received 101 that
  failed native upgrade validation; `WebSocketHandshakeTooLarge` identifies reply headers
  still incomplete after 64 KiB. The body of a refused upgrade is never read for evidence.
  A sent upgrade fails as `ReadFailed`; an attempt
  that sent no upgrade request bytes is `NotSent`. Immediately before the first
  upgrade bytes, the original charge is checked against current shared cooldowns,
  limits and reserves. Setup that outlives any charged native quota window or moves
  the clock backwards is refused as `NotSent`; an elapsed deadline is refused as
  `Expired("connect")` at this check. The attempt remains charged in its original
  window; no refund, repricing or retry occurs. Raw headers, URLs and server text
  are not exposed.
  If the client cannot read its clock when a WebSocket upgrade is answered, the upgrade fails
  with `RateEvidenceFailed` and the received metadata. A REST or WebSocket API reply still
  gives its request the venue's answer, an accepted order included. A WebSocket API generation
  then ends with a `Gap`.
  Later admission reports `ReceiptClockHold` when unavailable receipt
  timing holds the pool. Counters and relative retry timing are never dated at
  send time. Restore valid time and resolve the received quota evidence before
  releasing the receipt-clock hold. The hold stays in force across quota
  windows and reserve changes.
- Ingress is unbounded and source ordered. Queue depth, oldest age, and counts
  distinguish lag from actual loss. `RecordLoss { generation, stream, error }`
  reports one malformed complete WebSocket message. The generation stays open, unless
  that message also ends it, as an SBE reply that reports a revoked API key does; a
  `Gap` and `Retired` then follow. On an API socket the message can be the reply to a
  pending request, an order included. If the client cannot match it to the request, the
  request stays pending until its own deadline, or until the generation ends. On market
  sockets `stream` is the combined-stream name the lost record's envelope carried, such
  as `btcusdt@depth@100ms`, and `None` when the frame was not JSON, named no stream, was
  binary SBE, or came from a user-data socket; the raw payload is never exposed. For a
  known event, `error` is `Error::MalformedEvent`, which names the event kind, the field
  that failed and the type expected there, never the value. Later
  messages on an open generation remain deliverable in source order without
  acknowledgement. Terminal transport/session/control faults still report `Gap`
  followed by `Retired`.
- Market and execution connections are separate. Mixed market routes are refused.
  Spot execution events arrive through WebSocket API subscriptions; Futures use
  listen keys. Renewal and reconnect are explicit caller operations; no automatic
  replay, recovery, credential loading, or hidden continuity claim.
- A market socket may connect with no streams. `subscribe`, `unsubscribe` and
  `list_subscriptions` send the venue's `SUBSCRIBE`, `UNSUBSCRIBE` and
  `LIST_SUBSCRIPTIONS` control messages on the open socket, within the same
  generation, in Spot, USDⓈ-M (per route) and COIN-M. They share the documented
  incoming-message ceiling with pongs and are refused unsent past it. A reconnect
  resubscribes nothing: membership is the caller's.
- Depth events and snapshots keep their update IDs (`U`, `u`, Futures `pu`,
  `lastUpdateId`) and exact levels. A level's price is signed and kept as sent,
  zero and negative included; Futures refuse only a negative quantity, which the
  venue documents as absolute. Synchronising a local book from them is the
  consumer's; the client builds no book. Every finite snapshot remains partial.

HMAC, RSA PKCS#8, Ed25519 PKCS#8, and external signers are supported. WebSocket
session logon requires Ed25519. TLS is required except exact loopback fixtures;
ambient HTTP proxies are ignored. Explicit HTTP proxies are supported; WebSocket
proxies are not. Sensitive strings and credentials redact `Debug`; callers must
not log explicit secret access or account payloads.

REST reuses pooled HTTP/1.1 connections (keep-alive), so repeated reads and the
reconcile path skip per-call connection setup; use the persistent WebSocket API
for latency-sensitive trading. What if a pooled connection dies? Hyper re-sends
a request only when it was never handed to the connection's encoder — not even
a partial write reached the venue — so a resend cannot duplicate an order; any
request the venue did receive fails loudly as a typed error the caller resolves
with venue reads. One caller-visible consequence: a call that lands on a dead
idle connection is transparently redialed, so a single call can consume two
connections while the venue sees one delivery. Reqwest retries and redirects
stay disabled, and contract tests pin both directions — a venue-received
request is never resent, and a stale-idle redial delivers exactly once —
against dependency drift. Reqwest owns its internal HTTP transport machinery on
the caller's runtime; caller-owned, joinable drivers govern all client
WebSocket lifecycles.
An unused connection is dropped after 45 seconds, since Binance closes one after 60 and
a request sent at that moment never arrives.

## Budgets

Spot, Futures and Options `Config::new` draw their IP budgets from the process's pool for
that venue pool and environment, so every client counts against one weight limit:

| Pool | Products | Baseline minute weight | Source |
| --- | --- | ---: | --- |
| Spot | Spot | 6,000 | [Spot rate limiters](https://github.com/binance/binance-spot-api-docs/blob/master/enums.md#rate-limiters-ratelimittype) |
| Futures | USDⓈ-M and COIN-M together | 2,400 | [UM/CM integration notice](https://developers.binance.info/docs/derivatives/coin-margined-futures/Important-CM-UM-Integration-Notice), A.3 |
| Options | Options | 400 | [What production states](docs/options-coverage.md#rest-and-execution) |

Demo and production never share a pool. Each pool starts at its baseline;
every REST exchange information reply and Spot WebSocket API `exchangeInfo`
result hands its `rateLimits` to the pool, and the
latest stated `REQUEST_WEIGHT` per minute (and Spot's `RAW_REQUESTS` per five
minutes) replaces it for every client of the pool; stated `ORDERS` limits replace the
account order limits (see [Order limits](#order-limits)). A counted window stated without a
positive limit fails the read with `TransportFailure::RateEvidenceFailed` and leaves the
pool unchanged; of two statements of one window in a reply, the stricter binds. Every
`X-MBX-USED-WEIGHT-1M` raises the pool's count, and a `Retry-After` or `418` holds
every client of the pool, unless the reply
[refused an order for the account's order limit](#order-limits). A request the pool cannot take is refused unsent as
`Error::Admission` with its retry delay.

### Trade read admission evidence

The Spot `agg_trades_with_admission` method and both Futures products'
`compressed_aggregate_trades_list_with_admission` and `old_trades_lookup_with_admission`
methods return a `RequestReceipt` with the unchanged native response or error in
`result` and the invocation's own `RequestAdmission` in `admission`.

| Admission | Meaning |
| --- | --- |
| `NotAdmitted` | This invocation did not consume native admission capacity. |
| `Admitted` | The local pool charged this invocation before attempting to send. |

A deadline or clock failure can occur on either side of admission. An admitted
receipt does not establish that the venue received the request, and another client's
request cannot change an invocation's admission evidence. The receipt is returned
when the future completes. Dropping the future does not refund admitted capacity.

### Futures WebSocket API weight

The futures pool keeps two minute weight counters: REST weight, which USDⓈ-M and
COIN-M share, and the USDⓈ-M WebSocket API's own. The
[USDⓈ-M WebSocket API](https://developers.binance.info/docs/derivatives/usds-margined-futures/websocket-api-general-info)
states: "The WebSocket API IP weight limit (shared across `ws-fapi` and
`ws-fapi-mm`) is **not** shared with the REST API IP weight limit (`fapi`,
`fapi-mm`). The only overlap is that REST single/batch order place/modify/cancel
requests are counted against the same limit as WebSocket API requests." The
[COIN-M WebSocket API](https://developers.binance.info/docs/derivatives/coin-margined-futures/websocket-api-general-info)
states: "Rate limits are the same as on REST API and are shared with REST API." The
[UM/CM integration notice](https://developers.binance.info/docs/derivatives/coin-margined-futures/Important-CM-UM-Integration-Notice),
A.3, states: "Requests on either fapi or dapi count against the same
X-MBX-USED-WEIGHT-1M counter."

| Traffic | REST weight | USDⓈ-M WebSocket API weight |
| --- | :---: | :---: |
| USDⓈ-M REST | Yes | No |
| USDⓈ-M REST single/batch order place, modify and cancel | Yes | Yes |
| USDⓈ-M WebSocket API, handshake included | No | Yes |
| COIN-M REST | Yes | No |
| COIN-M REST single/batch order place, modify and cancel | Yes | Yes, conservatively |
| COIN-M WebSocket API, handshake included | Yes | Yes, conservatively |

`X-MBX-USED-WEIGHT-1M` raises REST weight. A USDⓈ-M WebSocket API reply's
`rateLimits` count raises the WebSocket API counter; a COIN-M reply's raises REST
weight. A reply that also states the window's limit — a positive `REQUEST_WEIGHT`
per-minute figure in its `rateLimits` — states it for the counter it reports, and
of two statements the stricter binds. A COIN-M client counts its WebSocket API
weight on REST weight with any budget owner, including an explicit one.

> [!NOTE]
> The documentation does not say whether COIN-M WebSocket API requests or COIN-M
> REST order requests also count against the USDⓈ-M WebSocket API limit. The client
> takes the conservative reading and charges them there too, so COIN-M traffic can
> only lower what USDⓈ-M WebSocket API clients may send. USDⓈ-M WebSocket API weight
> is never charged to REST weight: the notice puts COIN-M REST on the one REST
> counter that the USDⓈ-M WebSocket API limit is stated not to share.

`pool_usage()` reports both counters: `ws_request_weight` carries the WebSocket
API window with its limit, source, use and reset time.

Spot's [WebSocket exchange information](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/general)
updates the same IP owner as REST, including clients configured separately from
the same registry. The whole counted statement is validated before either limit
changes; a missing, null, zero or negative counted limit fails the read with
`TransportFailure::RateEvidenceFailed`, preserving the prior limits and every charged
attempt. Other implemented WebSocket API catalogs offer no exchange-information method.

Wallet, Convert, Margin and Sub Account REST draw from a separate process SAPI IP pool;
their endpoint weight counters remain independent. Margin WebSocket API uses the Spot
pool. Margin's v2 user-data stream is served by the USDⓈ-M stream host, so
[the Futures pool's holds](docs/margin-coverage.md#holds-and-the-connection-limit)
govern it. Its risk stream has
[a pool of its own](docs/margin-coverage.md#the-risk-stream-host), because Binance does
not publish which limit covers that host. Options uses its own pool and native exchange-information limits.
`with_pools` selects an explicit registry for these products.

A registry owns no clock. Every client drawn from one registry must be given one
clock, the same `Arc<dyn Clock>` or wall time for all (the default), because each
client charges the pool's fixed, aligned windows at the instant its own `Config::clock`
reports; clients with different clocks charge different windows of one pool.

Each `Config::new` keeps its own account owner; clone a product `Config` to share
budgets between its REST and WebSocket clients. Across products or credentials of
one account, name the account with an `AccountKey` (see
[Sharing an account](#sharing-an-account)). Spot shares REST/WS weight,
daily/ten-second order counts, and connection-attempt limits. A Spot order request
that Binance makes
[free on success](docs/behaviour-guide.md#weight-of-successful-spot-order-requests)
releases its weight reservation; failures remain charged and observed venue counters
are never reduced.

Spot FIX connection attempts count twice — once against the account's own window
and once against the IP's — because the venue checks both independently. Two
accounts trading FIX through one IP therefore share one attempt budget:
`AccountBudgets::with_pools_for_account` (or `new_for_account`) draws each key's
scope from the same registry pool its Spot clients use, and a refused attempt
never burns an account slot.

### Order limits

Binance counts orders per account. Each account owner starts from its pool's
order figures:

| Pool | Ten seconds | Minute | Day | Source |
| --- | ---: | ---: | ---: | --- |
| Spot | 50 | none | 160,000 | `rateLimits` examples in the [Spot REST API](https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md) and [WebSocket API](https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md) |
| Futures | 300 | 1,200 | none | [UM/CM integration notice](https://developers.binance.info/docs/derivatives/coin-margined-futures/Important-CM-UM-Integration-Notice), A.3 |
| Options | 30 | 100 | none | [What production states](docs/options-coverage.md#rest-and-execution) |

Exchange information `rateLimits` lists the venue's `ORDERS` limiters. Every `ORDERS`
entry for ten seconds, one minute or one day that a client of the pool reads, through
REST or Spot WebSocket API `exchangeInfo`, replaces that window's figure for every
account owner of the pool: keyed or not, drawn before the read or after. Each owner
still counts only its own account's orders against the figure. A statement that names
a window the pool has no figure for adds it; other intervals are not counted. In the
futures pool, USDⓈ-M and COIN-M statements replace one shared set of figures, window
by window.

An order that the venue refuses with `-1015` is over its account's limit, not the address'. If
the reply has a `Retry-After`, the client refuses every order of that account owner until the time has
passed, on REST, the WebSocket API and FIX, those that reduce a position included. Cancels and
reads of the account, and every request of other accounts, go on.
A Spot cancel-replace with `orderRateLimitExceededMode=CANCEL_ONLY`, and a FIX one with
`OrderRateLimitExceededMode=2`, also goes on, because the venue
[always cancels the old order](https://developers.binance.com/en/docs/products/spot/rest-api#cancel-an-existing-order-and-send-a-new-order-trade)
for it. It still needs room in the order windows above.

Without a `Retry-After`, a `-1015` makes nothing wait. The client sends the next order as soon as
its own order windows have room, so stop placing orders yourself until trades occur or the window
ends. Only the [Spot](https://developers.binance.com/en/docs/products/spot/rest-api#unfilled-order-count)
pages document the header for this limit. The
[Margin](https://developers.binance.com/en/docs/products/margin-trading/general-info) page says
that the refusal comes without it, and the USDⓈ-M, COIN-M, Options and Portfolio Margin pages do
not mention it.

If USDⓈ-M, COIN-M, Options or Portfolio Margin sends it, the same rule applies, because each page
says that the limit is counted for each account. It also applies to a Spot cancel-replace whose
[`429`](https://developers.binance.com/en/docs/products/spot/rest-api#cancel-an-existing-order-and-send-a-new-order-trade)
says that the cancel failed and the new order was not attempted. The page has that pair of
results with a `429` only over the order limit. It shows no such reply, so the client goes by the
pair and the status, and the reply does not have to state `-1015`.

A `Retry-After` makes the whole pool wait in every other case: another code, a `418`, a
code or a body that cannot be read, or a request that places no order. A REST reply states its
code after its headers, so the pool also waits from the headers until the body is read. On SAPI a
`Retry-After` holds one endpoint, for the address or the account that its weight is counted for,
which for a new Margin order is the account.

> [!NOTE]
> The Spot and Futures figures are documented and can differ from what production states. On
> 2026-10-11 production `exchangeInfo` stated Spot 100 per ten seconds and 200,000 a
> day, USDⓈ-M 300 per ten seconds and 1,200 a minute, COIN-M 1,200 a minute only, and
> Options 30 per ten seconds and 100 a minute. Spot's
> [unfilled order count FAQ](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/order_count_decrement.md)
> says of its own examples: "The actual configuration on the live exchange may be
> different." Read exchange information once per pool before relying on the figures.

Exchange information is a public, unsigned read, and none of the cited pages states
that an order or weight limit depends on VIP level or account tier. Margin's native
order windows (`order_limits`) and FIX `LimitResponse` windows are reported by the
venue for the account and stay as they are.

### Sharing an account

Binance counts orders per account, not per client: Spot's unfilled order count is
[shared across all IP addresses, API keys and APIs](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/order_count_decrement.md),
and USDⓈ-M and COIN-M share one order budget
([UM/CM integration notice](https://developers.binance.info/docs/derivatives/coin-margined-futures/Important-CM-UM-Integration-Notice)).
An `AccountKey` names one account. It is opaque bytes or text the caller chooses;
the client only compares it, redacts it from `Debug`, and zeroizes it when its last
copy drops. A registry keeps a copy for as long as the registry lives.

`new_for_account` draws from the process's registry and `with_pools_for_account`
from an explicit one. Every configuration of one registry given an equal key, in one
venue pool and environment, shares that pool's account owner; it still shares the
pool's IP weight with every other client of the pool, keyed or not. Without a key,
each configuration gets an account owner of its own, so sharing stays explicit.

| Shared per key and pool | Pool |
| --- | --- |
| Order counts per ten seconds, minute and day, including `X-MBX-ORDER-COUNT-*` a reply reports | Spot, Futures, Options |
| USDⓈ-M conversion quote and USDⓈ-M and COIN-M monthly download quotas | Futures |
| UID endpoint weight and Margin's native order windows, including those `order_limits` installs | SAPI |
| FIX order windows a `LimitResponse` reports, and FIX connection limits | Spot |

| Configuration | Keyed constructors |
| --- | --- |
| `spot::Config`, `usdm::Config`, `coinm::Config`, `options::Config` | `new_for_account(environment, &key)`, `with_pools_for_account(environment, &pools, &key)` |
| `wallet::Config`, `convert::Config`, `margin::Config`, `sub_account::Config` | `new_for_account(&key)`, `with_pools_for_account(&pools, &key)` |
| `margin::WsConfig` | `new_for_account(&key)`, `with_pools_for_account(&pools, &key)` |
| `spot::fix::AccountBudgets` | `new_for_account(environment, &key)`, `with_pools_for_account(environment, &pools, &key)` |

Each pool keeps its own owner per key: a key shared by a Spot and a USDⓈ-M client
names one account in each pool, not one owner across pools. `budgets` still
replaces both scopes with an explicit owner.

```rust
use binance_client::core_trading::{coinm, usdm};
use binance_client::{AccountKey, Error};

fn main() -> Result<(), Error> {
    let account = AccountKey::new("main-account");
    let um = usdm::Config::new_for_account(usdm::Environment::Production, &account)?;
    let cm = coinm::Config::new_for_account(coinm::Environment::Production, &account)?;
    Ok(())
}
```

A Spot FIX session joins the same account through its `AccountBudgets`. A scope
drawn for a key counts its orders against the Spot owner that `spot::Config` of
that key, registry and environment shares, so REST, WebSocket API and FIX orders
draw on one count, and order limits a FIX `LimitResponse` reports hold the key's
REST and WebSocket API clients too. It keeps the Spot pool's IP state. Every scope
drawn for the key shares one set of FIX connection limits, which Binance
[counts per account](https://github.com/binance/binance-spot-api-docs/blob/master/fix-api.md#connection-limits)
for FIX and FIX SBE alike. `AccountBudgets::new` still takes an explicit owner.

```rust
use binance_client::core_trading::spot::{self, fix::AccountBudgets};
use binance_client::{AccountKey, Error};

fn main() -> Result<(), Error> {
    let account = AccountKey::new("main-account");
    let rest = spot::Config::new_for_account(spot::Environment::Production, &account)?;
    let fix = AccountBudgets::new_for_account(spot::Environment::Production, &account)?;
    Ok(())
}
```

`Config::budgets` replaces the drawn pool with an explicit owner, isolating the
client from every pool. `Config::with_pools` draws from a registry the caller builds
instead of the process's, so tests can share a pool without touching it:

```rust
use binance_client::core_trading::{coinm, usdm};
use binance_client::{Error, WeightPools};

fn main() -> Result<(), Error> {
    let pools = WeightPools::new();
    let um = usdm::Config::with_pools(usdm::Environment::Production, &pools)?;
    let cm = coinm::Config::with_pools(coinm::Environment::Production, &pools)?;
    Ok(())
}
```

### Naming a pool

`pool_key()` names the venue limit a client draws on as a `PoolKey`: its
`VenuePool` and `PoolEnvironment`. Clients reporting equal keys count against one
venue limit, so a caller pacing several clients can group them by key; `PoolKey`
orders, hashes and compares for use as a map key.

| Configuration | `VenuePool` | `PoolEnvironment` |
| --- | --- | --- |
| `spot::Config` | `Spot` | Its `Environment` |
| `spot::sbe::MarketConfig` | `Spot` | `Production` |
| `usdm::Config`, `coinm::Config` | `Futures` | Its `Environment` |
| `options::Config` | `Options` | Its `Environment` |
| `wallet::Config`, `convert::Config`, `margin::Config`, `sub_account::Config` | `Sapi` | `Production` |
| `margin::WsConfig` | `Spot` | `Production` |

The Spot, USDⓈ-M, COIN-M and Options `RestClient` report the same key, and
`pool_usage()` carries it as `key`. A configuration given an explicit owner through
`budgets` reports `None`: that owner belongs to no registry, and the caller that
built it already knows which clients share it.

```rust
use binance_client::core_trading::{coinm, usdm};
use binance_client::{Error, PoolEnvironment, PoolKey, VenuePool};

fn main() -> Result<(), Error> {
    let um = usdm::Config::new(usdm::Environment::Production)?;
    let cm = coinm::Config::new(coinm::Environment::Production)?;
    let futures = Some(PoolKey::new(VenuePool::Futures, PoolEnvironment::Production));
    assert_eq!(um.pool_key(), futures);
    assert_eq!(cm.pool_key(), futures);
    Ok(())
}
```

### Reading a pool and a request's weight

The client reports what it measures and decides nothing with it. `pool_usage()` on
a product `Config` or `RestClient` reads the pool that client draws on, at its
injected clock:

| Field | Meaning |
| --- | --- |
| `request_weight` | `REQUEST_WEIGHT` per minute. Spot and Options count REST and WebSocket API weight here together; the futures pool counts REST weight and COIN-M WebSocket API weight, not USDⓈ-M WebSocket API weight ([Futures WebSocket API weight](#futures-websocket-api-weight)) |
| `ws_request_weight` | The USDⓈ-M WebSocket API's own minute window, where the pool counts one apart from REST (the futures pool, and explicit `BudgetLimits::usdm()` owners); `None` on pools that count both transports together, whose `request_weight` already includes it |
| `raw_requests` | `RAW_REQUESTS` per five minutes, where the pool counts them (Spot) |
| `key` | The pool read, as `pool_key()` names it; `None` for an explicit owner |
| `limit`, `source` | The latest stated limit (`LimitSource::Stated`), or the baseline until a client of the pool reads exchange information or a WebSocket reply states one (`LimitSource::Documented`) |
| `used` | Spent in the current window: the pool's own count, raised to `X-MBX-USED-WEIGHT-1M` — or a WebSocket reply's `rateLimits` count for the separate window — whenever a reply reports more |
| `interval`, `resets_in` | The window's length and the time until it starts again, aligned to the epoch as the venue's windows are |

Every Spot, USDⓈ-M and COIN-M REST request builder has `weight()`: the weight
admission will charge that request against the minute window, read before it is
sent. It follows the parameters exactly as admission does (`limit` for klines and
depth, `symbol` or `symbols` for tickers and open orders), and refuses what dispatch
would refuse before admission. Fixed weights come from each catalog's `x-ip-weight`
in `schema/`; parameter-dependent weights are each product's `rate.rs` tables, from
the same pages. A Spot submit or cancel the venue documents as free on success is
charged its reservation and released once it succeeds.

```rust
use binance_client::core_trading::usdm::{self, rest_requests::KlineCandlestickData};
use binance_client::{Error, Symbol};

fn main() -> Result<(), Error> {
    let config = usdm::Config::new(usdm::Environment::Production)?;
    let pool = config.pool_usage()?;
    let bars = KlineCandlestickData::new()
        .symbol(Symbol::new("BTCUSDT")?)
        .interval("1m")
        .limit(1000);
    let fits = pool.request_weight.used + bars.weight()? <= pool.request_weight.limit;
    Ok(())
}
```

Explicit `BudgetLimits` owners start from conservative documented values. USDⓈ-M
also tracks its documented funding/history, conversion, and monthly download-job limits. External
clients and frontend usage can consume the same budgets; local admission cannot
guarantee venue acceptance. It never waits, retries, or sends a command after expiry. The catalog omits
USDⓈ-M `testOrder` quota weights; an authorized demo probe
([verification #4](https://github.com/SharurTrading/binance-rs/issues/4)) found it charges
no IP weight and one slot on each order limit, which the client charges. That validation
endpoint does not submit to the matching engine.

### Reserving capacity for exits

The consumer chooses whether to reserve quota and how many native units to keep.
The SDK handles transport admission only: it maintains no positions, order engine,
accounting, or automatic flattening. Reserves default to zero. Retain the existing
shared owner or configuration to change policy at runtime through
`Budgets::set_exit_reserve` or a product `Config::set_exit_reserve`:

```rust
use binance_client::{AccountKey, Error, ExitReserve, usdm};

fn main() -> Result<(), Error> {
    let account = AccountKey::new("main-account");
    let config = usdm::Config::new_for_account(usdm::Environment::Production, &account)?;
    let owner = config.clone();
    let client = usdm::RestClient::new(config)?;
    // The outer coordinator enables protection when its work needs capacity.
    owner.set_exit_reserve(
        ExitReserve::default()
            .request_weight(40)
            .websocket_weight(20)
            .orders(5),
    )?;
    // Release protection when that work is complete; accepted usage stays charged.
    owner.set_exit_reserve(ExitReserve::default())?;
    drop(client);
    Ok(())
}
```

This setter replaces policy for every client sharing those IP, WebSocket and account
owners; constructing another default client does not clear it. IP reserves also affect
other accounts on that IP. Their account reserves remain separate; configure each account
owner explicitly. Set `ExitReserve::default()` to release a policy. One outer coordinator
should own policy for each shared quota owner: replacements are last-write-wins, not
additive leases. A lower reserve or release makes only remaining quota available;
raising it cannot reclaim already spent quota. Counters, accepted venue limits and
cooldowns remain intact when policy changes.

| Setting | Native quota units kept per applicable window |
| --- | --- |
| `request_weight` | REST/shared-IP request weight; includes WebSocket weight counted on REST |
| `websocket_weight` | Separate WebSocket API IP request weight |
| `raw_requests` | Raw REST request count |
| `orders` | Account order placements in every order window, including response-discovered and Margin/FIX windows |
| `sapi_weight` | SAPI endpoint weight in its native IP or UID scope |
| `sapi_requests` | SAPI endpoint request count in each documented second/minute window |

For each charged dimension with venue limit `L` and reserve `R`, ordinary attempts stop
at `L - R`, floored at zero; eligible attempts can use `L`. Both charge the same counter.
Every dimension must admit before any shared counter is charged. A zero-cost dimension
never blocks an attempt just because its counter is exhausted. New venue limit evidence
applies immediately, even when it falls below the configured reserve: ordinary charged
traffic then refuses, and eligible traffic still cannot exceed `L`. Reported usage and
limits remain the full venue figures, not an ordinary admission allowance.

Eligibility that follows from a request is set by provider request semantics,
independent of consumer intent. The exit reads below are the one exception, which
the caller chooses:

| Product/transport | Requests eligible for reserved capacity |
| --- | --- |
| USDⓈ-M and COIN-M REST/WebSocket API | Exposed pure order/algo cancellations; new orders/algo orders with explicit `reduceOnly=true` or `closePosition=true`; new orders/algo orders with exact `positionSide=LONG, side=SELL` or `positionSide=SHORT, side=BUY`; creation batches only when every member qualifies |
| Options REST | Pure option/block-order cancellations; `newOrder` with `reduceOnly=true`; nonempty `orders` creation batches whose every member has `reduceOnly=true` |
| Spot REST/WebSocket API | Pure single-order, order-list and all-open-order cancellations |
| Portfolio Margin REST | Pure UM, CM and Margin cancellations, regular, algo and conditional; new UM and CM orders, algo orders and CM conditional orders with explicit `reduceOnly=true` or `closePosition=true`, or with the exact hedge-side pairs above |
| Margin SAPI REST | Pure single-order, OCO and all-open-order cancellations |
| Algo and Stocks SAPI REST | Pure `cancel_algo_order_spot_algo`, `cancel_algo_order_future_algo`, `cancel_equity_order` and `cancel_all_equity_orders` cancellations |
| Convert SAPI REST | Pure `cancelLimitOrder` cancellation |
| Wallet and Sub Account SAPI REST | No exit eligibility; ordinary attempts honor reserves on any scopes they share |
| Spot FIX/FIX SBE | Pure `CancelOrder` and `CancelAll`, with a separately configured session message reserve |

Futures batches use native `batchOrders`; Options batches use native `orders`. Boolean
flags accept the native boolean `true` or exact string `"true"` where the request model
supports them. Mixed batches, cancel-replace, amendments, modifications, test orders and
auto-cancel timers remain ordinary. The hedge-side rule applies to Futures regular and
conditional algo placements, Portfolio Margin's included, not to Options. A missing or `BOTH`
position side, the opposite hedge-side pairs, and spot sells remain ordinary.
Binance identifies the exact hedge-side pairs as reducing for its overload rule;
eligibility does not establish a held position, venue acceptance, or exemption from
normal order limits, IP budgets and cooldowns. Margin borrowing/repayment flags do
not make an order eligible.

These classifications follow the official
[USDⓈ-M trade endpoints](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade),
[COIN-M trade endpoints](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade),
[USDⓈ-M overload rule](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/general-info),
[COIN-M overload rule](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/general-info),
[Portfolio Margin overload rule](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info),
[Options trade endpoints](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/rest-api/trade),
[Spot trading endpoints](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/trade),
[Margin trade endpoints](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade),
[Convert limit cancellation](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#cancel-limit-order),
and [Spot FIX requests](https://github.com/binance/binance-spot-api-docs/blob/master/fix-api.md).
SAPI retains its endpoint IP/UID ownership: equal path text does not combine different
scopes. For example, Margin new-order UID weight and cancellation IP weight remain
independent. Additional endpoint IP request caps are checked independently of UID weight.

A read is never eligible from its request alone. An exit that must first learn what
to cancel or close chooses an exit read explicitly: the same request through a
`_for_exit` method, admitted as eligible attempts are. The ordinary method for that
request stays ordinary, so a caller polling the same endpoint never spends the reserve.
The exit reads are REST methods only; WebSocket API reads, such as Spot
`openOrders.status` and Futures `account.position`, have no exit variant and stay
ordinary.

| Product | Exit reads |
| --- | --- |
| USDⓈ-M REST | `current_all_open_orders_for_exit`, `current_all_algo_open_orders_for_exit`, `position_information_v3_for_exit` |
| COIN-M REST | `current_all_open_orders_for_exit`, `open_algo_orders_for_exit`, `position_information_for_exit` |
| Spot REST | `get_open_orders_for_exit` |

Portfolio Margin, Options, Margin, Algo and Stocks have no exit reads. Their reads stay ordinary,
so size the ordinary share for the ones an exit needs.

Account recovery can explicitly use reserved capacity through the following REST
methods. Each name below takes the same native request and returns the same response
as its ordinary counterpart. Ordinary traffic, including the ordinary counterpart,
keeps its existing admission. There is no generic eligibility switch and no
mutation is eligible through these methods.

| Product | Recovery reads (all names have the `_for_recovery` suffix) |
| --- | --- |
| USDⓈ-M REST | `futures_account_balance_v3`, `futures_account_configuration`, `get_current_position_mode`, `account_information_v3`, `position_information_v3`, `current_all_open_orders`, `current_all_algo_open_orders`, `account_trade_list`, `query_order`, `check_server_time`, `exchange_information` |
| COIN-M REST | `futures_account_balance`, `get_current_position_mode`, `account_information`, `position_information`, `current_all_open_orders`, `open_algo_orders`, `account_trade_list`, `check_server_time`, `exchange_information` |
| Spot REST | `get_account`, `get_open_orders`, `open_order_list`, `my_trades`, `time`, `exchange_info` |

Ordinary and recovery metadata reads validate the whole stated limit set before
adoption. Invalid statements leave all prior limits unchanged and return `ReadFailed`
with `TransportFailure::RateEvidenceFailed`, the received `ResponseMeta` and its
`stated_limits_unusable` marker. Header counters remain evidence and are charged;
raw response bodies are not exposed by the error. Regular catalog refresh continues
to use ordinary admission.

Account-event streams have a separate closed set of nonfinancial lifecycle methods
that may use the same reserve. These preserve the native mutation flags: an
uncertain subscription/listen-key change stays uncertain rather than becoming a
failed read. They cannot place, change or cancel orders, or change balances.

| Product | Recovery stream lifecycle APIs |
| --- | --- |
| USDⓈ-M and COIN-M REST | `start_user_data_stream_for_recovery`, `keepalive_user_data_stream_for_recovery`, `close_user_data_stream_for_recovery` |
| Spot WebSocket API | `WsClient::connect_for_recovery`, `user_data_stream_subscribe_signature_for_recovery`, `user_data_stream_unsubscribe_for_recovery` |

The Spot handshake still costs two shared-IP weight units and a connection attempt;
signed subscription and unsubscribe each cost two weight units. Futures listen-key
controls each cost one weight unit. Native connection and incoming-message limits
still bind. Authentication and financial requests keep their native admission.
Run and join each returned driver, drain its accepted events after close, and own
listen-key renewal and cleanup; no task, reconnect or replay is hidden here.

USDⓈ-M also exposes `change_position_mode_for_recovery` as a separate, sealed
position-mode control. It uses the native signed mutation and one request-weight
unit for either a change or a restoration. Binance shares this setting across
USDⓈ-M and COIN-M. The caller supplies authorization and fresh native evidence
covering both markets under its own exclusive account ownership. Its absolute
`Instant` deadline must include that authority's validity. Other mutations and
ordinary market reads keep their ordinary admission.

This mode control owns one HTTP connection in the calling future. It uses the same
TLS roots and hostname verification as the normal client, without pooling or
retries. Before the first positive application write it checks the original quota
charge, its native windows, shared cooldown and deadline again; it never charges
the attempt twice. Pending and zero-byte writes retain the check. Once a positive
write or an inner write error occurs, later transport failure is execution-unknown.
Dropping the future closes the owned connection. Explicit proxies are refused with
`Error::Configuration` before admission because this transport cannot honor them.

The caller decides when recovery is needed, bounds its work and owns the shared
reserve policy. These methods do not schedule recovery, infer snapshot completeness
or guarantee capacity remains for a later exit. Every attempt consumes the same
native costs as its ordinary counterpart, up to the whole native window. Dropping
a future does not refund charged costs or undo a sent request. A trade-history
read retains the native endpoint's paging and retention limits.

An exit/recovery read or recovery stream control is sent at most once and never
waits for capacity. It is refused before sending, with nothing sent, in these cases:

| Case | Error |
| --- | --- |
| The venue's whole limit, reserve included, is spent in the current window | `Error::Admission`, whose `retry_after` says when every window that is spent has rolled |
| A venue `Retry-After` cooldown is active | `Error::Admission`, whose `retry_after` says when it has ended and every spent window has rolled |
| A `418` ban the venue gave no timing for stands | `Error::CooldownTimingUnknown`, until `release_unknown_ban()` |
| Receipt-time rate evidence remains unresolved after a clock failure | `Error::ReceiptClockHold` when there is no active unknown venue hold |
| The caller's deadline has passed | `Error::Expired` |

Size the reserve for every read an exit makes as well as its cancels and closes:

| Read | Weight without a symbol | Weight with one symbol |
| --- | ---: | ---: |
| USDⓈ-M or COIN-M open orders | 40 | 1 |
| USDⓈ-M or COIN-M open algo orders | 40 | 1 |
| USDⓈ-M position risk V3 | 5 | 5 |
| COIN-M position risk | 5 | 5 |
| Spot open orders, plus one raw request | 80 | 6 |

Read without a symbol, an exit's full set of reads costs 85 weight on USDⓈ-M, 85 on
COIN-M and 80 on Spot. The COIN-M figure covers one position read. Without `marginAsset`
or `pair` that read may leave out contracts that are not in `TRADING` status, so read once per
margin asset or pair and add 5 for each read after the first. Every account on one IP
draws on that IP's single reserve, so an exit of several accounts pays its reads once per
account.

A FIX session starts with message capacity configured by
`spot::fix::Config::with_exit_reserve(messages)`. Retain its `Session` handle and call
`session.set_exit_reserve(messages).await?` to replace that policy at runtime; zero
releases it. The single session driver applies updates in FIFO command order and
acknowledges application before the setter returns success. Policy commands send no
wire message and consume no quota. Dropping the setter future after enqueue does not
retract the update. Retired sessions return a typed lifecycle gap. Use one outer
coordinator for each session's policy; replacements are not additive leases and do
not reset or refund message usage or change accepted venue limits.
Its ordinary applications stop below the session's message limit, while pure
cancellations and required protocol controls use the full limit and charge the same
counter. Required `Logon`, `Heartbeat`, `TestRequest` replies and `Logout` can consume protected
capacity. FIX order placements also honor the shared Spot account order reserve; an
account refusal does not spend session message capacity.

> [!IMPORTANT]
> Reserved capacity is a local admission policy, not guaranteed venue acceptance or
> an execution priority. Venue cooldowns and bans still refuse eligible requests.
> Other processes, manual venue traffic and required FIX controls can consume capacity.
> An admitted cancellation can still be rejected, and conditional reducing orders
> only execute when the venue's own conditions permit. No mutation waits or retries
> are introduced; an uncertain outcome still belongs to the caller to reconcile.

### Releasing a ban without timing

Binance documents a `418` ban as lasting
[from 2 minutes to 3 days](https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#http-418)
and gives no other signal that it has ended. When the reply carries no usable
`Retry-After`, the pool has no expiry to wait for, so every send on it is refused as
`Error::CooldownTimingUnknown` and no reply can clear that. The client invents no
expiry; the caller decides when to try again and says so:

| Call | Reaches |
| --- | --- |
| `release_unknown_ban()` on a Spot, USDⓈ-M, COIN-M, Options, Wallet, Convert, Margin or Sub Account `Config` or `RestClient` | The pool that configuration or client draws on |
| `Budgets::release_unknown_ban()` | An explicit owner |

It clears only the unknown-timing refusal, for every client of the pool at once. A
cooldown with a known `Retry-After` still holds until it expires. The release asserts
nothing to the venue: a ban that has not ended answers the next send with `418` again,
and the pool refuses again.

```rust
use binance_client::core_trading::spot;
use binance_client::Error;

fn main() -> Result<(), Error> {
    let config = spot::Config::new(spot::Environment::Production)?;
    // The caller has decided the ban is over, for example after waiting out three days.
    config.release_unknown_ban()?;
    Ok(())
}
```

### Observing holds without timing

A caller that times the release itself needs to know when a hold begins, and when the
venue answers without a ban. `set_hold_observer()`, on the same types as
`release_unknown_ban()` and on `Budgets`, installs one `HoldObserver` for every owner
of the pool:

| Event | Reported when |
| --- | --- |
| `HoldEvent::Held(HoldCause::Ban)` | A `418` arrives without a usable `Retry-After` |
| `HoldEvent::Held(HoldCause::UnusableRetryTiming)` | Any other answer carries retry timing the client cannot use, or is an SBE `429` whose retry timing the client could not read. Such a reply may have had none |
| `HoldEvent::Held(HoldCause::ReceiptClock)` | The client cannot read its clock when a reply arrives |
| `HoldEvent::Answered` | A REST, SAPI or WebSocket API reply answers with any status but `418` and sets no hold |

A hold already standing when the observer is installed is reported to it at once, so
one hold can reach an observer more than once. Replies are concurrent, so events can
arrive out of state order. A stream handshake reports no answer, so a socket
reconnect never reads as the venue answering again. The pool calls the observer with
none of its locks held, so the observer may release the pool from its callback.
A `418` with the venue's own `Retry-After` reports neither a ban hold nor an
answer. A failed receipt clock on that reply still reports its clock hold.

For a timed probe or receipt-clock recovery, get a credential-free
`HoldControl`
from a Spot, USDⓈ-M, COIN-M, or SAPI configuration, or from an explicit
budget owner, with `hold_control()`. Read `snapshot()` on an observer hint or
before deciding whether release is due. A venue hold and failed receipt
clock can stand together. Only `release_if_current(&token)` can confirm that
the evidence the caller waited on is still the hold being released. When a
reply refreshes the evidence during a single episode, the token changes and
`same_episode()` still identifies the ongoing episode. The snapshot also
reports the number of venue episodes since the last non-ban answer observed
with neither hold active.

A known relative `Retry-After` received with an unreadable clock starts its
wait at the fresh clock reading of the next request that reaches admission, whether
or not it is then refused. That is a request of any client of the pool, or, for an
[order limit](#order-limits), any request of the same account, a cancel or a read included. Time
before that request does not count towards the wait. If the venue gave an absolute
WebSocket deadline after request admission, that deadline remains the
earliest valid time to send again. The exact receipt instant remains unknown.
Neither explicit nor conditional release clears these venue cooldowns. One that refused an
order for the account's limit holds [the orders of that account](#order-limits), and one that
the client cannot use holds the pool whatever it was for.

## Development and verification

See [AGENTS.md](AGENTS.md), [CONTRIBUTING.md](CONTRIBUTING.md), and
[SECURITY.md](SECURITY.md). CI runs deterministic fault tests, strict Rust checks on
Linux, generated-binding freshness, documentation, packaging,
licenses/advisories, and full-history secret scanning. No credentialed CI or publishing.

The [CI workflow](.github/workflows/ci.yml) checks Binance's official Spot changelog
on every PR and `main` push, weekly on Mondays at 06:17 UTC, and on manual dispatch.
It compares `Last Updated` with our review date in
[spot-changelog-review.json](.github/spot-changelog-review.json). A newer update
fails the run and reports both dates and source links. Fetch/format errors also
fail; they cannot establish freshness. The check reads Binance's official
[Markdown documentation source](https://github.com/binance/binance-spot-api-docs/blob/master/CHANGELOG.md)
because the [developer page](https://developers.binance.com/en/docs/products/spot/CHANGELOG)
can return empty responses to scripted reads. Update `last_reviewed` through a PR
only after reviewing the protocol changes. Date-only comparison cannot distinguish
multiple edits made on the same day. The weekly schedule becomes active after
merging into `main`. The read-only freshness job uses public network access;
the checker tests use offline fixtures.

The Rust tests in ordinary CI never contact Binance. They run against loopback
servers and fixtures. Most fixtures are synthetic or taken from Binance's
documentation. The rest were recorded from the venue:

- Public data: exchange listings from production and Demo, and COIN-M funding
  information from Demo.
- Order replies, an order refusal and user-data events from credentialed Demo sessions.
  Their account identifiers and amounts are stand-ins.

Synthetic fixtures, public recordings, and scrubbed recordings of Demo sessions the
operator authorized may be committed once an offline check passes. Recordings from a
production account never are. [CONTRIBUTING.md](CONTRIBUTING.md#recordings) says how to
record, scrub, check and compare.

Tests that contact Binance are ignored by default and run only when explicitly
invoked. The credential-free Futures Demo probes verify public metadata, depth and
USDⓈ-M stream membership only:

```sh
cargo test --test demo_read_only -- --ignored
```

The credentialed tests need the operator's authorization. All but the two signed reads in
`live_keyed_read` use Demo only. `demo_credentialed` sends a validation-only test order, two
tests in `advanced_live_read_only` read accounts, and `demo_cross_margin_capture`,
`demo_order_echo_capture`, `demo_coinm_order_capture`, `demo_spot_report_capture` and
`demo_spot_orders` place Demo orders, then cancel or close them, and fail unless Binance then
shows nothing left. Those five refuse to start unless `TEST_PLACES_DEMO_ORDERS` is `1`.
`demo_credentialed` and the four whose names end in `_capture` write scrubbed recordings. They
read `TEST_KEY` and `TEST_SECRET`.

The other ignored tests read public data without credentials:
`alpha_public_exchange_information_read_only` in `advanced_live_read_only` reads
production, and in `enumeration_contract` `record_exchange_information_enum_evidence`
records listings from production and Demo, and `record_coinm_demo_funding_information`
records funding information from Demo. Those in `live_public_read` ask what Binance's pages
leave open. [Live checks](docs/live-checks.md) has their answers, and the exact commands of the
probes that nobody has run yet.

None of this evidence proves that authenticated execution, account modes or every
long-tail endpoint works on Demo or production. Human review and separately authorized
Demo trading are required before claiming execution readiness.

## License

[MIT No Attribution (MIT-0)](https://github.com/SharurTrading/binance-rs/blob/main/LICENSE).
