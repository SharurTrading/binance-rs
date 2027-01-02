<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Margin coverage and protocol evidence

Checked **2027-01-02** against Binance's official Margin REST catalog, limits included. The
catalog of 2026-10-11 had **66 catalog operations**, minus one retired Cross Margin Pro operation, plus the recommended `POST /sapi/v1/userListenToken`
operation documented on the product's new listen-token page: **66 bindings**.
The three [v2 listen-key operations](#v2-user-data-stream) and the
[v2 capital flow read](#capital-flow) bring this to **70 bindings** on **56 distinct REST
paths**. The catalog lists no other operation without a binding, except the retired one. All
are dispatchable; the open-list query stays date-gated to its 2026-10-14 start.
Bindings cover account data/configuration, cross/isolated margin, borrow/repay and liability
history, market metadata, risk stream key lifecycle, low-latency special keys,
orders and OCO/OTO/OTOCO lists, liquidation loans, and transfer history/capacity.
These are provider protocol bindings; no trading, liquidation, allocation,
leverage, portfolio equity or risk policy is selected by the library.

`schema/margin-rest.json` pins the catalog URL, SHA-256, source documentation,
quota annotations and checked date. The product changelog overrides stale catalog
quota evidence: `queryMaxBorrow` charges 750 UID since 2026-04-16, where the catalog still
states 50 IP. The retired
Cross Margin Pro `leverageBracket` catalog operation is excluded entirely
(retired 2026-04-13); catalog presence is not claimed as working venue coverage. `schema/margin-coverage.json` records every
REST method/path. The extra listen-token operation cites its official product
page independently. Generated request builders validate both at `build` and
at dispatch, including required parameters, enum values, time ranges, quantity
versus quote spend, positive magnitudes, isolated-symbol requirements and caller
IDs for every placement leg. Margin IDs use private-field native wrappers:
integer/text order IDs retain exact spelling and can be queried again; the
order-list `-1` sentinel remains explicit individual-order evidence. Unknown
negative membership sentinels return `OrderListKindError` carrying the unchanged
identity; they never fabricate a normal list. Caller IDs
preserve caller-selected spelling; the Margin catalog defines no Futures grammar.
The comma-separated parameters take lists of `Symbol` or `Asset`: `symbols` of
`queryIsolatedMarginAccountInfo` (at most 5), `assets` of `getFutureHourlyInterestRate` (at
most 20) and `assetNames` of `smallLiabilityExchange`. An empty list, a repeated member and
a member that holds a comma are refused before sending.
[Order lists](#order-lists) and [iceberg orders](#iceberg-orders) have sections of their own.
Pending OTO/OTOCO trailing deltas retain native `Decimal` values, including
fractional inputs, as specified by the [OTO table](https://developers.binance.com/legacy-docs/margin_trading/trade/Margin-Account-New-OTO)
and [OTOCO table](https://developers.binance.com/legacy-docs/margin_trading/trade/Margin-Account-New-OTOCO).
A pending order with a trailing delta also needs its price. No decimal passes through a float;
unrepresentable input and malformed financial data fail rather than round.

Cross account assets retain borrowed, interest, free, locked and net amounts.
Isolated accounts retain native base/quote assets and per-symbol margin data;
symbol spelling is never parsed into assets. Venue valuation fields retain
explicit BTC/USDT names and their native account mode. Commission assets remain
separate from the traded pair. Capacity queries pair responses with the
requested asset and isolated symbol; this is request provenance, not an
invented response field. Available inventory uses validated asset map keys and
exact Decimal values. Partial events never replace a full account snapshot.

One reply of `query_isolated_margin_account_info` lists every isolated account, and
each is decoded by itself. An account whose row cannot be read is an
`UnreadableIsolatedAccount` in its place in the list, with its symbol where stated,
the path of the refused field and the row as sent. The other accounts are returned as
stated. Its balances and debt are unknown: no amount is defaulted. A reply without a
list of accounts still fails as a whole.

[Canceling every open order on a symbol](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-cancel-all-open-orders-on-asymbol)
answers with a receipt for each order and order list. One that cannot be read arrives in its place
as `Unknown` with the row as sent, so the other receipts are not lost.

The client refuses these before sending, as the catalog states them:

| Request | Limit |
| --- | --- |
| [All orders](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-margin-accounts-all-orders) and [trade list](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-margin-accounts-trade-list) | Under 24 hours between `startTime` and `endTime` |
| [Capital flow](#capital-flow), v1 and v2 | 7 days |
| [Cross margin transfer history](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/transfer#get-cross-margin-transfer-history) | 30 days |
| [Interest history](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/borrow-repay#get-interest-history) | 30 days |
| [Interest rate history](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/borrow-repay#query-margin-interest-rate-history) | One month, taken as 31 days |
| [Borrow and repay records](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/borrow-repay#query-borrow-repay-records-in-margin-account) | 30 days with an `asset`, 7 without one. Not checked beside a `txId`, which takes precedence over the times |
| [Liquidation loan repayments](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-liquidation-loan-repay-history) | 90 days |
| [Small-liability exchange](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#small-liability-exchange) | Ten assets, and one request in six hours |
| [Special key](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#create-special-key) creation and IP edit | 30 addresses |

Binance's English note on the exchange says "only convert once within 6 hours" and its
Chinese note calls that a request limit. So the client counts every exchange it admits for an
account, one that Binance then refuses included, and refuses a second with
`Error::Admission`, whose `retry_after` is the time left.

Send both times to have a range checked. With `startTime` alone the range ends now, and
Binance documents that it then shortens an interest history to the last 30 days and a
liquidation loan history to the last 90 without an error.

These limits depend on Binance's clock, on prices or on the state of the account, so Binance
applies them:

- capital flow and interest history cover only the past 90 days;
- an account can hold 200 open combination orders in total, a limit that the
  [2026-09-25 entry](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-09-25) of the change log
  introduced with OTO and OTOCO lists on 2026-10-14. The order pages do not repeat it;
- a [trading pair's isolated account](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#disable-isolated-margin-account) can be
  disabled once in 24 hours;
- [leaving special key mode](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#exit-special-key-mode) needs an account without liabilities
  that is not in liquidation, and blocks new special keys for a time, 24 hours by default;
- on the [limit price pairs](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/market-data#get-limit-price-pairs), a buy order priced over 15%
  above the index price or a sell order priced over 15% below it is rejected;
- a small-liability exchange takes only liabilities worth less than 10 USDT;
- an account whose [borrow or repayment](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/borrow-repay#margin-account-borrow-repay) is still
  being processed answers `-3007`. Binance suggests 100 ms between requests.

SAPI budgets follow Margin general info: independent IP **12,000/minute** or
UID **180,000/minute** per endpoint. Dynamic fees are 1/5 for cross fee queries,
1/10 for isolated fee queries, and 6/1500 UID for placements depending on borrow
side effects. [Open-order queries](https://developers.binance.com/legacy-docs/margin_trading/trade/Query-Margin-Account-Open-Orders)
have weight 10 IP, and the page counts an all-symbol query as one request for
each symbol currently trading on the exchange.
Accordingly, all-symbol admission charges `10 * N`; this multiplication derives
from the documented weight and native request multiplicity. Supply
`TradingSymbolCount::new(N, expires_at_millis)` via the request's
`trading_symbol_count` setter, using a current authoritative unfiltered venue
listing and native `TRADING` status. Counts of account orders, selected symbols or
Margin-enabled pairs do not establish this authority. The caller chooses its
freshness expiry; no arbitrary TTL or hidden listing query is selected. Missing
or expired authority refuses with `Outcome::NotSent`; HTTP rechecks expiry both
before admission and immediately before sending. Count and expiry are local
admission evidence and never become wire parameters. Symbol queries charge 10
and require no count authority. Leverage adjustment
also enforces its independent **one request/minute/IP** cap. Placements require
explicit native account order authority from `query_current_margin_order_count_usage`.
Apply the complete response with `RestClient::observe_order_limits`; reads remain
available before installing evidence. Margin uses the shared SAPI `Config` shape
alongside Wallet and Convert; native order evidence stays on the Margin client.
Every attempt reserves 1/2/2/3 orders for single/OCO/OTO/OTOCO placements. Unknown
quota types/intervals fail before changing accepted authority. Order windows and
reported count floors are shared by the account owner, independently of SAPI
endpoint weight. Clones share
budgets; `for_account` retains the common IP owner and creates a new UID owner.
Margin REST uses SAPI endpoint scopes independent of the Spot aggregate IP pool.
The WebSocket API defaults to the process Spot production IP weight/connection
pool, shared with production Spot clients. The [Margin token page](https://developers.binance.com/en/docs/products/margin-trading/listen-token-data-stream)
identifies the same `ws-api.binance.com:443/ws-api/v3` API route, and the
[WebSocket API rate-limit documentation](https://developers.binance.com/legacy-docs/binance-spot-api-docs/websocket-api/rate-limits)
specifies per-IP weight shared across all connections and a per-IP connection
limit. Selecting the same process pool follows that shared endpoint authority.
`WsConfig::with_pools` selects an
explicit registry, including independent synthetic fixture pools. An explicit
`Budgets::new(BudgetLimits::spot())` owner can include the documented API weight
and connection limits while also carrying independent SAPI endpoint scopes.
Margin account order windows retain native authority under either owner.
Headers update originating scope before body reads;
`Retry-After` and 418 bans remain evidence. Missing ban timing cannot authorize
a new send. No mutation retries, hidden queues, runtime or credential acquisition
are provided. HTTP/WS deadlines and token authority are rechecked before send.

Mutations preserve client IDs and typed uncertain outcomes after a truncated
body, timeout, transport loss, malformed response, 408 or 5xx. Only refusal codes
pinned in `schema/margin-error-codes.json` are definitive. That file sorts every code
of the Margin error-code page, and adds four refusals only other Margin pages document.
A code whose wording leaves the outcome open, such as `-3007` or `-3044`, and any
undocumented code stay unknown. A code that refuses a repayment, such as `-3041`, is
definitive for the borrow-repay and liquidation-loan repayment operations only: an
order can repay after it is cancelled or executes, so on a cancel or an order the code
can describe that repayment alone. Borrow/repay APIs without client IDs retain venue
transaction IDs for history reconciliation.
Catalog order response supersets preserve ACK/RESULT/FULL optionality without
fabricating absent financial values. Cancel-all retains individual and order-list
receipt alternatives. Nullable pending OTO order IDs stay optional, as documented.
Published changes effective **2026-10-14** are identified separately: the
open OTO/OTOCO query binding refuses before that date, rechecking authority
immediately before send; nullable fill
commission/commissionAsset fields retain explicit unavailable evidence. Current
October 10 availability is not claimed from catalog bindings or synthetic CI.
API keys, secret keys, listen keys and tokens are redacted and kept in zeroizing
storage. Sending or receiving one still leaves copies in the libraries underneath, which
[SECURITY.md](../SECURITY.md#api-keys-listen-keys-and-signatures-in-memory) lists. Unknown
payload diagnostics are redacted. No signed URL or raw body is logged.

## Order types

Checked **2027-01-02**. The type of an order decides which fields it can state. The client
refuses the others before sending, in a single order and in every order of an OTO or OTOCO:

| Field | Order types that can have it | Where Margin states it |
| --- | --- | --- |
| `stopPrice`, `trailingDelta` | `STOP_LOSS`, `STOP_LOSS_LIMIT`, `TAKE_PROFIT`, `TAKE_PROFIT_LIMIT` | The [single order page](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-order): "Used with" these four |
| `icebergQty` | `LIMIT`, `STOP_LOSS_LIMIT`, `TAKE_PROFIT_LIMIT`, and `LIMIT_MAKER` | The same page: "Used with" the first three. The OTO and OTOCO pages add the fourth, see [iceberg orders](#iceberg-orders) |
| `price` | Every type but `MARKET` | The [definitions page](https://developers.binance.com/en/docs/products/margin-trading/common-definition): "`MARKET` orders have no price" |

Were the venue to ignore a trigger instead, an order meant to wait would trade at once. The
[OTO](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oto) and
[OTOCO](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-otoco)
pages say which types must have a trigger, not that the others cannot. An order of a list is an
order of its type, so the client holds it to the page of the single order. An OTOCO can leave
`pendingBelowType` out; [order lists](#order-lists) says what the client then checks.

No page rules out the following, so the client sends it and the venue answers:

- A time in force on a type that does not require one: `MARKET`, `LIMIT_MAKER`, `STOP_LOSS` and
  `TAKE_PROFIT`. The [error page](https://developers.binance.com/en/docs/products/margin-trading/error-code)
  refuses one "when not required" (`-1114`) without naming a type, and the example reply of the
  single order page is a `MARKET` order with `GTC`.
- A `price` on a `STOP_LOSS` or `TAKE_PROFIT`. The OTO and OTOCO pages even require one beside a
  trailing delta, whatever the type.
- A trailing delta on a single `STOP_LOSS` or `TAKE_PROFIT` without a price. The single order
  page names both types for it, while error `-3111` says that a trailing stop "only supports
  limit type".

## Order lists

Checked **2027-01-02**. An OCO, OTO or OTOCO is refused before sending when a Margin page
rules out how its orders fit together. Nothing is taken from the Spot rules.

| Rule | Lists | Where Margin states it |
| --- | --- | --- |
| A pair is one limit order and one stop-loss order | OCO, OTOCO | The [OCO page](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oco) names "the limit order" and "the stop loss/stop loss limit leg". The [error page](https://developers.binance.com/en/docs/products/margin-trading/error-code) refuses two contingent orders (`-1110`) and a pair without one (`-1122`) |
| To sell, limit price > last price > stop price. To buy, limit price < last price < stop price | OCO, OTOCO | The error page, under "The relationship of the prices for the orders is not correct.", and the [Chinese OCO page](https://developers.binance.com/zh-CN/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oco). The English one leaves it out |
| The two pending orders follow the rules of an OCO | OTOCO | The [OTOCO page](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-otoco) |
| `pendingSide` is the opposite of `workingSide` | OTO, OTOCO | Error `-2018` |
| `pendingQuantity` is the same as `workingQuantity` | OTO, OTOCO | Error `-2017` |

An OTOCO calls its pending orders above and below, so its price rule also decides their types:

| `pendingSide` | `pendingAboveType` | `pendingBelowType` |
| --- | --- | --- |
| `BUY` | `STOP_LOSS`, `STOP_LOSS_LIMIT` | `LIMIT_MAKER` |
| `SELL` | `LIMIT_MAKER` | `STOP_LOSS`, `STOP_LOSS_LIMIT` |

An OCO names no types. There, and in an OTOCO that states both, the client compares the limit
price with the stop price. Where the two lie around the last price is the venue's answer.

Two facts are only in the change log. The client refuses nothing because of them:

- On an OTO or OTOCO, `AUTO_BORROW_REPAY` is "downgraded" to `MARGIN_BUY` since 2026-10-14
  ([2026-09-25 entry](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-09-25)).
  So do not rely on an exit in such a list to repay the loan. Both values weigh 1,500.
- Which read shows the open lists depends on whether Binance has migrated the account
  ([2026-09-30 entry](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-09-30)).
  Code `-3118` from the second read means that the account is not migrated:

| Account | [`query_margin_accounts_open_oco`](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-margin-accounts-open-oco) | [`query_margin_accounts_open_otootoco_order_lists`](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-margin-accounts-open-otootoco-order-lists) |
| --- | --- | --- |
| Migrated, cross | Only the orders that are already working. A pending order is left out, so its absence does not show that an exit is missing | The open OTO and OTOCO lists with their working and pending orders |
| Migrated, isolated | The same, with `isIsolated` and `symbol` | Not documented. The read has no `isIsolated`, and its page supports `symbol` for cross margin only |
| Not migrated | The open lists | Refused with `-3118`, "The endpoint is not supported for this account." |

On a migrated account, then, no open-list read is documented to show these pending orders:

- those of an isolated OTO or OTOCO;
- those of an `OPO` or `OPOCO`, which only the Binance front end creates. The second read is
  documented for OTO and OTOCO alone.

An empty answer does not prove that such an exit is missing. Before you place it again, read the
list by its own ID with
[`query_margin_accounts_oco`](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#query-margin-accounts-oco),
and set `isIsolated` and `symbol` for an isolated account. The change log states the omission of
pending orders for the open-list read only.

What the pages leave open, and where they disagree:

- No page explains "above" and "below". The client reads them as above and below the last
  price, as the price rule has it.
- `pendingBelowType` is not a required parameter, yet the OTOCO page says that the list always
  has three orders. The client sends a list without it and invents no type. The type above still
  says which half of the pair is below, so the client refuses a field that no type of that half
  can have: a stop price or trailing delta below a stop-loss order, and an iceberg quantity
  without a price below a `LIMIT_MAKER`. What the type below would require is the venue's answer.
- The OCO page requires `stopLimitTimeInForce` with `stopLimitPrice`, but does not mention a time
  in force without the price. The client refuses that too: the stop-loss order then has no limit
  price for it to apply to, and the error page refuses a time in force "when not required"
  (`-1114`).
- The [change log](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-09-25)
  mentions `TAKE_PROFIT` as a pending type of an OTOCO. The OTOCO page does not list it, and an
  OCO has no such order, so the client refuses it.
- The same entry says that a `STOP_LOSS` order in a list gets `-3116`, whose message limits that
  to "this account". The client cannot tell which accounts it means, so it sends the order.
- The [OTO](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oto)
  and OTOCO pages do not repeat `-2017` and `-2018`. The error page states no exception to
  them.
- The example requests are filled with placeholder values: every price is `1.0`. The OCO
  example therefore breaks the price rule, and the OTOCO example puts `LIMIT_MAKER` above in a
  pair that buys. The OTO and OTOCO examples also leave out parameters that their own tables
  require. The client refuses all three as printed.

## Iceberg orders

Checked **2027-01-02**. An order with an iceberg quantity has to be `GTC`: error `-1124` of the
[error page](https://developers.binance.com/en/docs/products/margin-trading/error-code) says
that the parameter "is not supported" otherwise. A stated `IOC` or `FOK` is always refused
before sending. Whether the time in force may stay unstated depends on the request:

| Order | What its page says | The client |
| --- | --- | --- |
| Any order of an [OTO](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oto) or [OTOCO](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-otoco) | The iceberg quantity "can only be used if" the time in force of that order "is `GTC`". `LIMIT_MAKER` is no exception | Needs `GTC` stated, also for a `LIMIT_MAKER`. Refuses a `MARKET`, `STOP_LOSS` or `TAKE_PROFIT` order, as for a single one |
| The limit order of an [OCO](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-oco) | `limitIcebergQty` has no condition, and no parameter states the time in force | Sends it |
| The stop-loss order of an OCO | `stopIcebergQty` has no condition | Needs `stopLimitTimeInForce` `GTC`, for `-1124`, and so `stopLimitPrice` too |
| A [single](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/trade#margin-account-new-order) `LIMIT_MAKER` | Nothing. `icebergQty` is "used with" three other types | Sends it with `GTC` or with no time in force |
| A single `MARKET`, `STOP_LOSS` or `TAKE_PROFIT` | `icebergQty` is "used with" three other types | Always refuses it |
| A single `LIMIT`, `STOP_LOSS_LIMIT` or `TAKE_PROFIT_LIMIT` | `icebergQty` is "used with" it, without a condition | Needs `GTC` stated, for `-1124` |

The single order page names neither a `LIMIT_MAKER` nor the types that execute at market. The
client treats them differently. The OTO and OTOCO pages give an iceberg quantity to a working
order that must be a `LIMIT` or a `LIMIT_MAKER`, so a `LIMIT_MAKER` can be an iceberg, and
nothing says that a single one must state `GTC`. If the venue does want `GTC`, it refuses the
order, and the caller can state it. Those pages also let a pending order of any type state an
iceberg quantity with `GTC`, but an order that executes at market does not rest on the book, so it
has no quantity to show there. No order was placed to confirm either.

The OTO page marks `workingIcebergQty` as required and the OTOCO page does not. The client
leaves it optional in both: it can only be used with `GTC`, and the OTO page also allows `IOC`
and `FOK`.

## Capital flow

Binance announced `GET /sapi/v2/margin/capital-flow` on
[2026-12-03](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-12-03).
The v1 read stays bound: Binance will deprecate it "at a later date (date TBD)".
Checked **2027-01-01** against the
[v2](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-cross-isolated-margin-capital-flow-v2)
and [v1](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/account#query-cross-isolated-margin-capital-flow)
pages.

| | `query_cross_isolated_margin_capital_flow` (v1) | `query_cross_isolated_margin_capital_flow_v2` |
| --- | --- | --- |
| Reply | An array | `rows`, highest `id` first, and `next_from_id` |
| `from_id` | Returns records **above** it | Returns records **below** it |
| Next page | Not described | Pass `next_from_id`. Without one, the range holds no more data |

Each is a signed `USER_DATA` read that costs 100 of its endpoint's own 12,000 IP weight
a minute, so the two never share a budget. Each returns at most 1,000 rows a page (500 by
default) from the last 90 days. A range longer than seven days is refused before sending.

- `from_id` never extends the time range. For older records, move `start_time` and
  `end_time` back.
- Without either time, Binance reads the seven days before each request. Set both while
  paging, so that every page reads the same range.
- `symbol` is required to read isolated records, and v2 rows name it only for isolated
  margin. The v1 page does not say when a row omits it, so it is optional there too. No signed
  v1 reply has been read; [`margin_v1_capital_flow_states_its_symbols`](live-checks.md#checks-that-need-the-operator)
  counts the rows with and without it when the operator runs it.
- `note` is absent unless it applies. Both pages and the
  [change log](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-07-10)
  list `INSTITUTIONAL_LOAN_TRANSFER`, `INSTITUTIONAL_LOAN_BORROW` and
  `INSTITUTIONAL_LOAN_REPAY`. Like `type`, it stays text, so that a value Binance adds
  later still decodes.

## Socket coverage and lifecycle

`RiskStream` uses the separate documented `wss://margin-stream.binance.com`
route for **cross margin only**, with native margin level/status and liability
principal/interest events. Caller-owned REST listen keys require explicit
renewal. The recommended trade stream uses `WsClient` on
`wss://ws-api.binance.com:443/ws-api/v3` and the unauthenticated
`userDataStream.subscribe.listenToken` method, charging its documented weight
of 2. `ListenToken::new` accepts externally issued native receipts with explicit
source scope. REST token issuance sends a valid `X-MBX-APIKEY` header, without a signature or
timestamp: the [token page](https://developers.binance.com/en/docs/products/margin-trading/listen-token-data-stream)
lists neither parameter. The page names no security type. The one it replaced, read on
2026-10-11, named `USER_STREAM`, which the general security table defines as key only. The
token page's hash is pinned in the snapshot. Missing credentials refuse before admission
or network IO. Empty tokens, missing expiry and negative expiry in a 200 issuance
response fail decoding with an unknown mutation outcome, original status and quota
evidence, and no retry.
Tokens retain the scope selected by `isIsolated` (cross when false or absent),
without deriving it from symbol presence, and millisecond expiry. Reissuing a
token and subscribing again is explicit; no reconnect or replay is automatic.
The subscription acknowledgment's expiry is retained exactly: the official
example's magnitude differs from the REST millisecond example, so it never
overrides REST token authority.

Margin-native event DTOs are generated from the separately pinned stream
catalog. Execution reports, balance deltas, partial free/locked updates,
order-list status, listen-key expiry and token termination remain visible.
The [September 25 announcement](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-09-25)
also supplies payload decoders for `marginLevelChange` and `liabilityChange`,
effective October 14. These retain exact margin level, status, native change kind
(`BORROW`, `REPAY`, `INTEREST`, `DEBT_CHANGE`, or unchanged future spelling), and
ordered per-asset exact `p`/`i` amounts. The lowercase event kinds remain distinct
from legacy uppercase risk events. Required fields and financial values fail
explicitly when malformed; a symbol, asset or client order ID that its type refuses is
[kept as sent](behaviour-guide.md#identities-on-stream-events). Partial liability
arrays never replace an
account. The payload alone never says which margin account it belongs to; see
[the account an event belongs to](#the-account-an-event-belongs-to).
Unknown events retain original evidence; malformed known events produce an
explicit nonterminal `RecordLoss` naming the event kind, the field and the type
expected there; later messages keep the open generation without
acknowledgement. Actual transport or session failures still end with `Gap` and
`Retired`. Every event and late reply retains its socket generation;
late subscription replies retain caller correlation and quota metadata. Unexpected
raw stream-control answers retain control kind, caller streams and the complete
result alongside an explicit typed failure; Margin exposes no raw control API.
Ingress is unbounded and source ordered with depth, oldest-item age and progress
metrics. Age/backlog and ordinary silence never claim a continuity gap.
Drivers are returned to the caller: run them on the caller's runtime, request
close, drain accepted events through `Retired`, then join the driver.
The documented control-message/connection caps and ping/pong requirements are
handled by the shared socket transport. No market-data book is invented for
Margin; consumers can use the existing Spot market-data capability explicitly.

## V2 user-data stream

`UserDataStream` serves the listen key of `/sapi/v2/margin/listen-key`, which
Binance says "is available to all users, whereas the legacy listenKey remains
supported for existing users only". New and migrated accounts receive `-3086` from
the v1 key and listen-token operations; both older paths are unchanged here.

### What Binance publishes

Checked **2026-12-22**. The exact wording is pinned in
`user_data_stream_v2` of `schema/margin-streams.json`.

| Fact | Evidence |
| --- | --- |
| `POST`, `PUT`, `DELETE /sapi/v2/margin/listen-key` | [Change log 2026-09-25](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-09-25) |
| API key header only, no signature or timestamp | Security type `USER_STREAM` in the [REST schema](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/user-data-stream) and [General Info](https://developers.binance.com/en/docs/products/margin-trading/general-info) |
| No parameters, not even the key | REST schema |
| Weight 1 per IP, each endpoint with its own 12,000 a minute | REST schema `x-ip-weight`, General Info |
| `POST` answers `{"listenKey": ...}`; `PUT` and `DELETE` answer 200 with no documented body | REST schema |
| Each `PUT` "extends the listen key validity for 1 hour" | REST schema |
| `DELETE` is followed by an `eventStreamTerminated` message | REST schema |
| Socket at `wss://fstream.binance.com/private/ws/<listenKey>` | Change log 2026-09-25 |
| 300 connections per five minutes per IP; five incoming messages a second, pings and pongs included | General Info |
| Cross and isolated events on one key | [Change log 2026-11-24](https://developers.binance.com/en/docs/products/margin-trading/change-log#2026-11-24) |

### What Binance does not publish

None of these is borrowed from Futures, Spot or the v1 key:

- **How long a new key is valid.** `KeyValidity::Unstated` until a renewal is
  recorded. Renew straight after issuing a key to hold a documented hour.
- **Whether a second `POST` returns the same key**, extends it or ends the old one.
- **What the venue sends when a key lapses.** `eventStreamTerminated` is documented
  after `DELETE` only. `listenKeyExpired` is documented for the older key only; if it
  arrives it ends the generation, with its fields left uninterpreted.
- **How long a connection may live, and the ping interval.** The client applies no
  maximum age, answers every ping, and reports a venue close as `Gap`.
- **Which counter a connection is charged to**: Margin's 300 per five minutes is
  documented without saying whether it covers this host or is shared with Spot.
- **Which account an event belongs to**, for every kind but two.

### Key and connection lifecycle

1. `start_user_data_stream_v2` issues a `UserDataListenKey`, redacted, and zeroized on
   drop except for [the copies its libraries make](../SECURITY.md#api-keys-listen-keys-and-signatures-in-memory).
2. `UserDataStream::connect` returns a handle, the events and a driver. The caller
   runs and joins the driver; no task is started.
3. `keepalive_user_data_stream_v2` returns a `ListenKeyRenewal`, valid for one hour
   counted from the request, so a delayed reply never overstates it. Binance's
   Chinese text says the same: "有效期延长至本次调用后1小时。" (valid until one hour
   after this call). Pass it to `record_renewal`. Nothing renews by itself.
4. The generation ends with `KeyEnded` when the venue ends the key or when the
   recorded hour passes without another recorded renewal, then with `Retired`.
   Events accepted earlier are delivered first. A venue close is a `Gap`.
5. A new key and connection are the caller's decision. A new generation inherits
   nothing, so read the accounts again.

Each operation is sent once. A lost or malformed reply is an unknown outcome and
yields no renewal evidence. `PUT` and `DELETE` name no key: they act on the
account's key, so closing it ends every stream that uses it, in any process, and a
renewal must be recorded only on a stream of the same account. Renewal evidence is
void once a newer key may have been issued for the account, by any process: the
renewal may have extended the newer key and not this stream's.

The recorded hour is measured on both the monotonic and the wall clock, and ends
with whichever passes first. The monotonic clock stands still while the machine
sleeps, so a running driver compares the wall clock at least once a minute, and
every read of `key_validity` compares it at once. A wall clock set forward therefore
ends the evidence early. A key end sent by the venue shows in `key_validity` only
once `recv` has returned it.

### Holds and the connection limit

`fstream.binance.com` is the USDⓈ-M stream host, so the production Futures pool
governs this socket. That pool is checked before dialling, and a `429` or `418` from
the host holds it: Futures requests and cancels wait, Spot and Margin ones do not. A
Spot hold does not stop the stream. Release an untimed ban through a USDⓈ-M or
COIN-M configuration of the same registry, or through the owner given to
`WsConfig::user_data_budgets`.

The documented 300 connections per five minutes are counted together with the other
Margin and Spot sockets, in the connection window of the Spot pool or of
`WsConfig::budgets`. Binance does not publish which counter it charges. Only that
window is shared; holds are not.

#### The risk stream host

Which limit covers `margin-stream.binance.com` is **unpublished** (checked
**2026-12-22**; the wording and page hashes are pinned in `risk_data_stream_limits` of
`schema/margin-streams.json`):

- The [risk stream page](https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream)
  states no request, connection or ban limit.
- The [change log entry](https://developers.binance.com/en/docs/products/margin-trading/change-log#2023-12-22)
  that introduced the host states none either.
- Margin's [general page](https://developers.binance.com/en/docs/products/margin-trading/general-info)
  allows 300 connections per five minutes per IP. It names no host, and does not say
  that a refusal on one host applies to another.

The client therefore gives the host a pool of its own, `VenuePool::MarginRisk`, which
holds only what that host answers. A `429` or `418` there stops every client of the
registry from dialling it again and holds no Spot, Futures or Margin request or
cancel. A hold on another host does not stop the risk stream. Its connections are
counted in the same shared window as the v2 stream's.

No other configuration draws on that pool, so whoever uses the risk stream owns two
things:

- **Releasing an untimed ban.** A `418` without a `Retry-After` holds the pool until
  `WsConfig::risk_hold_control().release_unknown_ban()`. No Spot or Futures release
  reaches it.
- **Pacing its own redials.** Only an answered refusal sets a hold. A ban that merely
  drops the connection, or never answers, sets none, and the next dial goes out at once.

`WsConfig::risk_budgets` selects another owner for the holds.

### The account an event belongs to

Since 2026-11-24 one key delivers cross and isolated events, which "use the same
format as cross margin".
No documented field names the account. Every event therefore carries an
`EventAccount`:

| Event | `account` |
| --- | --- |
| `marginLevelChange`, `liabilityChange` with documented fields only | `Cross`: "pushed for cross margin accounts only" |
| Either of them with any undocumented field, also inside a liability item | `Unknown` |
| `executionReport`, `listStatus`, `outboundAccountPosition`, `balanceUpdate` | `Unknown` |
| Any other kind | `Unknown` |

Do not read `Unknown` as cross, and do not derive the account from the symbol: the
same pair trades in both. Resolve an order event by its venue order ID `i`: match it
to the ID each placement returned, or read that order with `isIsolated` set each
way. Do not match on the client order ID. Binance calls it only "a unique id among
open orders", so it can repeat over time and in both accounts, and a cancellation
carries the cancel's own ID in `c` and the original one in `C`. A balance event can
only be resolved by reading the cross and isolated accounts.

## Sources and verification

- [Margin introduction and scope](https://developers.binance.com/en/docs/products/margin-trading/Introduction)
- [Margin transport, signing, timestamps and budgets](https://developers.binance.com/en/docs/products/margin-trading/general-info)
- [Margin REST catalog](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api)
- [Margin changelog and effective dates](https://developers.binance.com/en/docs/products/margin-trading/change-log)
- [Margin error codes](https://developers.binance.com/en/docs/products/margin-trading/error-code)
- [V2 listen-key operations](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/user-data-stream)
- [Risk stream lifecycle and events](https://developers.binance.com/en/docs/products/margin-trading/risk-data-stream)
- [Retained token issuance security contract](https://developers.binance.com/legacy-docs/margin_trading/trade-data-stream/Listen-Token-Websocket-API)
- [Retained authentication table](https://developers.binance.com/legacy-docs/margin_trading/general-info)
- [Recommended listen-token subscriptions and expiry](https://developers.binance.com/en/docs/products/margin-trading/listen-token-data-stream)
- [Native Margin stream event schemas](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/ws-streams/~schemas)

Synthetic, credential-free contracts exercise order/borrow validation, exact
asset balances and malformed fields, special-key redaction, body truncation,
unknown/refused mutations, shared SAPI/order quota evidence, token authority and socket
ingress/retirement. No live or credentialed mutation was invoked.
