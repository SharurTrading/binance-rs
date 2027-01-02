// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which selections a Spot read takes. The rules hold on both transports unless an operation
//! has its own name on each. `docs/spot-coinm-coverage.md#spot-parameter-selection` lists them
//! with their pages.

use crate::{
    Error,
    core::{
        ParameterView,
        interval::{Interval, id_excludes_times},
        selection::{at_least_one, at_most_one},
    },
};
use serde_json::Value;

pub(super) fn validate(op: &str, p: &impl ParameterView) -> Result<(), Error> {
    at_most_one(p, &["symbol", "symbols"], "symbol conflicts with symbols")?;
    match op {
        "ticker" | "tickerTradingDay" => at_least_one(
            p,
            &["symbol", "symbols"],
            "ticker symbol selection required",
        )?,
        // `permissions` and `symbolStatus` may stand together.
        "exchangeInfo" => {
            for filter in ["permissions", "symbolStatus"] {
                for selection in ["symbol", "symbols"] {
                    at_most_one(
                        p,
                        &[selection, filter],
                        "permissions and symbolStatus conflict with symbol and symbols",
                    )?;
                }
            }
        }
        "executionRules" => at_most_one(
            p,
            &["symbol", "symbols", "symbolStatus"],
            "execution rules take one parameter",
        )?,
        "myPreventedMatches" => {
            let ids = ["orderId", "preventedMatchId"];
            at_least_one(p, &ids, "prevented match identity required")?;
            at_most_one(p, &ids, "orderId conflicts with preventedMatchId")?;
            at_most_one(
                p,
                &["preventedMatchId", "fromPreventedMatchId"],
                "fromPreventedMatchId needs orderId",
            )?;
        }
        _ => (),
    }
    id_excludes_times(p, ids_without_times(op))
}

/// The smallest time read as microseconds. As milliseconds it is in the year 5138, as microseconds
/// in 1973. Binance does not say how it tells the two apart.
const FIRST_IN_MICROSECONDS: i64 = 100_000_000_000_000;

/// The order of the two bounds, and the `longest` range in milliseconds that the page allows.
///
/// Spot takes "milliseconds or microseconds" for either bound, whatever unit the client reads, so
/// the values decide. Two bounds in different units are the venue's to compare:
/// <https://developers.binance.com/en/docs/products/spot/rest-api#general-api-information>
/// <https://developers.binance.com/en/docs/products/spot/web-socket-api#general-api-information>
pub(super) fn time_range(p: &impl ParameterView, longest: Option<i64>) -> Result<(), Error> {
    let time = |name| p.get(name).and_then(Value::as_i64);
    let (Some(start), Some(end)) = (time("startTime"), time("endTime")) else {
        return Ok(());
    };
    if start < 0 || end < 0 {
        return Err(Error::Validation("time range"));
    }
    let microseconds = start >= FIRST_IN_MICROSECONDS;
    if microseconds != (end >= FIRST_IN_MICROSECONDS) {
        return Ok(());
    }
    if end < start {
        return Err(Error::Validation("time range"));
    }
    if let Some(longest) = longest {
        Interval::AtMost(longest * if microseconds { 1_000 } else { 1 }).check(p)?;
    }
    Ok(())
}

/// The ids that a history read does not take beside `startTime` or `endTime`. The REST page of
/// `allOrderList` and the WebSocket API pages of `myTrades` and `tradesAggregate` say so. The
/// REST page of `myTrades` and both pages of `myAllocations` list every supported combination,
/// and none has an id and a time. The REST page of `aggTrades` says nothing, and the WebSocket
/// API pages of `allOrders` and `allOrderLists` say that the id is ignored, so those reads are
/// left to the venue:
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account#all-order-list>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/account#all-order-lists>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/account#my-trades>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account#my-trades>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/account#my-allocations>
/// <https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/ws-api/market#trades-aggregate>
fn ids_without_times(op: &str) -> &'static [&'static str] {
    match op {
        "allOrderList" | "tradesAggregate" => &["fromId"],
        "myTrades" => &["fromId", "orderId"],
        "myAllocations" => &["fromAllocationId", "orderId"],
        _ => &[],
    }
}
