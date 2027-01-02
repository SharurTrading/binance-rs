<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Options protocol coverage

The provider-native `options` module implements the current Options EAPI catalog:
44 REST operations, 10 routed market subscriptions, and six private event kinds.
This is Options coverage; these models do not reinterpret contracts as Spot pairs
or linear/inverse Futures. Catalog cardinality describes callable bindings, not
permission to trade, availability on every environment, or venue acceptance.

## Evidence

Protocol facts were checked on 2027-01-02 against the official
[REST catalog](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/rest-api),
[stream catalog](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/ws-streams),
[general information](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info),
[error codes](https://developers.binance.com/en/docs/products/derivatives-trading-options/error-code),
[stream connection contract](https://developers.binance.com/en/docs/products/derivatives-trading-options/websocket-market-streams/Connect),
[user-data semantics](https://developers.binance.com/en/docs/products/derivatives-trading-options/user-data-streams).

Pinned source digests and normalized wire facts live in `schema/options-rest.json`,
`schema/options-streams.json`, `schema/options-error-codes.json`, and
`schema/options-environments.json`; the latter pins current Options endpoint hosts
against the official pages, checked 2027-01-02, and the baseline limits that production stated
that day. Generated coverage records each operation and route in
`schema/options-coverage.json`.
Generated bindings are reproducible with `python3 scripts/codegen/generate.py`.
Financial strings and numbers deserialize directly to exact `Decimal`, including
Greeks, strike prices, quantities, fees and underlying units. Unrepresentable data
returns an error; it is never rounded through a floating-point intermediate. One amount is not a
`Decimal`: the open interest in USDT, `h` on the stream and `sumOpenInterestUsd` over REST. On
2027-01-02 production sent values of up to 30 digits there, more than a `Decimal` holds, in 10
of 24 events. `options::wire::WideDecimal` is read from the same strings and numbers and keeps
every digit. Its `to_decimal` answers `None` where the number does not fit.

Exchange information and mark prices also differ from their pages. On 2027-01-02 production and
the test environment named `nakedSell` on each contract and on no symbol, where the page has it
on the symbol, so it is optional on both. The test environment left `riskFreeInterest` out of two
mark prices, so that is optional too.

## REST and execution

REST includes account funding and margin information; public exchange information,
index, mark/Greek, exercise, depth, trades, candles, tickers and open interest; native
order submission, query/history and cancellation; batch operations; commissions,
positions and exercise records; market-maker block trades, protection and kill
switches; listen-key creation/renewal/closure; and the catalog's TradFi contract
operation. The latter is only its documented EAPI operation, not speculative
coverage of another product family.

Caller-supplied `clientOrderId` is mandatory for single and batch order placement.
The library preserves it in replies, metadata and uncertain-outcome errors. Native
order, trade, record, and block matching/settlement identities use private validated
newtypes; documented string-valued integer IDs keep their original wire form.
The catalog specifies signed 64-bit IDs without positive bounds; representable
zero and negative evidence remains intact and receives no inferred meaning.
Batch results retain every success, documented refusal, and unknown/malformed member in
input order. Native option symbols retain their full spelling; base, quote and
settlement assets come from exchange information. Financial account fields retain
their asset identities. No asset mapping is inferred from a contract's spelling.
Batch cancellation accepts exactly one nonempty identity list. The official
[downloadable REST schema](https://bin.bnbstatic.com/static/dev-docs/html/en/docs/catalog/core-trading-derivatives-trading-options/api/rest-api/1.0.0/schema.yaml)
explicitly forbids sending both lists in its Chinese parameter note; its English
note only states that at least one is required. Both notes remain in the snapshot.
`autoCancelAllOpenOrders` takes its `underlyings` as a list of `Symbol` and sends them as the
documented comma-separated value. An empty list and a member that holds a comma are refused.

Every mutation is attempted once. Timeouts, HTTP 408, truncated responses, undocumented
error codes, and the codes `schema/options-error-codes.json` lists as `never_definitive`
remain uncertain. So does every reply of HTTP 500 or above, except a `503` saying
"Service Unavailable." or "Internal error; unable to process your request. Please try
again.", which [general information](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info)
documents as a failed operation: it is a definitive rejection, pinned under
`definitive_http_503` in the same file. A caller resolves uncertainty with
venue reads. Block-trade creation has no documented client-order-ID input; its
returned matching and settlement keys remain native evidence, without inventing
an unsupported idempotency parameter.

`Config::new(environment)` selects explicit production (`eapi.binance.com`) or
the [documented Options testnet](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info#testnet-api-information)
(`testnet.binancefuture.com`) endpoints. The same Options documentation specifies
testnet stream routes on `fstream.binancefuture.com`: `/public/`, `/market/`, and
`/private/`. These native Options environment facts are pinned in
`schema/options-environments.json`. The documentation checked on 2026-10-11 named
`demo-fapi.binance.com` and `demo-fstream.binance.com`, which the USDⓈ-M
documentation still names for USDⓈ-M. On 2027-01-02 the test hosts answered every unsigned read,
and their market route sent events; [live checks](live-checks.md#public-reads-of-2027-01-02) says
which ones did not come.

Independent configurations share the process's Options IP pool for their environment.
`Config::with_pools(environment, &pools)` selects an explicit `WeightPools` registry;
Options, Futures, Spot, and SAPI pools and demo/production environments stay independent.
Every pool starts at what production states in its exchange information: 400 request weight and
100 orders a minute, and 30 orders per ten seconds, read on 2027-01-02. The
[general information](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info)
makes that statement the authority. The 2,400 and 1,200 a minute of the
[definitions page](https://developers.binance.com/en/docs/products/derivatives-trading-options/common-definition)
only show its format and are more than production admits. The test environment stated 6,000
weight and 6,000 orders a minute, and 300 orders per ten seconds. An exchange-information read
applies the stated limits to every client of the pool, so the larger ones hold from then on.
`Config::pool_usage` and `RestClient::pool_usage` report that shared authority, admitted usage, and reset timing.

Each independent configuration receives a separate account owner; clones share it.
`Config::budgets(owner.clone())` explicitly shares both IP and account authority;
`Budgets::for_account()` shares IP evidence while separating account scope.
`budget_limits` validates complete Options exchange-information rate authority,
requires both weight and order limits, and refuses unsupported intervals for an
explicit owner. Dynamic depth and symbol-dependent costs, order/batch counts,
response counters and cooldowns use the shared admission core.
History authority is rechecked before dispatch. For endpoints documenting three
months without a month-end convention, local admission refuses timestamps certainly
older than that window and leaves the boundary day to the venue; operator
timestamps are preserved exactly. Order history follows its documented five-day
window. Binance applies one more limit itself: a [single order](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/rest-api/trade#query-single-order) that
ended `CANCELED` or `REJECTED` without a fill is not found once it was created over three days
ago.

## Streams and depth evidence

The public and market routes are `/public/stream` and `/market/stream`; execution
uses `/private/ws/<listenKey>`. Distinct routes use distinct sockets. The current
Options contract allows 200 streams per socket and 10 incoming control messages
per second. The driver answers received pings, preserves accepted ingress in source
order without a fixed queue cutoff, exposes queue lag diagnostics, and reports
nonterminal `RecordLoss` for malformed complete messages, naming the market stream
the envelope carried (never a user-data envelope's name) and, for a known event, its
kind, the field that failed and the type expected there, terminal transport/session
`Gap` notices and socket generation boundaries. The caller runs
and joins the driver, closes it explicitly, and drains its terminal boundary.

Private events are `ACCOUNT_UPDATE`, `BALANCE_POSITION_UPDATE`,
`ORDER_TRADE_UPDATE`, `GREEK_UPDATE`, `RISK_LEVEL_CHANGE`, and `listenKeyExpired`.
`ORDER_TRADE_UPDATE` and `BALANCE_POSITION_UPDATE` keep a symbol, asset or client order
ID that its type refuses [as sent](behaviour-guide.md#identities-on-stream-events).
Changed balance/position entries remain partial updates. Commission asset identity
is retained independently. `ACCOUNT_UPDATE` exposes its documented USDT valuation
unit; consumers retain symbol-to-settlement metadata for position-only records.
Listen keys last 60 minutes and renew through REST; the caller owns renewal timing
and reconnection. Renewal does not assert continuity. Unknown future events are
retained with redacted diagnostics. No undocumented WebSocket trading API is
exposed.

Native depth payloads retain exact signed price/quantity pairs, snapshot
`lastUpdateId`, and stream `U`, `u`, and `pu` evidence. Finite snapshot rows remain
the venue's supplied rows. Consumers own depth bootstrap, continuity checks, and
any local book construction.

The open-interest stream is `<underlying>@optionOpenInterest@<expirationDate>`; its
event type is still `openInterest`.

## Change log 2026-09-01 to 2027-01-01

The derivatives change log has one entry in this period that names Options. The other
entries are covered in [Advanced Trading coverage](advanced-trading-coverage.md#change-log-2026-09-01-to-2027-01-01)
or name only Futures products.

| Entry | What the venue changed | In this client |
| --- | --- | --- |
| [2026-10-08](https://developers.binance.com/en/docs/products/derivatives-trading-options/change-log#2026-10-08) | `GET /eapi/v1/bill` names the option `symbol` on contract-related records, not on other types such as `TRANSFER` and perhaps not on older records | `AccountFundingFlowResponseItem::symbol` is optional: `Some` when the venue names the contract, `None` when it does not |

The documentation checked on 2027-01-01 also differs from the earlier checks where the
change log is silent. The open-interest stream was `<underlying>@openInterest@<expirationDate>`
on 2026-10-10, and the test environment moved to the hosts named above. Both follow the
current pages. On 2027-01-02 production sent events under the new stream name only; it accepted a
subscription to the old one and sent nothing.

## Validation

Credential-free public contracts cover native identity and required order inputs,
exact and malformed decimals, batch partial evidence, partial balance identity,
native rate authority, process-wide IP sharing and explicit registry/environment
isolation, separate and explicitly shared account ownership, documented environment
hosts, cancellation identity member validation, single-attempt body loss and error-code classification,
source-ordered private ingress and joined retirement, native required nested
inputs, history admission, and native depth snapshot/update IDs and signed exact
decimals. All network fixtures are loopback.
Live mutation or credentialed verification is not performed by normal tests. What the venue
itself was asked is in [live checks](live-checks.md).
