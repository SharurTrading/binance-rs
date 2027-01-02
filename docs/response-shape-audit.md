<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Response shape audit

Reviewed against official documentation on **2026-10-16**, including every
supported Core Trading and Advanced Trading family. Institutional Loan and the
eight external-withdrawal operations remain excluded.

The [REST General](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/general)
and [WebSocket General](https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/general)
links on issues #135 and #136 lead to the authoritative sections. Their endpoint
references, supplemented by Binance's official Spot Markdown and SBE definitions,
establish the heterogeneous cancellation receipts required to fix both issues.

## Inventory and executable evidence

[The generated ledger](../schema/response-shape-coverage.json) maps every method
to its native Rust response model, official source and independent fixture IDs.
Its JSON method inventory contains **654 methods**: 562 REST, 82 catalog WebSocket
methods, 9 manual session methods and Margin's manual listen-token subscription.
There are **1108 JSON method cases**, **263 stream cases covering 140 routes/event
kinds**, and **330 binary cases**. All fixtures are synthetic, derived from public
documentation, or recorded: from the venue's Demo environments with listen keys,
account identifiers and amounts replaced, or from its public production market streams with
the times replaced. Authentication samples and download URLs are replaced.

| Product | REST | Catalog WS | Manual WS |
| --- | ---: | ---: | ---: |
| USDⓈ-M | 95 | 18 | 3 sessions |
| COIN-M | 70 | 12 | 3 sessions |
| Spot | 48 | 52 | 3 sessions |
| Wallet | 44 | 0 | 0 |
| Convert | 9 | 0 | 0 |
| Sub Account | 5 | 0 | 0 |
| Margin | 70 | 0 | 1 token subscription |
| Options | 44 | 0 | 0 |
| Portfolio Margin | 114 | 0 | 0 |
| Portfolio Margin Pro | 25 | 0 | 0 |
| Algo Trading | 12 | 0 | 0 |
| Copy Trading | 2 | 0 | 0 |
| Alpha Trading | 6 | 0 | 0 |
| Stocks Trading | 18 | 0 | 0 |

- [JSON fixtures](../tests/fixtures/response-shapes.json) include whole official
  examples, declared schema alternatives, conditional omissions, empty receipts,
  nullable values, dynamic dictionary keys and unauthenticated session replies.
  Schema field examples assembled into bodies are labeled separately from whole
  response examples. Spot Markdown fixtures retain the actual endpoint heading,
  source line and source hash; broad parent sections are not endpoint evidence.
- [Stream fixtures](../tests/fixtures/stream-shapes.json) cover every exposed
  market route and private event kind, including raw payloads and documented
  combined envelopes. Array roots retain their native array shape. Stream control
  acknowledgments, errors and late replies also have loopback transport coverage
  in `product_websocket_contract`, `advanced_streams_contract` and `margin_contract`.
- [Binary fixtures](../tests/fixtures/binary-shapes.json) cover all 92 API SBE,
  29 FIX SBE and 4 market SBE templates, plus all 19 order-entry and 14 market-data
  ASCII FIX definitions, with absent/present optional forms. There are 440 native
  decoding checks across 211 template/model associations and 73 explicit projection
  assertions. Source hashes match the pinned official XML/dictionaries. The SBE bytes are
  synthesized from the schema snapshots by `scripts/codegen/synthesize_binary.py`, once in
  the pinned version and once in a next version with added fields, and CI fails when they
  differ.

`tests/ci/test_response_shapes.py` compares these inventories to the executable
snapshots, public private-event alternatives and pinned binary definitions. Adding
a method, route, private DTO or binary definition without evidence fails CI. So does a
repeated fixture ID, or a total on this page that is not the one of the fixtures.

