// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Spot Trading: asset balances, order amounts, and transport semantics.
//!
//! JSON catalog coverage includes advanced order lists and partial cancel/replace.
//! Native FIX/SBE protocols have separate modules. The repository's `docs/core-protocols.md`
//! says what verifies them and what does not. The live checks of SBE order replies,
//! WebSocket API replies and market-stream frames, of the order book weight above 5,000
//! levels, of a `LIMIT_MAKER` iceberg that names no time in force and of
//! `ListTriggerAction` on FIX order lists are tracked in
//! [issue #263](https://github.com/SharurTrading/binance-rs/issues/263).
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
pub mod fix;
mod identity;
mod order_fields;
mod order_lists;
mod rate;
mod recovery_reads;
mod recovery_streams;
pub mod rest_models;
pub mod rest_requests;
pub mod sbe;
pub mod stream_models;
mod stream_names;
pub mod streams;
mod validation;
mod websocket;
pub mod wire;
pub mod ws_models;
pub mod ws_requests;

pub use crate::core::socket::QueueStats;
pub use client::RestClient;
pub use config::{Config, Environment};
pub use identity::ClientOrderId;
pub use streams::{Route, Stream, StreamEvent, Streams};
pub use websocket::{ApiEvent, ApiEvents, ConnectionDriver, WsClient};
