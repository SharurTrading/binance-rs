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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advanced_trading::portfolio_margin_pro::rest_requests::QueryPortfolioMarginAssetIndexPrice;
    use crate::core::{Budgets, Request};

    /// The read of every asset costs 50 by IP and the read of one asset 1, of 12,000 a minute.
    #[test]
    fn naming_one_asset_costs_a_fiftieth_of_reading_every_asset() {
        let one = BTreeMap::from([("asset".to_owned(), Value::from("BTC"))]);
        for (parameters, reads) in [(BTreeMap::new(), 240), (one, 12_000)] {
            let budgets = Budgets::sapi().unwrap();
            let cost = cost(QueryPortfolioMarginAssetIndexPrice::OP, &parameters).unwrap();
            // Another account draws on the same counter: the weight counts by IP.
            for _ in 0..reads {
                budgets.for_account().admit(cost, 0).unwrap();
            }
            assert!(
                matches!(budgets.admit(cost, 0), Err(Error::Admission { .. })),
                "{reads}"
            );
        }
    }
}
