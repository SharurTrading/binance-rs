<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Live checks

Some behavior rests on Binance's pages alone, where they leave something open or contradict
each other. This page holds what was read from Binance itself, with its date, and the checks
that still have to be run. Each check is an ignored test: it runs only when somebody asks for it
by name.

## Public reads of 2027-01-02

These reads used no key and no signature. Each stream was listened to for 60 seconds, one
connection at a time. Times are UTC.

| Question | Result | Still open |
| --- | --- | --- |
| Do the Options [test hosts](https://developers.binance.com/en/docs/products/derivatives-trading-options/general-info#testnet-api-information) answer? | 02:36 to 03:03: every unsigned read on `testnet.binancefuture.com` answered HTTP 200, but for `GET /eapi/v1/openInterest`, which refused two BTC and one ETH expiry with `-6010`. On `fstream.binancefuture.com`, `/market/` sent index and mark prices and `/public/` connected | No open-interest, new-symbol or candle event came on `/market/`, and none at all on `/public/`, for one contract that did not trade. `/private/` needs a listen key |
| Which open-interest stream does Options production send? | 03:03: [`<underlying>@optionOpenInterest@<expirationDate>`](https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-options/api/ws-streams/market#open-interest) sent one event for each of the 24 BTC and ETH expiries. The old name `<underlying>@openInterest@<expirationDate>` was accepted in a `SUBSCRIBE` and sent nothing | Nothing |
| What limits does Options state? | Production: 400 weight a minute, 100 orders a minute, 30 orders per ten seconds. Test environment: 6,000, 6,000 and 300 | Nothing |
| What do both Futures markets' `!forceOrder@arr` streams send? | 02:40 to 02:56, in two runs: 24 rows from USDⓈ-M and 28 from COIN-M. Every row was a USDⓈ-M contract (`st` 1), on the COIN-M stream too. Both put `ps` and `st` inside `o`, where neither page shows `st`. Order type, time in force and status were `LIMIT`, `IOC` and `FILLED`, which both markets document | No row of a COIN-M contract (`st` 2) came, so where those put `ps` and `st` is not seen |
| What does a `!contractInfo` frame look like? | None came on either market in the same runs | Everything: the types rest on the pages |
| What does a Spot order book above 5,000 levels weigh? | 02:43 and 02:54: requests for 5,000, 5,001 and 7,500 levels each raised the counter by 250, over REST and over the WebSocket API. The [pages](https://developers.binance.com/en/docs/products/spot/rest-api#order-book) say 500 above 5,000, which the client charges | The weight of a FIX depth request |
| Does the Spot WebSocket API answer in SBE? | 02:54: `time`, `exchangeInfo`, `depth` and a refusal (`-1121`) were decoded from schema 3:6 | The reply to an order, see below |

To make them again:

```sh
cargo test --locked --test live_public_read NAME -- --ignored --nocapture --test-threads=1
```

`NAME` is `options_test_hosts_answer`, `options_production_sends_open_interest`,
`futures_markets_send_each_others_rows`, `spot_rest_counts_depth` or
`spot_websocket_api_answers_in_sbe_and_counts_depth`. Without a name, all five run. Each fails
if the client cannot read a record, and prints which events did not come. The old
open-interest name is not among them, because the client does not offer it.

## Checks that need the operator

None of these has been run on Binance since it was written or last changed. Each is a gap until
the operator authorizes and runs it, and records the answer with its date here and in the page
named beside it.

Normal CI runs those in `demo_spot_orders`, `demo_coinm_order_capture` and
`demo_spot_report_capture` against a loopback venue, from the first request to the cleanup, also
where an answer is lost or unreadable or a cancel is refused. The venue also gives the last two
files other answers than the recorded ones, and events that are missing or unreadable. That shows
that each probe can reach its answer and cleans up or fails, and that those in the last two files
fail on such a change. It does not show what Binance answers.

| Question | Probe | Rests on |
| --- | --- | --- |
| Which rate header answers the Travel Rule V2 withdrawal history? | `travel_rule_v2_withdrawal_history_names_its_limit` | [Wallet](wallet-coverage.md#travel-rule-v2-withdrawal-history-weight) |
| Which rows of the v1 margin capital flow omit `symbol`? | `margin_v1_capital_flow_states_its_symbols` | [Margin](margin-coverage.md#capital-flow) |
| Does an SBE market stream decode? | `sbe_market_streams_send_frames` | [FIX and SBE](core-protocols.md#verification-and-remaining-blockers) |
| Does an SBE order reply decode, over REST and the WebSocket API? | `order_replies_in_sbe` | [FIX and SBE](core-protocols.md#verification-and-remaining-blockers) |
| May a Spot `LIMIT_MAKER` iceberg name no time in force? | `limit_maker_iceberg_without_a_time_in_force` | [Spot icebergs](spot-coinm-coverage.md#spot-iceberg-orders) |
| What do `ListTriggerAction` `1` and `2` do to the pending pair of a FIX OTOCO or OPOCO? | `list_trigger_actions_on_a_pending_pair` | [FIX order lists](core-protocols.md#sources-and-pinned-facts) |
| Do the echoes of a close-position algo order and of COIN-M WebSocket API orders still look as recorded on 2026-12-12? | The three in `demo_order_echo_capture` | [Spot and COIN-M](spot-coinm-coverage.md) |
| Does COIN-M still refuse a post-only order that would take with `-5022`, as recorded on 2026-12-24? | `demo_coinm_post_only_refusal` | [Behaviour guide](behaviour-guide.md) |
| Do the replies to placing, listing and cancelling a COIN-M algo order still look as recorded on 2026-10-03? | `demo_coinm_algo_lifecycle` | [Spot and COIN-M](spot-coinm-coverage.md) |
| Does Spot still report a pending stop without a size, and its end without a client order ID, as recorded on 2026-12-26? | `demo_spot_execution_reports` | [Spot and COIN-M](spot-coinm-coverage.md) |

Two signed reads go to production, because Binance has no Demo for these hosts. They need a key
that can only read, and print header names and counts only. The margin check reads isolated
records only for the pair in `BINANCE_ISOLATED_SYMBOL`; leave it out to read cross margin alone.

```sh
export BINANCE_READ_ONLY_KEY=... BINANCE_READ_ONLY_SECRET=... BINANCE_ISOLATED_SYMBOL=BTCUSDT
cargo test --locked --test live_keyed_read travel_rule_v2_withdrawal_history_names_its_limit -- --ignored --nocapture
cargo test --locked --test live_keyed_read margin_v1_capital_flow_states_its_symbols -- --ignored --nocapture
```

The market streams and FIX take only an Ed25519 key, here one of the Demo account. The streams
need no permission. The FIX probe needs `FIX_API`, and the permission to read and trade over
REST. `key.pem` is the private key as `openssl genpkey -algorithm ed25519` writes it.

```sh
export TEST_ED25519_KEY=... TEST_ED25519_PKCS8="$(grep -v -e '-----' key.pem | tr -d '\n')"
cargo test --locked --test live_keyed_read sbe_market_streams_send_frames -- --ignored --nocapture
TEST_PLACES_DEMO_ORDERS=1 cargo test --locked --test demo_spot_orders list_trigger_actions_on_a_pending_pair -- --ignored --nocapture
```

The others take an HMAC key of the Demo account. These and the FIX probe place small Demo
orders, cancel them, sell or close what was filled, and fail unless Binance then shows nothing
left. The error says what it showed, and the operator then has to look at the account. The FIX
probe counts the open orders of a pair only after its working order has filled. Where it says that
there was no fill, the list answers nothing about its pair; a refusal is printed with its code.

```sh
export TEST_PLACES_DEMO_ORDERS=1 TEST_KEY=... TEST_SECRET=...
cargo test --locked --test demo_spot_orders limit_maker_iceberg_without_a_time_in_force -- --ignored --nocapture
cargo test --locked --test demo_spot_orders order_replies_in_sbe -- --ignored --nocapture
cargo test --locked --test demo_order_echo_capture usdm_close_position_algo_echoes_gte_gtc_and_cleans_up -- --ignored --nocapture
cargo test --locked --test demo_order_echo_capture coinm_close_position_algo_echoes_gte_gtc_and_cleans_up -- --ignored --nocapture
cargo test --locked --test demo_order_echo_capture coinm_websocket_order_echoes_carry_typed_fields_and_clean_up -- --ignored --nocapture
cargo test --locked --test demo_coinm_order_capture demo_coinm_post_only_refusal -- --ignored --nocapture
cargo test --locked --test demo_coinm_order_capture demo_coinm_algo_lifecycle -- --ignored --nocapture
cargo test --locked --test demo_spot_report_capture demo_spot_execution_reports -- --ignored --nocapture
```

Do not interrupt a probe, because that skips its cleanup. The last one waits up to 15 minutes for
the market to rise by about two hundredths of a percent, so that its target fills. With these errors
it did not fill, mostly because of how the market moved. Nothing is then left of what the probe
bought, and the question stays open: run it again.

- `no report said in time`: the time ran out. If the text does not end with `unread: []`, the client
  could not read an event: go by the last paragraph on errors below instead.
- `the entry is`, `the target is` or `the stop is`, then the status and, in brackets, the
  [reason](https://developers.binance.com/en/docs/products/spot/enums#expiry-reasons) that Binance
  states for an expired order. Binance does not say which order it reports first, so one cause can
  give several texts. No run has shown them yet; these are the ones that its pages lead to expect:
  - The market fell by two percent, and the stop started to work:
    `the target is EXPIRED (OCO_TRIGGER)`, `the stop is PARTIALLY_FILLED` or `the stop is FILLED`.
  - Binance could not place the target, for example because the market had reached it already:
    `the target is EXPIRED (REJECTED)`.
  - The entry could not fill whole: `the entry is EXPIRED (UNFILLED_FOK_ORDER_EXPIRED)` or
    `the target is EXPIRED (OTO_PHASE_ONE_EXPIRED)`.

If the target filled only in part, the rest can be worth less than Binance lets a market order
[sell](https://developers.binance.com/en/docs/products/spot/filters#notional). The error then says
`not proven empty` and how much BTC is left. Sell that together with other BTC of the Demo account,
or keep it: it does not stop another run.

The last three check what Binance answered only after their cleanup. These errors say that the
answer differs from the recording, which is the answer to the question. Run the probe again only
where the text says so:

- `-5022 was expected`, and what Binance said instead. Where it says that Binance took the order,
  the market may also have risen by a tenth of a percent just before: run the probe once more.
  Another [code](https://developers.binance.com/en/docs/products/derivatives-trading-coin-futures/error-code)
  can be about the account or the key, such as `-2019` for too little margin. That leaves the
  question open: put it right and run the probe again.
- `the venue did not list and cancel the one order that it had taken`. The recording holds the
  listing and the reply to the cancel, so it shows which of them differs. Run the probe once more
  if the listing is empty, because it may have come too early, or if it also holds an order that
  somebody else placed meanwhile.
- `the reports on the stop changed`, and how: the size in each report while it was pending,
  recorded as `[None]`, and each report on its end, recorded with the status `EXPIRED`, the client
  order ID `Absent` and the reason `OCO_TRIGGER`. `Invalid` is a value that names no order either,
  such as an empty text, and `Present` is an ID.
  - `still open 5s after the target had filled`: the fill did not end the stop, and the cleanup
    cancelled it. An end without these words is one that Binance made itself, also where the
    status is `CANCELED`.
  - `no report that names its end`: the target filled, and the report on the end of the stop did
    not come or did not name its order.

Any other error leaves the question open. If it says that a reply or an event could not be read,
another run is likely to end the same way: look at what the recording holds, and correct the client
first.

All but the first two write a scrubbed recording to `tests/fixtures`;
[CONTRIBUTING.md](../CONTRIBUTING.md#recordings) says how to check and compare it. A run that
failed writes one too, and its `note` says so if something may be missing. No probe replaces a
recording, so move that file out of `tests/fixtures` before you run the probe again on the same UTC
day.
