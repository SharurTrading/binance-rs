// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

#![doc = include_str!("../README.md")]

/// Generated test dispatch names the models as an external test does.
#[cfg(test)]
extern crate self as binance_client;

pub mod advanced_trading;
pub mod core_trading;
pub use core_trading::{coinm, convert, margin, options, spot, sub_account, usdm, wallet};
mod core;

pub use core::{
    AccountKey, AccountUsage, BudgetLimits, Budgets, ExitReserve, HoldCause, HoldControl,
    HoldEvent, HoldObserver, HoldSnapshot, HoldToken, LimitSource, PoolEnvironment, PoolKey,
    PoolUsage, VenuePool, WeightPools, WindowUsage,
};
pub use core::{
    Asset, ClientOrderId, Clock, Credentials, Error, MalformedField, OperationLeg, Outcome,
    PartialOperation, RateEvidence, RequestAdmission, RequestId, RequestReceipt, Response,
    ResponseMeta, SensitiveString, Signer, StatedIdentity, StreamControl, Symbol, SystemClock,
    TimeUnit, TransportFailure, VenueFailure, VenueMessage,
};
pub use rust_decimal::Decimal;
