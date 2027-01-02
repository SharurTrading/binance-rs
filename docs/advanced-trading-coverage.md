<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Advanced Trading coverage

All products were checked on **2027-01-02**, limits included, against the
[official catalog](https://developers.binance.com/en/docs/catalog). Where the pages of a
product state limits that Binance applies itself, its section below names them.
The Algo, Copy Trading and Alpha catalogs have moved since 2026-10-17, but no operation,
parameter, limit, enum or weight differs from the bindings.
These are provider-native bindings with deterministic local fixtures. They have
not been exercised against live Advanced Trading accounts. Catalog completeness
and synthetic fixtures do not establish live execution readiness.

| Module under `advanced_trading` | REST | Public stream definitions | Execution event kinds |
| --- | ---: | ---: | ---: |
| `portfolio_margin` | 114 | — | 12 |
| `portfolio_margin_pro` | 25 | — | 2 |
| `algo` | 12 | — | — |
| `copy_trading` | 2 | — | — |
| `alpha` | 6 | 13 | — |
| `stocks` | 18 | 6 | 1 |

Institutional Loan is excluded from the retail trading scope. External-wallet
withdrawal submission and destination configuration are excluded crate-wide;
read-only withdrawal records and internal Binance transfers remain available.
[Wallet coverage](wallet-coverage.md) lists the excluded existing operations.
`schema/advanced-trading-scope.json` records these scope decisions.

## Protocol facts and generation

Each product has independent `schema/*-rest.json`, `*-coverage.json` and
`*-error-codes.json` facts. Streaming products also have `*-streams.json`.
REST and stream facts retain the official schema URL, SHA-256 of the downloaded
YAML and check date. Examples, translations and provider prose are removed, except the parameter
notes that state a limit. A Chinese note is kept where it disagrees with the English one;
annotations retain exact financial types, native asset identity, conditional
absence and required reconciliation evidence. Each SAPI operation states whether its weight
counts by IP or by UID; the generator writes that into the binding and refuses an operation
without it. The generator is offline and uses
only Python's standard library and the pinned rustfmt:

```sh
python3 scripts/codegen/generate.py --check
```

The shared configuration machinery is sealed: each product alias fixes its own
production REST host, stream routes and budget pool. No demo endpoint or account
mode is inferred from another product. Callers can override secure endpoints or
exact loopback fixtures, supply an explicit proxy for REST, and share a named
account with `Config::with_pools_for_account`. Clients sharing a registry must
use the same clock. WebSocket transport refuses a configured HTTP proxy.

## Product contracts

### Algo Trading

[Algo REST catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api)
and [general info](https://developers.binance.com/en/docs/products/algo/general-info)
document separate Spot and Futures TWAP/VP operations on `api.binance.com`.
This service is separate from conditional Futures algo orders. Every placement
requires a caller-owned, exactly 32-character `ClientAlgoId`; the venue's optional
automatic ID generation is never used. Cancellations require `algoId` or
`clientAlgoId`. TWAP and Spot VP duration bounds are 300–86,400 seconds.
Quantities, execution amounts, prices and fees remain exact, with fee asset
identity preserved. `success: true` acknowledges the service request and does
not guarantee execution: query the corresponding native historical/sub-order
operations to resolve the final result. Binance applies these limits itself:

| Order | What Binance documents |
| --- | --- |
| [Futures TWAP](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api/future-algo#time-weighted-average-price-future-algo) | 30 open orders. A notional above 1,000 USDT and up to a maximum set by symbol. `quantity * 60 / duration` above the symbol's `minQty`. On a delivery contract, an end one hour before delivery |
| [Futures VP](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api/future-algo#volume-participation-future-algo) | 10 open orders. A notional above 10,000 USDT and up to a maximum set by symbol |
| [Spot TWAP](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api/spot-algo#time-weighted-average-price-spot-algo) | 20 open orders. A maximum notional set by symbol |
| [Spot VP](https://developers.binance.com/en/docs/catalog/advanced-trading-algo-trading/api/rest-api/spot-algo#volume-participation) | A notional of at least 1,000 USDT and up to a maximum set by symbol |

### Portfolio Margin

[PAPI REST catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api),
[general info](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/general-info)
and [user streams](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/user-data-streams)
define a separate account/API product at `papi.binance.com`. UM, CM and Margin
balances, asset identities, native position sides and stream business unit `fs`
remain separate evidence. Empty unavailable financial fields remain `None`;
reported zero remains exact zero. There is no fabricated position or portfolio
valuation. Account and balance updates remain partial native updates.

`marginAccountRepayDebt` takes `specifyRepayAssets` as a list of `Asset` and sends it as one
comma-separated value. An empty list and a member that holds a comma are refused.

Order/list submissions require caller IDs for every native leg. Conditional
orders validate their native trigger/quantity/price combinations, hedge-mode
restrictions, close-position rules and GTD timing without supplying defaults.
[Portfolio Margin orders](#portfolio-margin-orders) lists the fields that an order type rules out.
All-symbol Margin open-order reads require a current caller-provided
`TradingSymbolCount`; its expiry is rechecked before sending and is never sent
to Binance. The request costs five weight units per currently trading symbol.

PAPI uses its own process IP/account pool. Its general-info page states 6,000
IP weight/minute and 1,200 orders/minute. Those explicit current limits take
precedence over the older 2,400-weight common-definition example. Parameter-dependent weights include all-symbol algo reads. OCO charges
two placements. Download-job creation is a mutation despite using GET and counts
against the documented calendar-month quota: ten order-history, five trade-history and
five transaction-history jobs, counted separately for UM and CM because each operation
states its own limit. The Futures products state other limits, including one they share
between markets; none of those applies here. Account order-limit queries adopt
the native per-minute limit without requiring an undocumented usage count,
preserve local usage and bind all clients sharing that account. BNB transfers enforce the rolling
10-per-10-minute ceiling; auto-collection enforces 500/hour. Other interfaces,
including the venue UI, may consume account capacity outside this process.

A history read is refused before sending when both times are sent and its range is longer than
its page allows, or ends before it starts:

| Operation under `/papi/v1/` | Longest range |
| --- | --- |
| [`cm/userTrades`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#cm-account-trade-list) | 24 hours |
| [`margin/myTrades`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#margin-account-trade-list) | Under 24 hours |
| [`um/userTrades`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#um-account-trade-list) | 7 days |
| [`um/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-um-orders), [`um/algo/allAlgoOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-um-algo-order-history), [`cm/algo/allAlgoOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-cm-algo-order-history), [`cm/conditional/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-cm-conditional-orders) | Under 7 days |
| [`margin/marginLoan`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-margin-loan-record), [`margin/repayLoan`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-margin-repay-record), [`margin/marginInterestHistory`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-margin-borrow-loan-interest-history), [`portfolio/interest-history`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-portfolio-margin-negative-balance-interest-history) | 30 days |
| [`portfolio/negative-balance-exchange-record`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-user-negative-balance-auto-exchange-record) | Three months, taken as 92 days |
| [`cm/income`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-cm-income-history) | 200 days |
| The six [download jobs](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-download-id-for-um-futures-order-history) | One year, taken as 366 days |

Checked **2027-01-02** against the English and Chinese notes of every read, the client also refuses:

| Read under `/papi/v1/` | Refused | What its page says |
| --- | --- | --- |
| [`cm/userTrades`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#cm-account-trade-list) | `symbol` with `pair`, or neither; `pair` with `fromId` | One of them must be sent, not both, and `pair` and `fromId` "cannot be sent together" |
| [`cm/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-cm-orders) | `symbol` with `pair`, or neither | One of them must be sent. Only the Chinese note adds that both cannot be |
| Reads of one order, its amendments or one order list | Neither the venue's id nor the client's | One of them must be sent. Both are sent: where a page says what happens then, `orderId` prevails |
| [`margin/marginLoan`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-margin-loan-record), [`margin/repayLoan`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-margin-repay-record) | Neither `txId` nor `startTime` | One of them must be sent. Both are sent: `txId` takes precedence |

The client sends [`um/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-um-orders) without an
`orderId` and leaves the decision to Binance. Its Chinese note asks for an `orderId` or an
`origClientOrderId`, but the read has no second parameter, and the English note says that it
then returns the most recent orders.

The page of [`margin/orderList`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-margin-accounts-oco) describes the client's id as
`listClientOrderId` but names the parameter `origClientOrderId`, so the client sends that one.

The two `userTrades` reads also refuse a `fromId` beside either time, as their pages say.
[`cm/positionRisk`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-cm-position-information) refuses `marginAsset` with
`pair`, which only its Chinese note rules out.

Binance applies the limits that depend on its clock or on prices. The English and Chinese notes
of a page do not always agree:

| Operation under `/papi/v1/` | What Binance documents |
| --- | --- |
| [`um/income`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-um-income-history) | Only the last three months, in both languages |
| [`cm/income`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-cm-income-history) | Only the last three months, in the Chinese note alone. Without times, the English note returns the last 200 days and the Chinese one the last 7 |
| [`um/order`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-um-order), [`cm/order`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-cm-order), [`cm/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-cm-orders) | Not an order that ended `CANCELED` or `EXPIRED` without a fill and was created over 3 days ago. For [`um/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-um-orders) only the Chinese note says so |
| [`cm/conditional/allOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-all-cm-conditional-orders), [`cm/conditional/orderHistory`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-cm-conditional-order-history) | Not such an order created over 7 days ago in the English notes, over 3 days ago in the Chinese ones |
| [`cm/positionRisk`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-cm-position-information) | Without `marginAsset` or `pair`, the English note returns only symbols in `TRADING` status, and the Chinese one every listed symbol and those being settled. So an empty reply may leave out a position on a contract that is delivering, settling or halted: read once per margin asset (or pair) of every contract you may hold before you call the account flat. That such a read lists those contracts is inferred from the note, not recorded live. In hedge mode the English note shows `LONG` and `SHORT`, and the Chinese one `BOTH` too, so treat a flat `BOTH` row as no position |
| [`um/algo/algoOrder`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-current-um-open-algo-order), [`cm/algo/algoOrder`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-current-cm-open-algo-order) | Not such an order created over 3 days ago, nor any order created over 90 days ago |
| [`um/forceOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-users-um-force-orders), [`cm/forceOrders`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#query-users-cm-force-orders) | Only the past 90 days, which the [2026-04-06 entry](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-04-06) of the change log says and the pages do not. Without `startTime`, the 7 days before `endTime` |
| [`margin/marginLoan`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-margin-loan-record), [`margin/repayLoan`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#query-margin-repay-record), [`margin/marginInterestHistory`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/account#get-margin-borrow-loan-interest-history) | Data from 6 months ago only with `archived` set to `true` |
| [`margin/repay-debt`](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#margin-account-repay-debt) | At most 50,000 USD a request |
| The six download links | Expire after 7 days |

The risk event has two names. The [user streams](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/user-data-streams)
page calls it `RISK_LEVEL_CHANGE`, and the
[stream catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/ws-streams)
calls it `riskLevelChange`. No frame has been recorded, so both decode to
`Payload::RiskLevelChange`, and `e` keeps the name that arrived.

Execution connects to `wss://fstream.binance.com/pm/ws/<listenKey>`. Listen-key
creation/keepalive/close use the PAPI API-key-only operations. The caller owns
renewal and reconnect; neither creates a continuity claim.

#### Portfolio Margin orders

Checked **2027-01-02**. The client refuses the orders of this table before sending, because a
Portfolio Margin page rules them out. Nothing is taken from the rules of Margin, Spot or Futures.

| Order | Refused | What its page says |
| --- | --- | --- |
| [Margin](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-margin-order) | `stopPrice` on a `LIMIT`, `LIMIT_MAKER` or `MARKET` | "Used with `STOP_LOSS`, `STOP_LOSS_LIMIT`, `TAKE_PROFIT`, and `TAKE_PROFIT_LIMIT` orders" |
| Margin | `icebergQty` on any type but `LIMIT`, `STOP_LOSS_LIMIT` and `TAKE_PROFIT_LIMIT` | "Used with" these three "to create an iceberg order" |
| Margin, [UM](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-um-order) and [CM](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-cm-order) | `price` on a `MARKET` | The [definitions page](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/common-definition), of Futures and Cross Margin: "`MARKET` orders have no price" |
| UM and CM | `priceMatch` on a `MARKET` | "only avaliable for `LIMIT`/`STOP`/`TAKE_PROFIT` order" |
| [OCO](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#margin-account-new-oco) that sells | A limit price that is not above the stop price | "Limit Price > Last Price > Stop Price" |
| OCO | `stopIcebergQty` without `stopLimitPrice` | Its stop order is then a `STOP_LOSS`, which the Margin order page leaves out of the iceberg types. The OCO page itself has no condition |
| [UM algo](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-um-algo-order), [CM algo](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-cm-algo-order) and [CM conditional](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#new-cm-conditional-order) | An activation price or `callbackRate` on any type but `TRAILING_STOP_MARKET` | "Used with `TRAILING_STOP_MARKET`" |
| CM conditional | `stopPrice`, or `priceProtect` `true`, on a `TRAILING_STOP_MARKET` | Both are "Used with" the four other types. `priceProtect` `false` is the default and is sent |

To catch a sign error before sending, the client also refuses a `quantity`, `quoteOrderQty` or
iceberg quantity that is zero or negative. That is wider than the
[error page](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/error-code),
which refuses a quantity "less than zero" (`-4003`) and, without naming a parameter, an amount
that is not positive (`-4055`).

The client does not check the sign of a price of these orders. The same page refuses a price
(`-4001`) and a stop price (`-4006`) below zero, so such an order is sent and its refusal is the
venue's. The page names no such error for a trigger price. Of an activation price it only says
"Invalid activation price" (`-4135`).

Were the venue to ignore a field of the table instead, an order meant to wait would trade at
once, or an order meant to keep to a price would trade at any. A `LIMIT_MAKER` iceberg is refused
here and sent on [Margin](margin-coverage.md#iceberg-orders), because only the Margin pages also
give an iceberg quantity to that type.

The pages leave the following open. The client sends it, and the venue answers:

- The prices of an OCO that buys. The page cuts its line off after "Limit Price", in English and
  in Chinese. Where the two prices of a pair lie around the last price is the venue's answer for
  either side.
- The time in force of an iceberg. No Portfolio Margin page asks for `GTC`, as Margin does.
- A time in force on a type that does not require one. The algo pages say that it "can be sent"
  with `STOP` and `TAKE_PROFIT`, not that it cannot with the others. Error `-1114` refuses one
  "when not required" without naming a type. This includes `stopLimitTimeInForce` without
  `stopLimitPrice`.
- A `price` on a `STOP_LOSS`, a `TAKE_PROFIT` or a conditional order that executes at market.
- On an algo order, `priceMatch` with any type, and `triggerPrice` or `priceProtect` on a
  `TRAILING_STOP_MARKET`. Its pages name no types for them.
- An amendment of a [UM](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#modify-um-order)
  or [CM](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin/api/rest-api/trade#modify-cm-order)
  order with `priceMatch` and no `price`. The page requires a price, but the change log counts
  `priceMatch` among the ways to amend: for UM in the entry of
  [2024-09-06](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2024-09-06),
  for both in that of [2025-10-21](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2025-10-21).
  [The evidence](futures-modify-order-evidence.md#portfolio-margin)
  has the sources. USDⓈ-M and COIN-M modifications still need a price.
- `goodTillDate` with another time in force than `GTD`. The pages call it the cancel time for
  `GTD` and mandatory there, but do not say that the others cannot have one.

### Portfolio Margin Pro

[Pro REST catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api)
and [user streams](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin-pro/user-data-streams)
retain their own SAPI account models, collateral tiers, SPAN fields and risk
updates. BNB transfers enforce two calls per rolling ten minutes, independently
of endpoint weight; auto-collection enforces 500/hour. SAPI IP/UID endpoint
weight scopes remain shared with the other SAPI clients. Execution connects to
`wss://fstream.binance.com/pm-classic/ws/<listenKey>`; the documented key is
issued through the existing USDⓈ-M `POST /fapi/v1/listenKey` binding. The
[bankruptcy loan repayment history](https://developers.binance.com/en/docs/catalog/advanced-trading-derivatives-trading-portfolio-margin-pro/api/rest-api/account#query-portfolio-margin-pro-bankruptcy-loan-repay-history) is refused
before sending when its range is longer than 360 days.

### Copy Trading

[Copy Trading REST catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-copy-trading/api/rest-api)
provides the two signed Futures lead-trader status and symbol-whitelist reads.
The service's native string response code, boolean status, timestamps and
base/quote assets remain visible; no order-copying strategy is implemented.

### Alpha Trading

[Alpha REST catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/rest-api),
[general info](https://developers.binance.com/en/docs/products/alpha/general-info)
and [market streams](https://developers.binance.com/en/docs/products/alpha/websocket-market-data)
define public unsigned BAPI data on `www.binance.com` and the native
`wss://nbstream.binance.com/w3w/wsa/stream` endpoint. Callers obtain native
`ALPHA_<id><quote>` symbols from venue metadata; the crate does not infer them
from token display names. Token metadata, all 13 native streams, full-depth
`lastUpdateId`/`U`/`u`/`pu`, and twelve-column klines are retained exactly.
UI-only partial depth and full depth remain distinct kinds; no local book is
built, synchronized or substituted for the other kind. A
[contract kline stream](https://developers.binance.com/en/docs/catalog/advanced-trading-alpha-trading/api/ws-streams/~#contract-kline-stream)
is subscribed with its address and chain ID in lowercase, as the page names it.

Alpha's current pages specify no numeric weight or message ceiling. The Alpha
pool therefore imposes no invented venue ceiling, retains venue cooldowns, and
can enforce an explicit caller-provided raw-request budget. Financial magnitudes
outside Decimal's representable range fail decoding rather than rounding.

### Stocks Trading

[Stocks REST catalog](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api),
[general info](https://developers.binance.com/en/docs/products/stocks/general-info)
and [stream protocol](https://developers.binance.com/en/docs/products/stocks/websocket-streams-general-info)
define native equity tickers, USD prices and separate quote assets. Order
validation follows the documented LIMIT/MARKET × BUY/SELL field matrix,
two-decimal limit-price ceiling and fractional GTC session restriction. The
caller must separately accept the venue's disclaimer; the client never accepts
it automatically. Trading and tokenization submissions require caller IDs.
Mint/redeem are internal venue conversions and expose no withdrawal destination.

The catalog gives each of the 18 operations a weight of 1 and does not say whether it counts
by IP or by UID. The client counts it by IP. That is inferred: the
[general info](https://developers.binance.com/en/docs/products/stocks/general-info#rate-limits)
puts the product under "the shared SAPI weight / IP limits" and names UID only for the three
request caps. `schema/stocks-rest.json` records this beside each operation. A history page
takes at most 100 records.

SAPI endpoint weight and additional UID request caps both bind: 200 order, 200 redeem
and 50 mint requests/minute, conservatively enforced as rolling windows.
Binance's pages disagree on the redeem limit, checked 2027-01-02. The
[change log of 2026-07-30](https://developers.binance.com/en/docs/products/stocks/change-log#2026-07-30)
raises it from 50 to 200, and the
[endpoint's catalog page](https://developers.binance.com/en/docs/catalog/advanced-trading-stocks-trading/api/rest-api/tokenized#tokenized-redeem)
says 200. The [general info](https://developers.binance.com/en/docs/products/stocks/general-info#rate-limits)
still says 50, the limit of the first release. That page has fallen behind before: it puts
`fee` in the trade history, which the
[change log of 2026-08-12](https://developers.binance.com/en/docs/products/stocks/change-log#2026-08-12)
removed. So 200 is the later statement, and the client holds it.
Latest quote's documented empty HTTP body returns `None`; a malformed nonempty
quote fails explicitly. Native failed submission statuses become typed venue
errors. Accepted `S` receipts and in-flight `P` conversions remain native evidence
and do not establish a fill or completed conversion.

Public stocks streams use `wss://nbstream.binance.com/equity/ws`; execution uses
`/equity/ws/<listenKey>@orderReport`, keeping token-bearing names redacted.
The dedicated key-creation/renewal operation is explicit and caller-owned.

## Change log 2026-09-01 to 2027-01-01

Binance publishes one derivatives change log for Portfolio Margin, Portfolio Margin
Pro, Options and the Futures products. Every entry in this period that names
Portfolio Margin or Portfolio Margin Pro is listed here. The one Options entry is in
[Options coverage](options-coverage.md#change-log-2026-09-01-to-2027-01-01); the
other entries name only Futures products.

| Entry | What the venue changed | In this client |
| --- | --- | --- |
| [2026-11-28](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-11-28) (effective 2026-12-16) | Portfolio Margin: six `/papi/v1/cm/algo/` operations and `ALGO_UPDATE` for COIN-M; the seven `/papi/v1/cm/conditional/` operations are deprecated | The six operations are bound: `newCmAlgoOrder`, `cancelCmAlgoOrder`, `cancelAllCmAlgoOpenOrders`, `queryCurrentCmOpenAlgoOrder`, `queryAllCurrentCmOpenAlgoOrders` and `queryCmAlgoOrderHistory`. The existing `AlgoOrderUpdate` event carries them with `fs` `CM`. The conditional operations are still in the catalog, so they stay, and their documentation names the deprecation |
| [2026-11-24](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-11-24) (effective 2026-11-27) | Portfolio Margin: COIN-M order, trade and transaction history download jobs | The three job and three link operations are bound, with the weights, one-year range and monthly limits the catalog states |
| [2026-11-17](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-11-17) (effective 2026-11-23) | `openOrderLoss` states one account total of spot open-order loss in USD, `o`, instead of the per-asset array `O`. Binance checks it every 5 seconds and sends it when its absolute value moves more than 5% | `OpenOrderLossEvent::o` is the exact total. A message without `o` is reported as malformed. The total covers the account's relevant spot open orders, as the [user streams page](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/user-data-streams#event-openorderloss-update) states, so the event names no asset |
| [2026-11-17](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-11-17) (effective 2026-11-23) | `GET /sapi/v2/portfolio/retail/collateralRate` states tiered collateral rates for Portfolio Margin; `GET /sapi/v1/portfolio/collateralRate` will be deprecated later, with no date | Bound as `getPortfolioMarginTieredCollateralRates` in `portfolio_margin_pro`, where the catalog lists it. The v1 read stays |
| [2026-10-23](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-10-23) | `callbackRate` of a `TRAILING_STOP_MARKET` UM algo order may reach 20 | `newUmAlgoOrder` and `newCmAlgoOrder` accept 0.1 to 20. `newCmConditionalOrder` keeps its documented 0.1 to 5 |
| [2026-10-21](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-10-21) (effective 2026-10-28) | UM and CM income history no longer take `page` | Both setters are gone; a read is located by `startTime` and `endTime` |
| [2026-10-15](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-10-15) | Portfolio Margin and Portfolio Margin Pro: asset collection takes `amount` with `futureType`, the wallet to target; `OPTION` is for SPAN only | Both operations refuse one without the other before sending. With neither, the collection covers all wallets as before |
| [2026-10-09](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/change-log#2026-10-09) | UM `leverage` has no fixed maximum of 125; the symbol's first bracket states it | `changeUmInitialLeverage` keeps the floor of 1 and leaves the ceiling to the venue. The catalog still states 125 for CM, so `changeCmInitialLeverage` keeps it |

The catalog checked on 2027-01-01 also differs from the one checked on 2026-10-17
where the change log is silent: Portfolio Margin Pro's `POST /sapi/v1/portfolio/repay`
and `POST /sapi/v1/portfolio/repay-futures-negative-balance` no longer take `from`.
Both setters are gone. The catalog's notes now fix the source instead: the bankruptcy
loan is repaid with USDT moved from the Spot account to the Cross Margin account, and a
Futures negative balance is repaid from the Cross Margin account.

## Stocks change log 2026-10-17 to 2027-01-02

| Entry | What the venue changed | In this client |
| --- | --- | --- |
| [2026-11-25](https://developers.binance.com/en/docs/products/stocks/change-log#2026-11-25) | `GET /sapi/v1/equity/corp-action/history` and `GET /sapi/v1/bstocks/corp-action/history` list the balance changes corporate actions made | Bound as `corporateActionRecords` and `bstocksCorporateActionRecords`. `limit` is required, and one of `lastTime` and `lastId` without the other is refused before sending. Binance calls the two reads equivalent, yet documents `EQ_AAPL` as an asset code on one and `AAPLB` on the other. Whether one returns the records of the other is not established, so do not add them together |
| [2026-11-24](https://developers.binance.com/en/docs/products/stocks/change-log#2026-11-24) | `tokenizedAssetSettleWalletType` chooses the wallet a tokenized asset settles in: `MAIN` (Spot) or `CARD` (Funding) | `placeEquityOrder`, `tokenizedMint` and `tokenizedRedeem` take it. Unless the caller sets it, it is not sent and Binance uses `CARD`. The mint and redeem replies, the conversion status and the conversion history state the wallet as an optional field |
| [2026-11-18](https://developers.binance.com/en/docs/products/stocks/change-log#2026-11-18) | The order history returns `limitPrice` and `avgFilledPrice` as the broker reports them, for every order type | Both were already separate optional decimals, and the order type is the venue's text, so the stop-limit types decode |
| [2026-11-12](https://developers.binance.com/en/docs/products/stocks/change-log#2026-11-12) | The price stream states `lrc`, the latest completed regular close, and `prc`, the one before it | Both are typed as exact optional decimals. `prc` is absent beside `lrc` when a symbol has completed one regular trading day only |

The rest of the catalog checked on 2027-01-02 states the operations, parameters and reply
fields it stated on 2026-10-17.

## Transport, ownership and verification

Every REST call uses a caller deadline. Mutations are attempted once, with safe
rate/status and caller identity evidence retained after failure. Unknown errors,
HTTP 408, ambiguous 5xx, truncated replies and undecodable receipts remain uncertain.
Portfolio Margin's exact documented HTTP 503 refusal messages and code -1008
remain definitive rejections, without automatic replay. Each product's
`*-error-codes.json` sorts every code of its own error-code page into refusals and codes
that leave the outcome open. Binance serves Algo, Alpha and Copy Trading the same page as
Wallet, Convert and Sub Account, so those share one list. On Portfolio Margin the
repayment codes `51017` and `51018` refuse a repayment only, never an order or a cancel.

`Streams::connect(config)` opens a public socket without subscriptions. Run the
returned driver on the caller's runtime, then call `subscribe` with native typed
stream names. Execution uses a separate `Streams::user_data` connection. Close,
drain through `StreamEvent::Retired`, and join the driver. Ingress is unbounded
and source ordered, with lag diagnostics and explicit gaps. No reconnect,
resubscription, renewal, mutation replay or background runtime is hidden.
Known malformed financial evidence fails, except for some
[identities that their type refuses](behaviour-guide.md#identities-on-stream-events). These
stay on the event as sent: every symbol, asset and client order ID of an order, fill,
balance, liability or position event, the account alias, each token's name and contract in
Alpha's `tickerList`, and the reference-only asset code of the Stocks `price`, `tradability`
and `tradingStatus` events.
Future events/fields remain redacted native evidence. Raw frames carry no fabricated
combined-stream identity. A `RecordLoss` names the redacted combined-stream name its
envelope carried, and none for a raw or execution frame. For a known event it also names
the event or stream kind, the field that failed and the type expected there.

`tests/advanced_trading_contract.rs`, `tests/advanced_streams_contract.rs`,
`tests/stocks_contract.rs` and `core::rate::rolling` fixtures cover native routes, exact financial parsing,
caller identities, conditional orders, empty quotes, rolling quota boundaries,
all-symbol authority expiry, subscription correlation and joined retirement.
All ordinary verification is synthetic and credential-free. No live trading,
account-mode change, tokenization, transfer or withdrawal is performed.

Portfolio Margin alone documents a 24-hour stream lifetime. Alpha, Stocks and
Portfolio Margin Pro impose no numeric lifetime in these sources, so the client
does not retire them on an inferred timer. Listen-key renewal remains caller-owned.
Stocks caller IDs retain the documented 32–36-character ASCII alphanumeric,
underscore and hyphen grammar. The legacy formatted `totalAvailableBalance` field
in the Pro REST account response stays in `extra`; documented replacement fields
remain exact decimals. HTTP 200 business failures become typed venue errors;
unknown execution statuses remain uncertain. Aggregate Stocks cancellation code
486447 preserves partial outcome without inventing per-order results. Under HTTP 408
or 5xx that code, like a submission status `F`, leaves the outcome uncertain.

Read-only probes on 2026-10-16 did not establish authenticated live coverage.
The crate's configured-proxy probes failed before response headers. Independent
requests using the environment's trusted HTTP stack received HTTP 451 from both
demo time endpoints and HTTP 200 (`000000`, `success: true`) from public Alpha
exchange information. No live mutation was attempted.
