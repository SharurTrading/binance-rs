// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{
    Error,
    core::{Cost, Operation, sapi::SapiCost},
};
use serde_json::Value;
use std::collections::BTreeMap;
pub(crate) fn cost(op: Operation, p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    // The pinned weight is that of every asset; naming one asset costs less.
    let weight = match op.name {
        "queryPortfolioMarginAssetIndexPrice" if p.contains_key("asset") => 1,
        _ => op.weight,
    };
    Ok(Cost {
        sapi: Some(SapiCost::new(&op, weight)?),
        rolling: match op.name {
            "bnbTransfer" => Some(crate::core::rate::RollingLimit {
                endpoint: op.path,
                window_millis: 600_000,
                requests: 2,
            }),
            "fundAutoCollection" => Some(crate::core::rate::RollingLimit {
                endpoint: op.path,
                window_millis: 3_600_000,
                requests: 500,
            }),
            _ => None,
        },
        ..Cost::default()
    })
}
