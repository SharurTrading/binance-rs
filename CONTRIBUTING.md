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

- **Scrub** happens before the file is written. Each account identifier and amount becomes
  a stand-in with the same JSON type, length, sign and zeros, and one real value has one
  stand-in throughout the file. Fields, events, their order, symbols, enumeration values,
  times, public prices, and the prices and sizes that the probe's own orders asked for stay
  as Binance sent them. To scrub other recorded text, pipe it
  through `python3 scripts/ci/check_recordings.py --scrub NAME`, where `NAME` is the
  fixture's file name. Keep unscrubbed text out of the repository.
- **Check** with `python3 scripts/ci/check_recordings.py`. CI runs it too. It fails on
  credentials anywhere in the repository, on account values that are not stand-ins, on a
  recording quoted outside `tests/fixtures`, on a fixture that
  [recording_fields.json](scripts/ci/recording_fields.json) does not declare, and on a
  recorded field that file does not classify. Classify a new field from Binance's
  documentation, and as an identifier or amount when in doubt.
- **Compare** a newer recording with an older one of the same run. This lists added and
  removed fields and events, changed types and order, and new enumeration values:

  ```sh
  python3 scripts/ci/compare_recordings.py OLDER NEWER
  ```

  The run of 2026-12-12 holds both futures markets in one file, so add `--only usdm` or
  `--only coinm` to compare a newer `demo-gte-gtc-usdm` or `demo-gte-gtc-coinm` file with
  it. The cross-margin files of 2026-10-11 hold sorted fields and only account updates, so
  the first comparison with them reports those differences too.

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
