// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! COIN-M Futures: inverse contract, account, and transport semantics.
//!
//! Conditional orders are bound over REST, except the cancel-all of one symbol. That call
//! and the WebSocket API methods `algoOrder.place` and `algoOrder.cancel` are tracked in
//! [issue #250](https://github.com/SharurTrading/binance-rs/issues/250). The repository's
//! `docs/spot-coinm-coverage.md` lists every bound operation.
//!
//! All operations use caller deadlines. The library never retries a mutation.
//! Construct `Config` with an explicit demo/production environment; it draws on
//! the process's IP weight pool for that environment. WebSocket drivers run on
//! caller-owned tasks.

mod client;
mod config;
pub mod enums;
mod error_codes;
pub mod event_payloads;
mod exit_reads;
mod rate;
mod recovery_reads;
mod recovery_streams;
pub mod rest_models;
pub mod rest_requests;
pub mod stream_models;
mod stream_names;
pub mod streams;
mod symbol_information;
mod validation;
mod websocket;
pub mod wire;
pub mod ws_models;
pub mod ws_requests;

pub use crate::core::socket::QueueStats;
pub use client::RestClient;
pub use config::{Config, Environment, Protocol};
pub use streams::{Route, Stream, StreamEvent, Streams};
pub use websocket::{ApiEvent, ApiEvents, ConnectionDriver, WsClient};
