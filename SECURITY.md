<!--
SPDX-FileCopyrightText: 2026 Kevin Monaghan
SPDX-License-Identifier: MIT-0
-->

# Security

Report vulnerabilities through [GitHub private vulnerability reporting](https://github.com/SharurTrading/binance-rs/security/advisories/new).
Do not post credentials, signing material, signed URLs, account identities, or raw
provider captures in public issues.

Callers acquire and store credentials. The library never reads environment variables
or credential files. API keys/HMAC key bytes and supplied PKCS#8 DER use zeroizing
storage; parsed asymmetric keys are owned by AWS-LC. Credentials and sensitive
provider strings redact `Debug`. Explicit access/serialization can reveal their
contents and must not be logged. Ordinary financial DTOs contain private account
data; their debug representation is not a safe logging format.

## Listen keys in memory

A listen key opens its account's user-data stream. Every copy this library makes is
redacted, and zeroized when its last handle drops: the typed response, the WebSocket
address, and the parameters and body of a Margin v1 renewal. This holds for USDⓈ-M,
COIN-M, Options, Margin v1 and v2, Portfolio Margin, Portfolio Margin Pro and Stocks.
Events and fields this library does not know are kept as received and not zeroized.

The libraries below copy a key into buffers of their own, free them uncleared, and offer
no way to clear them. Checked against the versions in `Cargo.lock`:

| Copy that remains | Held by |
| --- | --- |
| The upgrade request, whose path ends in the key, and the smaller buffers it outgrew | tokio-websockets 0.13.4, `src/client.rs`: `build_request` fills a growing `Vec` that `connect_on` drops |
| A WebSocket message naming a key: a Futures WebSocket API start reply or a `listenKeyExpired` event | tokio-websockets 0.13.4, `src/proto/codec.rs`: a payload is a slice of the connection's read buffer |
| An HTTP reply that issues a key, if hyper still holds its read buffer once the reply is decoded. Otherwise this library clears it | hyper 1.13.1, `src/proto/h1/io.rs`: `read_mem` returns a slice of the buffer, and `poll_read_from_io` moves to a new one on a later read |
| The text of either reply after TLS decryption | rustls 0.23.49: records are decrypted in place in `src/msgs/deframer/buffers.rs`, then copied by `take_received_plaintext` in `src/common_state.rs` |
| The strings of a message that does not decode as its type, or that writes the key with JSON escapes | serde_json 1.0.157, `src/value/de.rs` and the scratch buffer in `src/de.rs` |

The operating system's socket buffers, swap and crash dumps are outside this too, as is
any copy the caller makes. API keys and Margin listen tokens pass through the same
libraries, and this library's own request headers and WebSocket API messages also hold
them uncleared.

## Transport and operation

TLS uses an explicit Rustls provider and trusted roots. Insecure URLs are refused
except exact loopback fixture hosts; URL credentials, query strings, and fragments
in endpoint configuration are refused. Ambient proxies, automatic redirects, and
mutation retries are disabled. WebSocket dependency logging was audited to avoid
raw handshake/frame logging. Errors retain safe operation evidence, not sensitive
URLs or raw bodies. Re-audit transport dependencies when changing versions.

Consumers own socket driver tasks and must close/drain/join them. Dropping or
aborting a driver is not orderly retirement. Actual transport loss is explicit;
unresolved mutation outcomes require venue reads before further action.
Only synthetic fixtures belong in this public repository. Credentialed tests and
trading operations require explicit operator authorization; ordinary CI has neither.
