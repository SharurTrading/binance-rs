<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Native response enumerations

Response enums are generated from cited schema components. Documented string
values, and values [recorded from the venue](#futures-contract-types-and-statuses),
have named variants; `Unknown(String)` retains any other spelling exactly,
including case, whitespace, and empty strings. Wallet integer enums retain the
native JSON integer through named variants and `Unknown(i64)`. Neither decoder
assigns a trading policy to an unknown value. Wrong JSON types fail decoding.

This is a breaking response API change: formerly textual fields and collections
now contain their product's enum, and documented Wallet integer fields contain
integer enums. Use `as_str()` for string enums and `value()` for integer enums.
Outgoing constructors retain their native string/integer inputs and validation.

## Mapped evidence

| Product | Response fields | Primary value definitions |
| --- | --- | --- |
| USD-M | Order side/type/status, position side, time in force, working type, price match, STP; exchange-information order types, times in force, filter types; execution/algo/account reason events and kline intervals | [Common definitions](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/common-definition), [user-data events](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/user-data-streams), [new order and algo order](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/trade) |
| COIN-M | Same native order categories, its own interval/filter lists, and execution/account reason event values | [Common definitions](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/common-definition), [COIN-M user-data events](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams) |
| COIN-M algo orders | Algo status and type on algo orders and `ALGO_UPDATE` | [COIN-M user-data events](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/user-data-streams), [COIN-M new algo order](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order) |
| Spot | Order/list/execution statuses and types, side, time in force, contingency, STP, permissions and nested permission sets, allocation type and working floor | [Official enum inventory](https://raw.githubusercontent.com/binance/binance-spot-api-docs/master/enums.md) |
| Spot | Kline intervals, including distinct `1m` and `1M` | [Official streams](https://raw.githubusercontent.com/binance/binance-spot-api-docs/master/web-socket-streams.md#klinecandlestick-streams-for-utc) |
| Wallet capital | Deposit/withdraw statuses, transfer direction, wallet type and capital deposit travel-rule status | [Deposit history](https://developers.binance.com/legacy-docs/wallet/capital/deposite-history), [withdraw history](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#withdraw-history), [its earlier page](https://developers.binance.com/legacy-docs/wallet/capital/withdraw-history) |
| Wallet local entities | Withdrawal status, local travel-rule integer status and overall verification string status | [Travel-rule catalog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule) |
| Wallet | System status, cloud-mining payment/refund type and status, universal-transfer type | [System status](https://developers.binance.com/legacy-docs/wallet/others/system-status), [asset catalog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset) |
| Convert | Native `orderStatus` on quote acceptance, status reads and history/open-order rows | [Convert trade catalog](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#accept-quote) |
| Sub Account | Account type on both sides of a universal transfer | [Universal transfer](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#universal-transfer), [change log](https://developers.binance.com/en/docs/products/sub-account/change-log) |

REST, WebSocket API and stream fields use the same product enum where their native
field has the same contract. Liquidation orders and continuous/index/mark-price
kline events retain their native surrounding payloads. COIN-M `EXPIRED_IN_MATCH`
and `LIQUIDATION` are documented by its own execution-event page. Its common
definitions omit USD-M-only `RPI`, `OTC` and the `1s` interval, so these
decode as unknown in COIN-M.

COIN-M `GTD` is a reply value only. The [all orders](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#all-orders)
reply shows it with a `goodTillDate`, so it decodes as `Gtd`. No COIN-M order page lists it
as an input, so every COIN-M order builder, batch members included, accepts `GTC`, `IOC`,
`FOK` and `GTX` only.

Neither futures market's common definitions list `GTE_GTC`. Each market's user-data
page names it and a [Demo recording](../tests/fixtures/demo-gte-gtc-2026-12-12.json)
carries it, so both decode it as `GteGtc`.

The Wallet withdrawal histories list one set of status codes, so all three use
`WithdrawStatus`. Status `5` has no listed meaning there and remains `Unknown(5)`.

USD-M and COIN-M account-update reasons use their own 17-value and 13-value
lists. USD-M-only reasons remain exact unknown values in COIN-M.

Capital deposit `travelRuleStatus` codes describe readiness/information required;
local-entity `travelRuleStatus` codes describe completed/pending/failed. They use
different enum types. Integer codes never become textual numbers on re-encoding.

Spot SBE already exposes `decode_api<T: DeserializeOwned>`. Decoding exchange
information as `spot::rest_models::ExchangeInfoResponse` now supplies the same
typed statuses, order types, STP modes and permission sets as JSON. Callers can
still explicitly request a dynamic JSON value. The pinned official
[Spot SBE 3:6 schema](https://raw.githubusercontent.com/binance/binance-spot-api-docs/master/sbe/schemas/spot_3_6.xml)
controls binary enum codes. A code that it does not list decodes to `Unknown` with the
number the venue sent, such as `Unknown("12")`; the decoder does not invent a venue
spelling for it. A synthetic exchange-information binary contract test exercises the typed
projection and preserves an unknown textual permission exactly.

## Fields without an enumerated response contract

USD-M/COIN-M `underlyingType` and `underlyingSubType` remain strings: common
definitions give examples rather than an exhaustive value inventory. Wallet daily
snapshot response `type`, universal-transfer row `status`, delegation
`transferType`, address-verification `status`, local-entity deposit
status fields and requirement-status fields retain their native string/integer
shape where their own endpoint documents only examples. An uppercase request
selector does not establish a lowercase response enum. Convert limit placement
and cancellation `status` fields likewise have examples (`PROCESS`, `CANCELED`)
without an enumerated list and remain strings. These are evidence limits of
[#78](https://github.com/SharurTrading/binance-rs/issues/78), not assumed status
semantics borrowed from another product.

Exchange-information `rateLimitType` and `interval` fields are typed for USD-M,
COIN-M and Spot. USD-M's own WebSocket documentation supplies `SECOND` in addition
to the common-definition `MINUTE`; COIN-M's cited sources list `MINUTE`. Spot's
pinned SBE enum schema supplies `CONNECTIONS` and `HOUR` in addition to its common
JSON inventory. Exact `Unknown` values remain available to the existing budget
readers through `as_str()`. This completes the response fields of
[#77](https://github.com/SharurTrading/binance-rs/issues/77) without changing
admission policy.

`map_response_enums.py` applies the response annotations reproducibly;
`generate.py` emits the types and checks their freshness. The public enumeration
contracts exercise each documented value, exact unknown round trips, refusal of
wrong wire types, representative native payloads and the Spot SBE projection.

## Futures contract types and statuses

Checked on 2027-01-01 for [#80](https://github.com/SharurTrading/binance-rs/issues/80). `ContractType` and `ContractStatus` name
every value that the market's own pages list
([USDⓈ-M](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/common-definition) and its [continuous klines](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#continuous-contract-kline-candlestick-data),
[COIN-M](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/common-definition)), and the values named in the table below. Any other value stays
exact `Unknown`.

Both markets' `!contractInfo` streams send the rows of both markets since the CM
migration, and mark each row with `st`: 1 is USDⓈ-M, 2 is COIN-M. The
[COIN-M stream page](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/ws-streams/market-data#contract-info-stream), the [USDⓈ-M stream page](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/ws-streams/market#contract-info-stream) and the
[integration notice](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/Important-CM-UM-Integration-Notice) say so. Each market's types therefore also name the
values that the other market's pages list.

| Market | Enum | Value | Evidence | Decodes to |
| --- | --- | --- | --- | --- |
| USDⓈ-M | `ContractType` | `CURRENT_WEEK`, `NEXT_WEEK` | On no page; recorded in USDⓈ-M Demo listings | `CurrentWeek`, `NextWeek` |
| USDⓈ-M, COIN-M | `ContractType` | `CURRENT_QUARTER DELIVERING` (with a space) | On no page; recorded in both markets' Demo listings | `CurrentQuarterDeliveringSpaced` |
| USDⓈ-M | `ContractType` | `CURRENT_QUARTER_DELIVERING`, `NEXT_QUARTER_DELIVERING` | Listed for COIN-M, whose rows the USDⓈ-M stream sends | `CurrentQuarterDelivering`, `NextQuarterDelivering` |
| COIN-M | `ContractType` | `TRADIFI_PERPETUAL`, `CURRENT_MONTH`, `NEXT_MONTH` | Listed for USDⓈ-M, whose rows the COIN-M stream sends | `TradifiPerpetual`, `CurrentMonth`, `NextMonth` |
| COIN-M | `ContractStatus` | `PRE_SETTLE`, `SETTLING`, `CLOSE` | Listed for USDⓈ-M, whose rows the COIN-M stream sends | `PreSettle`, `Settling`, `Close` |
| COIN-M | `ContractType` | `CURRENT_WEEK`, `NEXT_WEEK` | On no page; recorded in USDⓈ-M Demo listings only, and no page says the Demo streams are merged | `Unknown` |
| COIN-M | `ContractType` | `PERPETUAL DELIVERING` (with a space) | The sources conflict: the [Chinese COIN-M page](https://developers.binance.com/zh-CN/docs/products/derivatives-trading-coin-futures/common-definition) has a space, the English page an underscore; no recording has either | `Unknown` |

A named value is not proof that a COIN-M contract can have it. No COIN-M page lists
`TRADIFI_PERPETUAL`, `PRE_SETTLE`, `SETTLING` or `CLOSE` for a COIN-M contract, and no
recorded COIN-M listing carries one. The
[Portfolio Margin definitions](https://developers.binance.com/en/docs/products/derivatives-trading-portfolio-margin/common-definition) list the three statuses without naming a market.
No `!contractInfo` frame has been seen: on 2027-01-02 neither market sent one while we
listened, so its merged rows rest on the pages above. Both markets did send USDⓈ-M rows on
`!forceOrder@arr` that day, with no value that either market leaves undocumented
([live checks](live-checks.md#public-reads-of-2027-01-02)).

The recorded exchange information, all unsigned and all answered with HTTP 200:

| Date | USDⓈ-M symbols | COIN-M symbols | Facts |
| --- | --- | --- | --- |
| 2026-10-11, two runs | 924 production | 30 production | [first](../tests/fixtures/public-exchange-info-2026-10-11.json), [second](../tests/fixtures/public-exchange-info-followup-2026-10-11.json) |
| 2026-12-12 | 965 production, 744 Demo | 30 production, 51 Demo | [run](../tests/fixtures/demo-exchange-info-2026-12-12.json) |
| 2027-01-01 | 983 production, 746 Demo | 30 production, 56 Demo | [run](../tests/fixtures/exchange-info-2027-01-01.json) |

The values on no page appear in both Demo runs and in no production listing. Tests
decode every recorded row through its own market's enums. A value missing from a run is
not proven impossible. The ignored `record_exchange_information_enum_evidence` test makes
the four public GETs again when it is explicitly invoked, and writes a new dated file.
