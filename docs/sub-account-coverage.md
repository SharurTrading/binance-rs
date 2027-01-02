<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Sub Account REST coverage and protocol evidence

Checked **2027-01-02** against the official catalog: five SAPI REST operations for a
master account. No credentialed or live probe was run.

`sub_account::RestClient` lists the master's own sub-accounts, moves an asset between
them, and reads the transfer history. Creating sub-accounts, their API keys, managed
sub-accounts, deposit addresses and withdrawals are not exposed;
`tests/ci/test_sub_account_scope.py` holds the list of operations.

## Transfers

The API key needs Binance's `internal transfer` option. An omitted `fromEmail` or
`toEmail` means the master account. Take emails from the sub-account list: it returns
one row unless `limit` is given, and at most 200. `AccountEmail` is redacted in `Debug`.

| From | To | Named account |
| --- | --- | --- |
| `SPOT` | `SPOT` | At least one email |
| `SPOT` | `USDT_FUTURE`, `COIN_FUTURE` | Optional |
| `USDT_FUTURE`, `COIN_FUTURE` | `SPOT` | Optional |
| `SPOT` | `MARGIN`, `ISOLATED_MARGIN` | `toEmail` |
| `MARGIN`, `ISOLATED_MARGIN` | `SPOT` | `fromEmail` |
| `MARGIN` | `MARGIN` | Both emails |
| `ALPHA` | `ALPHA` | At least one email |

Any other route is refused before sending. `symbol` names the isolated Margin pair and
is required for `ISOLATED_MARGIN` only. The catalog's request enumeration omits `ALPHA`;
its notes and the 2025-04-30 change log add it. Portfolio Margin accounts cannot
transfer to or from Futures.

## Settling a lost answer

`clientTranId` is optional at Binance and required here. A transfer is sent once; a lost
or undecodable answer reports `Unknown` and keeps the ID in `client_order_ids`. Read the
history with the same ID to settle it.

- Send the transfer's `fromEmail` too. Without either email Binance returns only
  transfers out of the master account, so a sub-account's transfer would look missing.
- `fromEmail` and `toEmail` cannot be sent together.
- The interval must be shorter than seven days; without one, the last seven days are read.
- Binance does not say how soon a transfer appears. A missing row does not prove that
  nothing moved.
- The catalog shows `SUCCESS` as an example status and lists no others, so `status`
  stays the exact text.

## Balances

| Account | Read | Available amount |
| --- | --- | --- |
| Spot | `query_sub_account_assets_v4` | `free` |
| USDⓈ-M (`futuresType` 1), COIN-M (`futuresType` 2) | `query_sub_account_futures_account_v2` | `maxWithdrawAmount` of each asset |

These two reads exist because a master key has no other way to see what a sub-account
holds. Sub-account Margin balances are not covered. Spot V3 is not used: it documents
its amounts as JSON numbers, V4 as strings.

## Limits and refusals

Each endpoint has its own **12,000/minute** IP limit and **180,000/minute** UID limit.
A transfer is charged to both: IP weight 1 and UID weight 360. Both are admitted together
or neither is spent. A `Retry-After` on a transfer holds both, because the reply does not
say which limit ran out. The transfer and its history share one path and so one IP counter.

`schema/sub-account-error-codes.json` sorts every code of the product's error-code page
into refusals and codes that leave the outcome open, and is machine-checked. `-9000`
stays open too. That page leaves it out, and the catalog states it as `Unsupported operation`
only for API-key permissions, while Wallet uses it for a busy system. Failed or
pending transfers, unknown codes, HTTP 408 and every 5xx stay `Unknown`.

## Sources and verification

- [Account management catalog](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/account-management)
- [Asset management catalog](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management)
- [General information and SAPI limits](https://developers.binance.com/en/docs/products/sub-account/general-info)
- [Error codes](https://developers.binance.com/en/docs/products/sub-account/error-code)
- [Change log](https://developers.binance.com/en/docs/products/sub-account/change-log), which dates the UID weight 360 to 2025-04-08

`schema/sub-account-rest.json` pins the normalized facts, the source SHA-256 and the
check date. `x-catalog-operation-id` keeps the catalog's own name for the two balance
reads, which are renamed here. `tests/sub_account_contract.rs` covers the behaviour above.

## REST operations

| Operation | Method | Path | Weight scope | Weight |
| --- | --- | --- | --- | ---: |
| [querySubAccountList](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/account-management#query-sub-account-list) | GET | `/sapi/v1/sub-account/list` | IP | 1 |
| [universalTransfer](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#universal-transfer) | POST | `/sapi/v1/sub-account/universalTransfer` | IP and UID | 1 and 360 |
| [queryUniversalTransferHistory](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#query-universal-transfer-history) | GET | `/sapi/v1/sub-account/universalTransfer` | IP | 1 |
| [querySubAccountAssetsV4](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#query-sub-account-assets-asset-management) | GET | `/sapi/v4/sub-account/assets` | UID | 60 |
| [querySubAccountFuturesAccountV2](https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#get-detail-on-sub-accounts-futures-account-v2) | GET | `/sapi/v2/sub-account/futures/account` | IP | 1 |
