// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Sub Account SAPI for a master account: its own sub-accounts, transfers between
//! them, and the transfer history.
//!
//! A transfer is sent once and always carries the caller's [`ClientTransferId`].
//! When its answer is lost, read the history with that ID and the same `fromEmail`.
//! A missing row does not prove that nothing moved, and a receipt is not proof of
//! completion: the history row's `status` is.
//!
//! Creating sub-accounts, their API keys, managed sub-accounts, deposit addresses
//! and withdrawals are outside this module.

mod client;
/// Provider-native enumerations with exact unknown-value retention.
pub mod enums;
pub mod event_payloads;
mod identity;
mod rate;
pub mod rest_models;
pub mod rest_requests;
mod validation;
mod wire;

pub use crate::core::sapi::Config;
pub use client::RestClient;
pub use identity::{AccountEmail, ClientTransferId};
