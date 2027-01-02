<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Convert REST coverage and protocol evidence

Checked **2027-01-02** against the official catalog, limits included: all nine SAPI REST
operations. One thing had changed since 2026-10-10, and the
[change log](https://developers.binance.com/en/docs/products/convert/change-log) entry of
2026-12-23 states it too: `validTime` takes `10s` or `30s` and no longer `1m`.
This product is separate from USDⓈ-M Futures Convert. No credentialed or live
mutation probe was run; catalog bindings never establish execution readiness.

Financial fields parse into Decimal without an intermediate float or rounding.
Source/destination and base/quote amounts stay separate. Quote and limit builders
require exactly one amount direction. Provider asset identities are validated;
symbol names are never split to infer a pair. Wallet combinations and expiry
choices remain caller inputs, with documented venue defaults when omitted.

`send_quote_request` returns a `Quotation` with the requested assets and wallet
selection beside the native receipt. Missing quote IDs (for example, insufficient
funds) and missing venue expiry cannot authorize acceptance. `AcceptQuote::new`
retains quote authority, exact quoted amounts and asset provenance. It rechecks
`validTimestamp` against the caller's millisecond clock before admission and
immediately before sending. Expiration returns an unsent outcome. Receive windows
remain separate millisecond parameters and never extend a quote's authority.

Acceptance preserves the original quotation and native string order ID.
`order_status` takes the native string `AcceptanceOrderId`, so acceptance
identities can be used directly for reconciliation. Native integer response/limit
IDs remain their own validated `OrderId`; converting one to the string query
identity is explicit. The client never silently parses a string identity into an
integer or removes leading zeroes. Errors
retain quote/native cancellation order IDs for reconciliation, status, code, and
quota evidence. A timeout,
truncated body or malformed receipt remains ambiguous, and mutations are never
retried. Caller cancellation does not establish venue cancellation.

Acceptance outcomes recognize the documented `PROCESS`, `ACCEPT_SUCCESS`,
`SUCCESS`, and `FAIL` enum of `acceptQuote.orderStatus`, pinned (with every code of
the error-code page) in `schema/convert-error-codes.json` and
machine-checked in CI. Processing/accepted acknowledgments do not prove
completion or fills. The limit placement and cancellation `status` fields have
no documented enum — the catalog publishes example values (`PROCESS`,
`CANCELED`) only — so their outcomes stay `Unknown` and the caller reads the
exact native string. A code Convert's own error-code page documents as a refusal is
definitive below 500, except at 408, machine-checked against the same snapshot. The
page's other codes, unknown codes, HTTP 408 and every 5xx remain ambiguous.

SAPI admission shares the endpoint IP/UID owners described in
[Wallet coverage](wallet-coverage.md). Each endpoint independently charges its
published scope and weight. Header evidence and `Retry-After` update the originating
scope before reading the body. The general-info says SAPI rate violations return `429` without IP-ban
escalation. An unexpected `418` still conservatively applies its ban evidence
across endpoint and UID owners sharing that IP. Missing/malformed ban retry timing refuses subsequent sends
with `CooldownTimingUnknown`; no retry delay or restored authority is fabricated.
The caller can release the exact observed hold through the configuration's
`hold_control()` handle. An unreadable receipt clock with no unknown venue hold
refuses admission with `ReceiptClockHold`.
No Spot/Futures aggregate budget is borrowed.
The pure [`cancelLimitOrder`](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#cancel-limit-order)
request can use a caller-configured SAPI exit reserve at its documented 200 UID weight;
quotes, acceptance, placement and reads remain ordinary. Both paths charge the same
venue counter, and a reserve never overrides a provider cooldown or permits a retry.
Clients start no tasks or hidden runtime. Production SAPI uses HTTPS, explicit
credentials/proxies and caller deadlines; dependency retries are disabled.

## Sources and verification

- [Convert general transport, signing, timing and SAPI limits](https://developers.binance.com/en/docs/products/convert/general-info)
- [Convert error codes](https://developers.binance.com/en/docs/products/convert/error-code)
- [Quote, limit and history contracts](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade)
- [Pairs and asset precision](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/market-data)

`schema/convert-rest.json` pins normalized protocol facts, source links, the
original schema SHA-256 and check date. Financial/identity/required evidence
annotations correct catalog gaps. Examples and provider prose were excluded.
The standard-library generator produces native DTOs, eight builders, all nine
methods, and canonical acceptance operation facts. Quote authority remains a
handwritten validated request. Generated freshness checks these product bindings
offline. No dependencies were added.

[Convert trade history](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#get-convert-trade-history) permits an explicit interval of at most 30 days, including exactly 2,592,000,000 milliseconds.

`tests/convert_contract.rs` covers amount direction, asset provenance, exact values,
venue expiry during admission, unsent expired authority, retained quote IDs and
headers after truncated acceptance, no mutation retries, future statuses, native
cancellation vocabulary, documented rejection versus unknown/5xx outcomes,
malformed financial data, exact string order IDs for status queries, the 30-day
history range, and IP
bans spanning endpoints and distinct account owners.
Human execution review is required before merge.
[Issue #17](https://github.com/SharurTrading/binance-rs/issues/17) tracks this client.

## REST operations

| Operation | Method | Path | Weight scope | Weight |
| --- | --- | --- | --- | ---: |
| [listAllConvertPairs](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/market-data#list-all-convert-pairs) | GET | `/sapi/v1/convert/exchangeInfo` | IP | 3000 |
| [queryOrderQuantityPrecisionPerAsset](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/market-data#query-order-quantity-precision-per-asset) | GET | `/sapi/v1/convert/assetInfo` | IP | 100 |
| [acceptQuote](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#accept-quote) | POST | `/sapi/v1/convert/acceptQuote` | UID | 500 |
| [cancelLimitOrder](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#cancel-limit-order) | POST | `/sapi/v1/convert/limit/cancelOrder` | UID | 200 |
| [getConvertTradeHistory](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#get-convert-trade-history) | GET | `/sapi/v1/convert/tradeFlow` | UID | 3000 |
| [orderStatus](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#order-status) | GET | `/sapi/v1/convert/orderStatus` | UID | 100 |
| [placeLimitOrder](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#place-limit-order) | POST | `/sapi/v1/convert/limit/placeOrder` | UID | 500 |
| [queryLimitOpenOrders](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#query-limit-open-orders) | GET | `/sapi/v1/convert/limit/queryOpenOrders` | UID | 3000 |
| [sendQuoteRequest](https://developers.binance.com/en/docs/catalog/core-trading-convert/api/rest-api/trade#send-quote-request) | POST | `/sapi/v1/convert/getQuote` | UID | 200 |