`response_shapes_contract`, `stream_shapes_contract` and `binary_shapes_contract` decode each
fixture and fail when its model leaves anything unread at any depth: a field that no type
names, or a value kept as sent because its type refused it. Renaming a field in the facts
therefore fails the test of every message that states it. `binary_shapes_contract` also fails
when the facts of any product name a field of a reply or an event that no fixture of its model
states with a value, in JSON or in SBE. A null or an empty list does not count, because it fits
any type. Neither does what the catalog prints for them, the text `"null"` and a list of one empty
text, nor an empty text where the model reads it as no value. Each alternative needs a fixture of
its own there, such as a cancelled order, a cancelled order list or one symbol filter, and no
message may count for two of them. `tests/ci/test_response_shapes.py` asks for a value of every
field of the session replies and of the listen-token subscription, whose models have no facts.

For the fields in the next two tables, the page of the reply or event shows no value and no recording
of it states one, so what Binance sends there has not been seen. A value that only the legacy page
shows counts as one of the page. `binary_shapes_contract` fails when a table leaves out such a field
or names any other.

Each field in this table has a value only in a fixture whose note says which of its values are
synthetic. That value has the type that the page declares, unless the table says otherwise, so the
model is tested against that type:

| Products | Fields | What the pages and recordings show |
| --- | --- | --- |
| USDⓈ-M, COIN-M, Portfolio Margin | `icebergQuantity` | A null in the algo orders, of Portfolio Margin in the UM ones. The USDⓈ-M and COIN-M pages call it a reserved field to ignore; the Portfolio Margin pages declare no type, so theirs is the one of USDⓈ-M. The USDⓈ-M catalog prints the text "null", which all three read as no value |
| USDⓈ-M, COIN-M, Portfolio Margin | `activatePrice`, `callbackRate` | An empty text in the REST reply to a new algo order. The COIN-M pages of the open algo orders and of all algo orders do not list them, so their type there is the one of a new order |
| COIN-M | `actualQty`, `isActivated` | The page of all algo orders does not list them; the fixture has the values of a recorded open order |
| USDⓈ-M, COIN-M, Portfolio Margin | `isExpired` | A null in every download link, also in the examples of a completed download |
| Portfolio Margin | `s3Link` | The same as `isExpired` |
| Portfolio Margin | `totalAvailableBalance`, `totalMarginOpenLoss` | An empty text in the account information |
| Portfolio Margin | `cmUnrealizedPNL` | An empty text in the account balance |
| Portfolio Margin | `preventedMatchId`, `preventedQuantity` | A null in the three replies that query margin orders. The page declares both as text; the fixtures have the ID as the integer that the order event shows |
| Margin, Portfolio Margin | `N` | A null, the commission asset of `executionReport` |
| Margin, Portfolio Margin | `C` | An empty text, the original client order ID of `executionReport`. Only a cancellation has one, and the page shows a new order; the fixture has the ID that the page shows in `c` |
| COIN-M | `ap` | The page of the mark price of all symbols of a pair does not list this moving average. The fixture has the mark price of its row, as the recorded stream of one symbol does |
| USDⓈ-M, COIN-M | `exchangeFilters` | An empty list |
| COIN-M | `underlyingSubType` | An empty list; the fixture has the value of the USDⓈ-M page |
| Stocks | `delistingTime` | A null in the exchange information |
| Stocks | `avgFilledPrice`, `filledTotal`, `notional` | A null in the open orders, and the last two also in the detail of an order. The example on the [legacy page of the order history](https://developers.binance.com/legacy-docs/stocks/trade/Equity-Order-History) has all three; the current page shows the last two as null |
| Stocks | `N` | A null, the notional of `orderReport` |

Each field in this table has a value only in a fixture whose note says that it is the value of another
page:

| Products | Fields | What the own page shows, and where the value is from |
| --- | --- | --- |
| USDⓈ-M | `annualizedBasisRate` | An empty text in `basis`. The value is from the COIN-M page |
| Alpha | `message`, `messageDetail` | A null in `fullDepth`. The value is the empty text on the pages of the other Alpha replies |
| USDⓈ-M | `ps` | The page of `!contractInfo` does not list it. The value is from the COIN-M page, because both markets share this stream |
| COIN-M | `ps` | The page of `!forceOrder@arr` and the recorded row have it only inside `o`. The value outside `o` is from the USDⓈ-M page, because both markets share this stream |

Spot is in neither table. Its SBE messages are synthesized from the schema, and many fields, such as
the `orderCapacity` of a new order, have a value only there.

The Rust tests list their exceptions by name with the reason, and an entry that nothing needs fails
too. One field has no value in any fixture: `updateTime` of COIN-M `fundingInfo` is null in the
recorded reply, and the page does not list it, so nothing tests its type.

These are left unread on purpose:

| Field | Reason |
| --- | --- |
| `totalAvailableBalance` of the Portfolio Margin Pro account | The page says to ignore it, and its example is not a number |
| `quoteNotionalLimit` in a binary reply to an order through smart order routing or to a legacy OCO | Such an order refuses the parameter |
| `futureField` and `futureSessionField` | Synthetic fields that no page documents |

The first two tests also add a field to every object of every message, and fail unless it is
reported at its place. The generated `tests/support/unread_models.rs` lists the models that
this check walks.

`tests/ci/test_reply_amounts.py` fails when a price, quantity or rate in a JSON reply
fixture is not a field of its schema, where it would reach the caller only in `extra`.
It also fails when a name that is an exact decimal in one reply is text or an integer in
another. `response_shapes_contract` and `stream_shapes_contract` replace each number in
those fixtures with text and fail when the model still reads the body as before. The fields that
are text on purpose, such as identities and result codes, are listed there by name with
the reason.
`scripts/codegen/generate.py --check` checks the dispatchers and ledger offline.
The wire fixtures are independent of the generated DTO definitions, so a schema
mistake cannot silently change the test input at regeneration time.

Shared REST/WS envelopes, rate evidence, negative venue codes, partial operations,
malformed/truncated bodies and late responses remain covered by `http_contract`,
`product_http_contract`, `websocket_contract`, `product_websocket_contract`,
`advanced_spot_contract` and `advanced_trading_contract`. Successful endpoint data
fixtures deliberately exclude error bodies, except what a Spot cancel-replace with status 409
reports of an accepted new order; a successful HTTP status alone does
not turn a negative venue code into a successful receipt.

## Corrected contracts

Spot REST cancel-all and WebSocket `openOrders.cancelAll` now expose explicit
`Order` and `OrderList` success alternatives. Member failures and unknown evidence
stay in input order. List receipts retain every member and report. The equivalent
Portfolio Margin cancellation and Margin alternatives use the same explicit
shape distinction. Single cancellation can carry a complete order receipt and
list receipt together; list markers select the list model, which retains both
sets of typed fields. A malformed nested report cannot fall through to a simpler
order variant and bypass Decimal validation.

Additional corrections from the all-product audit:

- The session replies type `returnRateLimits`, and on Spot `userDataStream`. Margin's
  `eventStreamTerminated` is a boxed event like the others, so a field it gains is kept.
- USDⓈ-M `!contractInfo` types the pair `ps`, and COIN-M `!forceOrder@arr` also outside `o`,
  because each stream carries the rows of both markets.
- The new order of a Spot WebSocket cancel-replace types `workingTime`, as the REST reply does.
- The three Portfolio Margin replies that query margin orders type `preventedMatchId` as an integer
  (`Option<i64>`, before `Option<String>`). Their catalog pages declare text with the one example
  `"null"`, but the order event of the same product and the Margin and Spot replies state this
  identity as an integer. An integer made the whole reply fail. The printed text `"null"` and a null
  are both read as no identity, as they are for `preventedQuantity`, text with an integer is
  accepted, and any other text refuses the reply.
- `isExpired` of the twelve history download links stays text, as the pages declare it, and a JSON
  boolean is read as the text `true` or `false`. The name and the
  [COIN-M description](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/account#get-futures-order-history-download-link-by-id)
  suggest a boolean, and one made the whole reply fail. The only value the pages print, the text
  `"null"`, is read as no state, and in Portfolio Margin's `s3Link` as no link.
- The commission asset `N` of the Margin and Portfolio Margin `executionReport` reads the printed
  text `"null"` as no asset. Besides these, the pages print that text only for `icebergQuantity`,
  `preventedMatchId` and `preventedQuantity`, which were read so before.
- The assets of USDⓈ-M, Spot, Margin and Portfolio Margin replies are validated as `Asset`. The
  behaviour guide lists the replies that
  [keep one that the type refuses](behaviour-guide.md#identities-on-stream-events). `assetName` of
  Margin's [list of all assets](https://developers.binance.com/en/docs/catalog/core-trading-margin-trading/api/rest-api/market-data#get-all-margin-assets)
  is a code, such as `USDC`. `assetFullName`, `assetName` on the Wallet and Stocks pages, and
  `cexCoinName` of Alpha are names, and `component` of the USDⓈ-M composite index says `baseAsset`,
  so they stay text.
- COIN-M `fundingInfo` no longer has `last_funding_rate` and `next_funding_time`. Neither its page
  nor a recorded reply states them.
- The `ServerShutdown` events of both Spot market sockets carry the whole notice, as the one of
  the WebSocket API does, so a field it gains is kept.
- Spot types the fields that only the [SBE schema states](core-protocols.md#api-sbe), such as
  `orderCapacity`.
- Spot WS trading-day tickers accept scalar and array results. Reference prices
  require a present, nullable price and no fabricated success `code`. SOR accepts
  the documented WS array and native SBE scalar, retaining typed commission asset,
  match type and allocation ID. Cancel/replace preserves failed and null legs.
- USDⓈ-M WS order-book levels reside inside the result and are exact typed levels.
  Five analytics timestamps accept documented integer and quoted-integer forms,
  rejecting fractional or overflowing values. Futures and Portfolio Margin income
  allow an empty symbol for non-trade records. PM UM transaction identity accepts
  documented integer and string forms without a float conversion.
- Spot, USDⓈ-M and COIN-M partial depth events carry the same exact typed levels as the
  diff depth events and order books. A level that is not one price and one quantity
  fails the event.
- Spot `newOrder`, `sorOrder`, `deleteOpenOrders` and both OCO replies type the conditional
  order fields that only the other order replies had, among them `stopPrice`, `icebergQty`,
  `preventedQuantity` and `peggedPrice`. Order-list reports type their `fills`, SOR replies
  their `preventedMatches`, prevented-match rows `takerPreventedQuantity`, and the SBE amend
  reply its `relatedOrders`. The SOR test reply states its commission rates as exact decimals,
  the special rates included.
- PM margin cancel-all types the `icebergQty` of a cancelled list's reports. Its UM algo
  orders type `icebergQuantity` and the attached take-profit and stop-loss prices, which the
  earlier official pages show and the catalog omits.
- These fields were text, so a malformed value was delivered, and are exact decimals now:
  the price and quantity before and after a change in the order modify history of USDⓈ-M,
  COIN-M, PM UM and PM CM; `isolatedWallet`; COIN-M `withdrawAvailable`; the USDⓈ-M
  `longAccount` and `shortAccount` shares; `leverage` wherever the venue quotes it; the
  USDⓈ-M `multiplierDecimal`; and the four multipliers of a Spot execution rule.
- The USDⓈ-M bracket reply for one symbol types `cum` as an exact decimal, as the reply for
  all symbols does, and both Futures contract information events so type `bnf`, `bnc` and
  `cf`. The catalog calls these four integers, yet it calls `cum` a number in the reply for
  all symbols and in both COIN-M bracket replies, and it describes `cf` in the same words.
  The REST notional bounds were decimals already. An integer field would refuse the whole
  bracket table or event over one fraction.
- COIN-M income transaction identity accepts the documented string and, as tolerance,
  the integer USDⓈ-M sends. Both decode to the same exact text. No COIN-M row has been
  observed: Demo served the USDⓈ-M rows on the COIN-M route on 2026-12-23.
- USDⓈ-M and PM quantitative indicators use a typed map for arbitrary instrument
  keys and `ACCOUNT`, with exact Decimal values and thresholds. Shared-host mark
  prices accept the documented unavailable funding-rate sentinel. COIN-M index
  prices retain either documented native identity key, `i` or `s`, and refuse a
  missing identity. USDⓈ-M exposes both documented asset-index routes.
- Margin conditionally omitted isolated-account, transfer, collateral, delisting
  and aggregate fields remain optional. Its list execution/status fields remain
  text. Options price and lot-size filters have separate required fields; its
  cancellation status code remains native text.
- PM untriggered conditional orders do not require a nonexistent resulting order.
  ACK responses and conditional execution-report fields are accepted.
- API SBE projects cancellation arrays, subscription arrays and amend/list-status
  groups into the documented native DTOs. Documented finite nested cancel/replace
  errors decode without allowing arbitrary recursive envelopes. Binary32 values
  become Decimal only when exactly representable; no rounding is introduced.
  The optional binary balance-clear time remains explicitly nullable.

Public response types change to represent these alternatives: consumers must
update their matches and conditional field access. Request identity validation,
mutation retry policy and withdrawal exclusions are unchanged.

## Source disagreements and limits

The catalog pages of the Futures batch order methods show one row that merges an accepted
order with the `code` and `msg` of a refused one, and the Options `exchangeInformation` page one
filter that merges a price filter with a lot size filter. The fixtures state each by itself.

The catalog pages of the Spot methods that cancel all open orders list the fields of a cancelled
order and of a cancelled order list as one object. The Markdown examples of those methods show
them apart, but the one of WebSocket
[`order.cancel`](https://github.com/binance/binance-spot-api-docs/blob/master/web-socket-api.md#cancel-order-trade)
shows one reply with both. The models of a cancelled list therefore have the fields of an order as
optional fields, and a fixture states each form. The REST page of the same request shows no
cancelled list, so its fixture is the WebSocket example.

The migrated catalog omits some whole-body unions and misplaces USDⓈ-M WS book
levels. Legacy official pages supply the missing examples. Both documented
representations are accepted when sources disagree, including SOR scalar/array,
COIN-M index identity keys and quoted timestamps. A homogeneous depth item example
containing only a price is not a valid price/quantity tuple; whole official examples
establish both columns. These source artifacts do not justify relaxing native
financial validation.

Three COIN-M algo methods (`newAlgoOrder`, `cancelAlgoOrder` and `openAlgoOrders`) were
first modelled from the integration notice. The catalog of 2027-01-01 has a
[page for each](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-coin-m-futures/api/rest-api/trade#new-algo-order),
and every reply field it states was compared with the models. Each method has at
least one fixture built from its page's examples beside the earlier one. The open-order page does not list
`activatePrice`, `callbackRate`, `actualQty` or `isActivated`, and neither does the page of
`queryAllAlgoOrders`. Demo sent the last two on an open order, and the first two are in the reply to
a new order. Both models keep the four as optional fields.

PM declares ACK/RESULT/FULL but illustrates FULL; the minimal ACK evidence is cross-referenced with its
official Margin sibling. A single-asset asset-index route has the documented array
payload; an undocumented object form is not inferred. Documentation of a blank
response is represented by the existing transport-normalized empty receipt, not
a claim about whether the venue emits zero bytes or `{}`.

Binary template 999 deliberately refuses, except as an item of a filter or execution
rule list, where it is one `NON_REPRESENTABLE` item. Structurally nullable subscription IDs
do not establish a valid current subscription: those native checks still refuse.
Structural cancel/replace smoke cases with null legs retain explicit unknown
evidence. Legacy listen-key binary templates are structural coverage, not restored
Spot endpoints. Allocation events retain explicit unknown evidence because the
current JSON user-event reference does not advertise a typed allocation event.

This audit establishes coverage of the pinned documented shapes, not live venue
conformance or every future field/business combination. Unknown evidence remains
explicit. No credentialed requests or exchange mutations were needed for this audit.
Final source and implementation review used **gpt-6-astra, high reasoning** across
Spot/binary, Futures, Wallet/Margin/Options/Convert and Advanced Trading. Review
findings were corrected and checked with focused native assertions.
