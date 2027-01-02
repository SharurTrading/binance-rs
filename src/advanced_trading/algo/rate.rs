// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{Cost, Operation, rate::reserve::ExitEligibility, sapi::SapiCost},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) fn cost(op: Operation, _p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    Ok(Cost {
        exit: ExitEligibility::from_flag(matches!(
            op.name,
            "cancelAlgoOrderFutureAlgo" | "cancelAlgoOrderSpotAlgo"
        )),
        sapi: Some(SapiCost::new(&op, op.weight)?),
        ..Cost::default()
    })
}
