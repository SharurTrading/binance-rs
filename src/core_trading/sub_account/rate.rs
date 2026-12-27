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
    let uid = op.name == "querySubAccountAssetsV4";
    charged(op, SapiWeight::single(uid, op.weight))
}

/// The cost of an endpoint documented with an IP weight and a UID weight at once.
pub(crate) fn cost_in_both_scopes(
    op: Operation,
    _p: &BTreeMap<String, Value>,
    uid: u64,
) -> Result<Cost, Error> {
    charged(op, SapiWeight::IpAndUid { ip: op.weight, uid })
}

fn charged(op: Operation, weight: SapiWeight) -> Result<Cost, Error> {
    if op.weight == 0 {
        return Err(Error::Configuration("missing Sub Account quota evidence"));
    }
    Ok(Cost {
        sapi: Some(SapiCost {
            endpoint: op.path,
            weight,
            requests_per_second: op.requests_per_second,
            requests_per_minute: op.requests_per_minute,
        }),
        ..Cost::default()
    })
}
