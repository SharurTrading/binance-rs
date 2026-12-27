// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{
        Cost, Operation,
        sapi::{SapiCost, SapiWeight},
    },
};
use serde_json::Value;
use std::collections::BTreeMap;
pub(crate) fn cost(op: Operation, _p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    if op.weight == 0 {
        return Err(Error::Configuration("missing Convert quota evidence"));
    }
    Ok(Cost {
        exit: crate::core::rate::reserve::ExitEligibility::from_flag(op.name == "cancelLimitOrder"),
        sapi: Some(SapiCost {
            requests_per_minute: None,
            endpoint: op.path,
            weight: SapiWeight::single(
                !matches!(
                    op.name,
                    "listAllConvertPairs" | "queryOrderQuantityPrecisionPerAsset"
                ),
                op.weight,
            ),
            requests_per_second: None,
        }),
        ..Cost::default()
    })
}
