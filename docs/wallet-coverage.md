<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Wallet REST coverage and protocol evidence

Checked **2027-01-02** against the official catalog of 2026-12-25. It lists 52 REST
operations, all pinned in `schema/wallet-rest.json`: 44 are executable bindings and
[8 are outside the crate scope](#excluded-external-wallet-withdrawal-operations).
Bindings and synthetic transport tests establish the described JSON contracts;
no credentialed or live mutation probe was run.

The product owns provider-native asset, capital, account, and Travel Rule DTOs.
Balances preserve free/locked and asset identities. Networks use validated native
identities without asset/address inference. Network metadata and separate
Spot/Funding/Margin/Futures account categories remain visible. No balances are
added, no reporting currency is chosen, and no withdrawal destination or
jurisdictional questionnaire is selected by the library. Financial strings and
integer/number wire fees parse directly into Decimal; malformed values fail.
Dynamic asset-detail objects are maps keyed by validated `Asset` identities.

Wallet balance queries require a caller-selected `quoteAsset` and return
`QuotedWalletBalance`, which retains that request provenance beside native
wallet rows. Dust conversion results similarly retain the chosen target asset.
The provenance wrapper is not a fabricated venue response field. Fixed BTC/BNB
valuation fields retain their documented names; the client never computes them.

External-wallet withdrawal submission and cancellation, withdrawal switches and
withdrawal address discovery are outside this crate's scope. The normalized schema
retains those operations as excluded evidence; the generator emits no request builders,
response models or client methods for them. Read-only withdrawal history, quota/status
and account/network evidence remain available, along with internal Binance transfers and
deposit workflows. Historical caller-supplied withdrawal identities use `WithdrawalId`
without enabling submission. This API boundary does not enforce venue account
permissions: a platform withdrawal shield also requires credentials without withdrawal
permission.

Transfer endpoints without a caller ID retain their native venue transaction
identity; uncertain results require venue history reads. Errors retain HTTP status,
venue code and quota evidence. Every mutation is attempted once, including after truncated
bodies, timeout, 5xx, and decode failure. Read-only POST queries report `ReadFailed`.
`schema/wallet-error-codes.json` sorts every code of the product's error-code page
into refusals and codes that leave the outcome open, and CI checks the client against it.
It adds two refusals that only other Wallet pages document: `-30106`, a Travel Rule
transaction above its limit, and `-31002`, an illegal parameter. The catalog also lists
`-9000`, which its Chinese text calls a busy system, so that code leaves the outcome open.
A refusal is definitive below 500, except at 408. Open codes, unknown codes, HTTP 408
and every 5xx remain ambiguous for mutations. Sensitive addresses,
tags, questionnaires, personal data, and unknown fields have redacted Debug.
Callers explicitly access provider data; the client never logs raw bodies.

Universal transfer uses the signed Wallet POST with exact Decimal `amount`, native
`asset` and transfer `type`. The provider offers no caller transaction ID for this
endpoint. Isolated-margin transfers keep their required `fromSymbol`, `toSymbol`,
or both. The response preserves `tranId` without treating receipt as a booked
transfer. The signed history GET takes an explicit `current` page and `size` up to
100; callers own pagination and may supply the documented time and isolated-symbol
filters. Rows preserve exact amounts, native IDs and status text. Missing page
evidence stays absent; malformed required row fields fail decoding. A future status
spelling is retained without inventing confirmation. POST charges UID weight 300,
while history GET charges IP weight 1, each against its own endpoint scope.

`fundingWallet` does not include the P2P Funds wallet; `p2pFundsWallet` reads that one. An
empty reply is also what Binance returns when the wallet is not opened. Four transfer types
move assets in and out of it: `MAIN_P2P`, `P2P_MAIN`, `FUNDING_P2P` and `P2P_FUNDING`.

## Withdrawal status

The capital and both Travel Rule withdrawal histories return the same status codes, typed
as `WithdrawStatus`: `0` email sent, `1` cancelled, `2` awaiting approval, `3` rejected,
`4` processing, `6` completed and `7` pending top-up. The
[change log](https://developers.binance.com/en/docs/products/wallet/change-log) dates `7`
to 2027-01-05. Such a withdrawal has passed review and waits for hot wallet funds, with
its amount frozen. It then moves to `4`, or to `1` or `3`. The Travel Rule histories state
the status only for withdrawals made over the API.

`withdrawHistory` filters by the same codes, for example
`status(WithdrawStatus::PendingTopUp.value())`.

## Limits and configuration

SAPI limits are independent per endpoint: IP **12,000/minute** or UID
**180,000/minute**, according to the operation's documented scope. Withdrawal
history also retains its documented **10 requests/second** limit, pinned in the
schema snapshot (`x-requests-per-second`, verified 2026-10-10 against the
endpoint's "Account Weight 18000 (10 requests per second)" annotation and the
2023-09-04 Wallet change log) and derived into admission, so codegen freshness
checks detect drift. The provider's own figures are in tension — general info's
independent 180,000/minute UID budget binds an 18000-weight call at 10/minute —
and the client conservatively enforces both documented budgets rather than
choosing between them. `Budgets::sapi`
creates shared owners; clones share them, and `for_account` keeps the common IP
owner while creating a distinct UID owner. Wallet and Convert can receive the same
owners. SAPI admissions do not charge Spot/Futures aggregate counters. Response
`X-SAPI-USED-IP-WEIGHT-1M`, `X-SAPI-USED-UID-WEIGHT-1M`, and `Retry-After` evidence
updates the originating endpoint scope before attempting to read its body.
The current general-info says SAPI limit violations return `429` without IP-ban
escalation. If a `418` arrives nevertheless, its ban evidence conservatively
blocks every shared endpoint/account owner.
Missing/malformed ban retry timing produces `CooldownTimingUnknown` on subsequent
admission; no expiry is invented. The caller verifies restored venue authority
and calls `release_unknown_ban` on a Wallet, Convert or Margin configuration or client.
Admission refuses immediately; it never queues or retries.

Configuration uses the documented production SAPI host, milliseconds, caller
credentials and runtime. It starts no background tasks. HTTPS is required except
exact loopback fixture hosts; ambient proxies and dependency retries are disabled.
A canceled future does not establish venue cancellation. Caller deadlines are
rechecked immediately before sending.

## Dust conversion removal

Binance's pages disagree on `dustConvert`, `POST /sapi/v1/asset/dust-convert/convert`.
Checked 2027-01-02:

- The [Margin change log](https://developers.binance.com/en/docs/products/margin-trading/change-log)
  entry of 2026-10-26 removes it from 2026-10-30. Requests then return an error, and
  `POST /sapi/v1/asset/dust` replaces it.
- The [Wallet catalog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-convert)
  was republished on 2026-12-25, after that date, and still lists it with no deprecation
  mark. The [Wallet change log](https://developers.binance.com/en/docs/products/wallet/change-log)
  does not mention the removal.
- Binance's own [Python](https://github.com/binance/binance-connector-python/blob/master/clients/wallet/CHANGELOG.md)
  and [JavaScript](https://github.com/binance/binance-connector-js/blob/master/clients/wallet/CHANGELOG.md)
  clients, released 2026-12-17, still have the method.

So Binance is not known to refuse it, and the binding is kept. The documentation of
`dust_convert` states the announced removal, but the compiler does not warn about a call.
Use the replacement, which is bound as `dustTransfer`. It is not equivalent: it converts
to BNB only and takes neither `targetAsset` nor `clientId`, so the choice of target asset
is lost.

## Travel Rule V2 withdrawal history weight

`GET /sapi/v2/localentity/withdraw/history` is charged IP weight 1 against its own
12,000 a minute, and nothing against the account. Binance's sources disagree on the
scope. Checked 2027-01-02:

| Source | What it says |
| --- | --- |
| [Change log](https://developers.binance.com/en/docs/products/wallet/change-log), 2025-01-15 | The weight description changed from IP to UID. No weight is given |
| Change log, 2025-08-25 | The weight descriptions of this page and three other Travel Rule pages were updated. The change is not described |
| [Endpoint page](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#withdraw-history-v2) (read 2026-10-13) and its [schema](https://bin.bnbstatic.com/static/dev-docs/html/en/docs/catalog/core-trading-wallet/api/rest-api/1.0.0/schema.yaml) | IP weight 1. The schema gives the other three pages the same |

The endpoint's own marking decides: [general info](https://developers.binance.com/en/docs/products/wallet/general-info)
says each SAPI endpoint is marked with an IP or a UID limit and its weight. A change-log
entry overrides that marking only while it is the newest statement about the endpoint's
weight, as for Margin's [`queryMaxBorrow`](margin-coverage.md). Here the page's weight
text was updated after the January entry.

Two things stay unconfirmed. None of these sources says the January change was undone,
and no signed reply from this endpoint has been recorded. None gives a UID weight either,
so charging the account would mean inventing one. A signed reply would settle the scope:
Binance sends `X-SAPI-USED-IP-WEIGHT-1M` for an IP limit and `X-SAPI-USED-UID-WEIGHT-1M`
for a UID limit, and `meta.rates.counters` keeps whichever arrives.
[`travel_rule_v2_withdrawal_history_names_its_limit`](live-checks.md#checks-that-need-the-operator)
prints it when the operator runs it. If Binance does count
by account, it can refuse a read the client admitted. The client then holds this endpoint
for the stated `Retry-After`; general info says a SAPI `429` does not escalate to an IP ban.

The capital withdrawal history's UID weight 18000 and 10 requests a second belong to a
different endpoint and are not evidence for this one.

## Sources and verification

- [Wallet general transport, signing and independent SAPI limits](https://developers.binance.com/en/docs/products/wallet/general-info)
- [Wallet error codes](https://developers.binance.com/en/docs/products/wallet/error-code)
- [Wallet account catalog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account)
- [Wallet asset catalog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset)
- [Capital, networks and withdrawal quota](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital)
- [Travel Rule catalog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule)

`schema/wallet-rest.json` contains normalized facts, source URLs, original schema
SHA-256 and check date. Provider prose/examples were excluded. The generator
corrects sample asset keys, exact financial types, native identities and required
receipt evidence. `schema/wallet-coverage.json` and bindings regenerate offline.

[Daily snapshots](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#daily-account-snapshot) require explicit intervals strictly shorter than 30 days.
[Capital histories](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital) and [Travel Rule histories](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule) require explicit intervals strictly shorter than 90 days; capital and V2 Travel Rule withdrawals queried by caller ID require strictly less than 7 days.
Dividend history allows up to and including 180 days, as its [page](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#asset-dividend-record) notes.

Three reads reach back only so far. Binance applies these limits and the client does not check
them, so check the times of the rows you receive:

- [daily snapshots](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#daily-account-snapshot) cover the last month;
- the [universal transfer history](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-universal-transfer-history) covers the last
  six months;
- the [dust log](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dustlog) returns the last 100 records, none from before 2020-12-01.

> [!NOTE]
> The [V2 Travel Rule deposit history endpoint](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#deposit-history-v2)
> describes `depositId` as a comma-separated list while annotating it as scalar
> `int64`. The normalized request schema follows the endpoint prose for this one
> query parameter. `DepositIds` writes one comma-separated value and preserves
> each caller-supplied ID's text, order, leading zeros and duplicates. The
> existing `.deposit_id(i64)` setter still writes one numeric ID. Structural
> validation rejects empty lists, empty entries, commas within an entry and
> control characters; no numeric interpretation or list-count cap is inferred.
> Synthetic loopback tests prove encoding and client validation, not live venue
> acceptance of a multi-ID request.

`tests/wallet_contract.rs` covers precision, malformed/missing asset evidence,
read-only withdrawal caller-ID filters and redaction, truncated internal transfer
mutations without retry, quota
headers, independent endpoints, read-only POST failure, isolated transfer symbols,
comma-separated dust assets, requested quote/target asset provenance, and native
capital/dividend history range, daily snapshot intervals shorter than 30 days,
Travel Rule deposit/withdrawal intervals shorter than 90 days
(and 7 days for V2 withdrawals queried by caller ID), and withdrawal ID-list
bounds. V2 Travel Rule withdrawal identity lists preserve the documented
maximum of 45 records.
It also holds the V2 Travel Rule withdrawal history and the P2P Funds read to IP weight 1,
shared by every account and never charged to one. The generator writes each
scope and weight from the pinned schema into its binding, `tests/ci/test_weight_scopes.py`
compares the two, and `tests/ci/test_wallet_scope.py` checks the table below against the schema.
`tests/internal_transfer_contract.rs` exercises signed transfer and explicit
history pages, exact Decimal and native identities, required evidence, ambiguous
mutation outcomes without replay, and independent POST UID versus GET IP quotas
using credential-free loopback responses.

`tests/deposit_id_list_contract.rs` checks the V2 deposit-history single-ID
compatibility, exact multi-ID query value, structural refusals before dispatch
and a list longer than 45 IDs without borrowing the withdrawal cap.

Human execution review is required before merge. [Issue #16](https://github.com/SharurTrading/binance-rs/issues/16)
tracks this implementation. Margin and Options trading have their own clients.

The [Wallet change log](https://developers.binance.com/en/docs/products/wallet/change-log)
adds Brazil questionnaire support on 2026-09-30 and clarifies purpose/relationship
codes on 2026-10-01. Deposit questionnaire answers remain explicit caller-supplied
sensitive JSON, so jurisdictional selection and requirements are never fabricated
by this client. Catalog sample asset keys and the misplaced transfer-type enums on `fromSymbol`/`toSymbol` are
normalized into native asset maps and symbol identities, as before.

## REST operations

`dustConvert` is [announced for removal](#dust-conversion-removal).

| Operation | Method | Path | Weight scope | Weight |
| --- | --- | --- | --- | ---: |
| [accountApiTradingStatus](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#account-api-trading-status) | GET | `/sapi/v1/account/apiTradingStatus` | IP | 1 |
| [accountInfo](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#account-info) | GET | `/sapi/v1/account/info` | IP | 1 |
| [accountStatus](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#account-status) | GET | `/sapi/v1/account/status` | IP | 1 |
| [dailyAccountSnapshot](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#daily-account-snapshot) | GET | `/sapi/v1/accountSnapshot` | IP | 2400 |
| [getApiKeyPermission](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/account#get-api-key-permission) | GET | `/sapi/v1/account/apiRestrictions` | IP | 1 |
| [assetDetail](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#asset-detail) | GET | `/sapi/v1/asset/assetDetail` | IP | 1 |
| [assetDividendRecord](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#asset-dividend-record) | GET | `/sapi/v1/asset/assetDividend` | IP | 10 |
| [dustConvert](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-convert) | POST | `/sapi/v1/asset/dust-convert/convert` | UID | 10 |
| [dustConvertibleAssets](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-convertible-assets) | POST | `/sapi/v1/asset/dust-convert/query-convertible-assets` | IP | 1 |
| [dustlog](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dustlog) | GET | `/sapi/v1/asset/dribblet` | IP | 1 |
| [dustTransfer](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#dust-transfer) | POST | `/sapi/v1/asset/dust` | UID | 10 |
| [fundingWallet](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#funding-wallet) | POST | `/sapi/v1/asset/get-funding-asset` | IP | 1 |
| [getSpotAssetTags](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-spot-asset-tags) | GET | `/sapi/v1/spot/asset/tags` | IP | 100 |
| [getAssetsThatCanBeConvertedIntoBnb](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-assets-that-can-be-converted-into-bnb) | POST | `/sapi/v1/asset/dust-btc` | IP | 1 |
| [getCloudMiningPaymentAndRefundHistory](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-cloud-mining-payment-and-refund-history) | GET | `/sapi/v1/asset/ledger-transfer/cloud-mining/queryByPage` | UID | 600 |
| [getOpenSymbolList](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#get-open-symbol-list) | GET | `/sapi/v1/spot/open-symbol-list` | IP | 100 |
| [p2pFundsWallet](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#p2p-funds-wallet) | GET | `/sapi/v1/asset/get-p2p-asset` | IP | 1 |
| [queryUserDelegationHistory](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-delegation-history) | GET | `/sapi/v1/asset/custody/transfer-history` | IP | 60 |
| [queryUserUniversalTransferHistory](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-universal-transfer-history) | GET | `/sapi/v1/asset/transfer` | IP | 1 |
| [userUniversalTransfer](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#user-universal-transfer) | POST | `/sapi/v1/asset/transfer` | UID | 300 |
| [queryUserWalletBalance](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#query-user-wallet-balance) | GET | `/sapi/v1/asset/wallet/balance` | IP | 60 |
| [toggleBnbBurnOnSpotTradeAndMarginInterest](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#toggle-bnb-burn-on-spot-trade-and-margin-interest) | POST | `/sapi/v1/bnbBurn` | IP | 1 |
| [tradeFee](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#trade-fee) | GET | `/sapi/v1/asset/tradeFee` | IP | 1 |
| [userAsset](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/asset#user-asset) | POST | `/sapi/v3/asset/getUserAsset` | IP | 5 |
| [allCoinsInformation](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#all-coins-information) | GET | `/sapi/v1/capital/config/getall` | IP | 10 |
| [depositAddress](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#deposit-address) | GET | `/sapi/v1/capital/deposit/address` | IP | 10 |
| [depositHistory](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#deposit-history) | GET | `/sapi/v1/capital/deposit/hisrec` | IP | 1 |
| [fetchDepositAddressListWithNetwork](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#fetch-deposit-address-list-with-network) | GET | `/sapi/v1/capital/deposit/address/list` | IP | 10 |
| [fetchWithdrawQuota](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#fetch-withdraw-quota) | GET | `/sapi/v1/capital/withdraw/quota` | IP | 10 |
| [oneClickArrivalDepositApply](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#one-click-arrival-deposit-apply) | POST | `/sapi/v1/capital/deposit/credit-apply` | IP | 1 |
| [withdrawHistory](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/capital#withdraw-history) | GET | `/sapi/v1/capital/withdraw/history` | UID | 18000 |
| [getSymbolsDelistScheduleForSpot](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/others#get-symbols-delist-schedule-for-spot) | GET | `/sapi/v1/spot/delist-schedule` | IP | 100 |
| [systemStatus](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/others#system-status) | GET | `/sapi/v1/system/status` | IP | 1 |
| [checkQuestionnaireRequirements](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#check-questionnaire-requirements) | GET | `/sapi/v1/localentity/questionnaire-requirements` | IP | 1 |
| [getCountryList](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#get-country-list) | GET | `/sapi/v1/localentity/country/list` | IP | 1 |
| [depositHistoryTravelRule](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#deposit-history-travel-rule) | GET | `/sapi/v1/localentity/deposit/history` | IP | 1 |
| [depositHistoryV2](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#deposit-history-v2) | GET | `/sapi/v2/localentity/deposit/history` | IP | 1 |
| [getRegionList](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#get-region-list) | GET | `/sapi/v1/localentity/region/list` | IP | 1 |
| [submitDepositQuestionnaire](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#submit-deposit-questionnaire) | PUT | `/sapi/v1/localentity/broker/deposit/provide-info` | UID | 600 |
| [submitDepositQuestionnaireTravelRule](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#submit-deposit-questionnaire-travel-rule) | PUT | `/sapi/v1/localentity/deposit/provide-info` | UID | 600 |
| [submitDepositQuestionnaireV2](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#submit-deposit-questionnaire-v2) | PUT | `/sapi/v2/localentity/deposit/provide-info` | UID | 600 |
| [vaspList](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#vasp-list) | GET | `/sapi/v1/localentity/vasp` | IP | 1 |
| [withdrawHistoryV1](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#withdraw-history-v1) | GET | `/sapi/v1/localentity/withdraw/history` | IP | 1 |
| [withdrawHistoryV2](https://developers.binance.com/en/docs/catalog/core-trading-wallet/api/rest-api/travel-rule#withdraw-history-v2) | GET | `/sapi/v2/localentity/withdraw/history` | IP | 1 |

## Excluded external-wallet withdrawal operations

These catalog entries remain pinned for scope auditing and are absent from the
public executable API. No feature flag or generic endpoint escape hatch restores
them. `tests/ci/test_wallet_scope.py` checks the exclusions; compile-fail doctests
check that the public request builders remain unavailable.

`cancelWithdraw` stops a withdrawal in status `7` instead of sending one. The operator
[decided on 2027-01-02](https://github.com/SharurTrading/binance-rs/issues/251#issuecomment-8292856893),
under **BN-WITHDRAW-01** in [AGENTS.md](../AGENTS.md), that it is out of scope and is not
bound. Cancel such a withdrawal outside this client, and read the result in the withdrawal
history.

| Operation | Method | Path |
| --- | --- | --- |
| `disableFastWithdrawSwitch` | POST | `/sapi/v1/account/disableFastWithdrawSwitch` |
| `enableFastWithdrawSwitch` | POST | `/sapi/v1/account/enableFastWithdrawSwitch` |
| `fetchWithdrawAddressList` | GET | `/sapi/v1/capital/withdraw/address/list` |
| `fetchAddressVerificationList` | GET | `/sapi/v1/addressVerify/list` |
| `withdraw` | POST | `/sapi/v1/capital/withdraw/apply` |
| `cancelWithdraw` | POST | `/sapi/v1/capital/withdraw/cancel` |
| `brokerWithdraw` | POST | `/sapi/v1/localentity/broker/withdraw/apply` |
| `withdrawTravelRule` | POST | `/sapi/v1/localentity/withdraw/apply` |
