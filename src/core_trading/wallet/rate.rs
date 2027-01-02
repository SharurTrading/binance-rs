// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{Cost, Operation, sapi::SapiCost},
};
use serde_json::Value;
use std::collections::BTreeMap;

// Every scope and per-second cap is the pinned schema's. Two need a word:
// - withdrawHistoryV2 is charged by address although a 2025-01-15 change-log entry calls its
//   weight UID: the endpoint's page says IP, and its weight text was updated after that entry.
//   docs/wallet-coverage.md records the sources and what stays unconfirmed.
// - The withdrawHistory endpoint page annotates its UID weight 18000 as "10 requests per
//   second", corroborated by the 2023-09-04 Wallet change log. General info's independent
//   180,000/minute UID budget implies 10/minute for an 18000-weight call; the client
//   conservatively enforces both documented budgets rather than choosing between them.
pub(crate) fn cost(op: Operation, _p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    Ok(Cost {
        sapi: Some(SapiCost::new(&op, op.weight)?),
        ..Cost::default()
    })
}
