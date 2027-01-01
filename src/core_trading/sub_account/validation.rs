// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use crate::{Decimal, Error};
use serde_json::Value;
use std::collections::BTreeMap;

/// The history interval must be shorter than seven days:
/// <https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#query-universal-transfer-history>.
const HISTORY_INTERVAL_MILLIS: i64 = 604_800_000;

pub(crate) fn validate(op: &str, p: &BTreeMap<String, Value>) -> Result<(), Error> {
    match op {
        "universalTransfer" => transfer(p),
        "queryUniversalTransferHistory" => history(p),
        _ => Ok(()),
    }
}

/// Accept only the routes the catalog lists:
/// <https://developers.binance.com/en/docs/catalog/vip-and-institutional-sub-account/api/rest-api/asset-management#universal-transfer>.
fn transfer(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    let amount = p
        .get("amount")
        .ok_or(Error::Validation("transfer amount"))?;
    if super::wire::parse_decimal(amount).map_err(|_| Error::Validation("transfer amount"))?
        <= Decimal::ZERO
    {
        return Err(Error::Validation("positive transfer amount"));
    }
    let account = |key: &str| p.get(key).and_then(Value::as_str);
    let from_named = p.contains_key("fromEmail");
    let to_named = p.contains_key("toEmail");
    // An omitted email is the master account.
    let named = match (account("fromAccountType"), account("toAccountType")) {
        (Some("SPOT"), Some("SPOT")) | (Some("ALPHA"), Some("ALPHA")) => from_named || to_named,
        (Some("SPOT"), Some("USDT_FUTURE" | "COIN_FUTURE"))
        | (Some("USDT_FUTURE" | "COIN_FUTURE"), Some("SPOT")) => true,
        (Some("SPOT"), Some("MARGIN" | "ISOLATED_MARGIN")) => to_named,
        (Some("MARGIN" | "ISOLATED_MARGIN"), Some("SPOT")) => from_named,
        (Some("MARGIN"), Some("MARGIN")) => from_named && to_named,
        _ => return Err(Error::Validation("undocumented transfer route")),
    };
    if !named {
        return Err(Error::Validation("transfer sub-account email"));
    }
    let isolated =
        [account("fromAccountType"), account("toAccountType")].contains(&Some("ISOLATED_MARGIN"));
    if isolated != p.contains_key("symbol") {
        return Err(Error::Validation("isolated Margin transfer symbol"));
    }
    Ok(())
}

fn history(p: &BTreeMap<String, Value>) -> Result<(), Error> {
    if p.contains_key("fromEmail") && p.contains_key("toEmail") {
        return Err(Error::Validation("one transfer history email"));
    }
    let time = |key: &str| p.get(key).and_then(Value::as_i64);
    if let (Some(start), Some(end)) = (time("startTime"), time("endTime"))
        && (start < 0
            || end < start
            || end
                .checked_sub(start)
                .is_none_or(|span| span >= HISTORY_INTERVAL_MILLIS))
    {
        return Err(Error::Validation("transfer history under 7 days"));
    }
    Ok(())
}

pub(crate) fn validate_time(p: &BTreeMap<String, Value>, _now: u64) -> Result<(), Error> {
    crate::core::validate_parameters(p, &[], &[], &[])
}

// Refusals documented by the product's own error-code page, pinned in
// schema/sub-account-error-codes.json. Failed and pending transfers, unknown
// codes, a 408 and every 5xx stay unknown: none of them says that nothing moved.
pub(crate) fn definitive(status: u16, value: &Value) -> bool {
    crate::core::error::refusal_status(status)
        && value
            .get("code")
            .and_then(Value::as_i64)
            .is_some_and(|code| {
                matches!(
                    code,
                    -1002
                        | -1020
                        | -1021
                        | -1022
                        | -1100
                        | -1101
                        | -1102
                        | -1103
                        | -1104
                        | -1105
                        | -1106
                        | -1111
                        | -1121
                        | -1127
                        | -1128
                        | -1130
                        | -1131
                        | -2014
                        | -2015
                        | -3001
                        | -3002
                        | -3004
                        | -3005
                        | -3011
                        | -3018
                        | -3019
                        | -3020
                        | -3026
                        | -3041
                        | -3043
                        | -5002
                        | -5003
                        | -5007
                        | -5011
                        | -5021
                )
            })
}
