<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Contributing

Read [AGENTS.md](AGENTS.md) before changing code. This repository is an independent
Binance inner client; consuming application policy does not belong here.

The checked-in toolchain installs Rust, Clippy, and rustfmt. Local checks are:

```sh
python3 scripts/codegen/generate.py --check
python3 -m unittest discover -s tests/ci -p 'test_*.py'
python3 scripts/ci/check_recordings.py
cargo fmt --all -- --check
bash scripts/ci/check_spdx_headers.sh
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-targets --all-features --locked
cargo test --doc --all-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps --locked
cargo package --locked
cargo deny --locked check
cargo audit --file Cargo.lock --deny warnings
npx --yes markdownlint-cli2@0.23.3
gitleaks git --no-banner --redact --log-opts="--all" .
```

Install `cargo-deny`, `cargo-audit`, Gitleaks, and Node.js separately when running
their checks locally; CI pins its tool versions. Package verification requires a
clean checkout. Before the first commit, `cargo package --locked --allow-dirty`
can validate local work without publishing anything.

Optionally enable the formatting/Clippy pre-commit hook:

```sh
git config core.hooksPath hooks
```

Use synthetic fixtures, [checked recordings](#recordings) and local mock servers. Live
provider access does not belong in ordinary tests. Describe validation and relevant protocol sources in every PR;
disclose AI authorship with the exact model name when applicable.

Bindings derive from pinned protocol facts in `schema/`. The generator uses the
Python standard library and the pinned rustfmt; it performs no downloads. After
`normalize_binary.py` pins another SBE schema, `synthesize_binary.py` rebuilds the
binary corpus from it; never edit the corpus bytes by hand. Read
[coverage and provenance](docs/coverage.md) before updating facts, required event
evidence, financial classification, or rate weights. Generated code remains under
the same strict Rust gates as handwritten transport.

## Recordings

Synthetic fixtures, public recordings, and scrubbed recordings of Demo sessions the
operator authorized may be committed once the check below passes. Recordings from a
production account never are. CI stays offline and credential-free.

- **Record** by running an ignored probe, which writes `tests/fixtures/<run>-<date>.json`
  (UTC) and never replaces a file. The Demo probes place orders, so they need the
  operator's authorization. The [README](README.md#development-and-verification) names
  them.

  ```sh
  cargo test --test demo_order_echo_capture usdm_close_position -- --ignored --nocapture
  ```

  A probe keeps the replies about single orders, algo orders, funding information and
  exchange listings, and the events of the user stream it opens. It records them before it
  reads them, so one that this crate cannot read is kept. It leaves out every other call,
  such as the reads of positions and open orders, so a change in those replies never shows.
  There are two exceptions. The run of `demo-coinm-algo-lifecycle` includes one listing of the
  open algo orders, which it keeps. The Spot probe keeps all that its WebSocket API connection
  brings, and no REST reply.

  Of an exchange listing, a recording keeps only each row's symbol, contract type and status.
  COIN-M's `contractStatus` is written as `status`. No comparison shows what Binance changes
  in the rest of a listing, or in the order of its fields. Of a refusal, a recording keeps the
  HTTP status, code and message. Of a listing that is not JSON it keeps only the HTTP status,
  and the other listings as usual. The run then counts as failed, and the probe's error names
  the first listing that failed.

  A run that failed says so in the recording's `note`. Do not commit it as a complete one,
  and move it away before you run the probe again on the same day. If Binance sent something
  that the check below refuses, such as a field that nobody classified or any other reply that
  is not JSON, the probe writes nothing and names the place. Classify a new field, then run the
  probe again.

  `demo_coinm_order_capture` repeats `demo-coinm-post-only-refusal` and
  `demo-coinm-algo-lifecycle`, and `demo_spot_report_capture` repeats
  `demo-spot-execution-reports`.
  [Live checks](docs/live-checks.md#checks-that-need-the-operator) has the commands.

  If you scrub Spot frames by hand, keep each one whole: the WebSocket API puts every user
  event in an envelope, `{"subscriptionId":0,"event":{…}}`.

- **Scrub** happens before the file is written. Each account identifier and amount becomes
  a stand-in with the same JSON type, length, sign and zeros, and one real value has one
  stand-in throughout the file, whose `scrub` member says so. The fields of each reply and
  event, their order, symbols, enumeration values, times, public prices, and the prices and
  sizes that the probe's own orders asked for stay as Binance sent them. To scrub other
  recorded text, pipe it through `python3 scripts/ci/check_recordings.py --scrub NAME`, where
  `NAME` is the fixture's file name. Keep unscrubbed text out of the repository.
- **Check** with `python3 scripts/ci/check_recordings.py`. CI runs it too. In
  `tests/fixtures` it fails on a file that
  [recording_fields.json](scripts/ci/recording_fields.json) does not declare, on a recorded
  field that file does not classify, on a value that does not fit its class, and on an
  account value that is not a stand-in. Classify a new field from Binance's documentation,
  and as an identifier or amount when in doubt. In every file that Git does not ignore, it
  fails on text shaped like a key, signature, listen key, email address or public IP address.

  The check cannot recognise everything. Outside `tests/fixtures`, and in the synthetic
  files there, it knows a recording only by a named time later than September 2026, such as
  `"E"` or `"updateTime"`. In the synthetic files a case's `provenance` also counts. An order
  reply without a time, or an amount in prose, passes. In `schema/` it looks for credentials
  only.

  In a recording, it refuses a message or note that repeats a value of four or more characters
  exactly as another field held it before a stand-in replaced it. Otherwise an amount in a
  message passes, for example one that is rounded. So does an identifier there that is short,
  holds no digits, or is split by dashes, commas or spaces. So keep recordings in
  `tests/fixtures`, and read what you commit.
- **Compare** a newer recording with an older one of the same run. This lists events and
  order states that came, went or arrived in another order, and for each one its added and
  removed fields, changed types and field order, and changed symbols, assets, enumeration
  values, flags, codes, messages, rate limits and HTTP status. It reads a Spot event inside
  its envelope and compares the envelope too:

  ```sh
  python3 scripts/ci/compare_recordings.py OLDER NEWER
  ```

  Replies are compared in their own order and user events in theirs. Whether an event came
  before or after a reply is not compared, because in Futures they travel on different
  connections. Neither is the order of the rows in a list, such as `rateLimits` or balances.

  It ignores stand-ins, times and every other number, except one that turns from `1` to
  `1.0` or the like: it reports that only where both recordings hold the number, because
  Binance varies the decimal places itself. It compares the HTTP status only where both
  recordings state it. Not every difference is a change at Binance: an order that filled in
  more parts adds events.

  Exchange listings and funding information hold other markets every day. There it ignores
  which markets came and went, and which market has which contract type or status. It reports
  a value that no market had before, and a funding interval, cap or floor that changed for a
  symbol in both recordings.

  The first comparison with an early recording also lists what that one left out:

  - The run of 2026-12-12 holds both futures markets in one file, so add `--only usdm` or
    `--only coinm` to compare a newer `demo-gte-gtc-usdm` or `demo-gte-gtc-coinm` file with
    it. It holds only the algo order's placement, its first `ALGO_UPDATE` and its query, so
    every other reply and event of the newer run counts as added. Its COIN-M event lacks the
    account alias, so the field `i` counts as added too.
  - `demo-coinm-ws-order-echo` of 2026-12-12 and `demo-coinm-algo-lifecycle` of 2026-10-03
    hold no user events.
  - `demo-spot-execution-reports` of 2026-12-26 holds one report each from two sessions, so
    both replies and every other event of a newer run count as added. Its events lack their
    envelope, so the fields `envelope`, `envelope.event` and `envelope.subscriptionId` count as
    added too, and its first report lacks the commission asset `N`.
  - The cross-margin files of 2026-10-11 hold sorted fields and only account updates, no order
    replies. The COIN-M one lacks the account alias `i` too.
  - `demo-coinm-funding-info` of 2026-10-03 holds one row of the reply.
  - The two `public-exchange-info` files of 2026-10-11 hold production only, so the Demo
    listings of a newer `exchange-info` file count as added.

## Local build cache

Kache is optional and speeds up only local builds of this repository. Crates that
depend on this one never use it, and CI does not use it (it caches with
`Swatinem/rust-cache`). To opt in, install it and run its one-time setup, which
covers every repository on the machine:

```sh
cargo install kache --locked
kache init
kache doctor
```

[.kache.toml](.kache.toml) keeps the cache local-only, with no remote backends or
planner, and isolates this repository's entries under its own key salt;
`kache doctor` lists it as the config file. The
[Kache quick start](https://ninja.kunobi.com/docs/kache/getting-started/quick-start)
covers the rest.
