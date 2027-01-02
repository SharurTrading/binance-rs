// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which selections a Spot read takes. The rules hold on both transports unless an operation
//! has its own name on each. `docs/spot-coinm-coverage.md#spot-parameter-selection` lists them
//! with their pages.

use crate::{
    Error,
    core::{
        ParameterView,
        interval::id_excludes_times,
        selection::{at_least_one, at_most_one},
    },
};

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
