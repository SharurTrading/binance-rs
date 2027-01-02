// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

// Spot endpoint weights: the pinned catalog and what a successful order request costs.
use crate::{
    Error,
    core::{Cost, Operation},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) fn cost(op: Operation, p: &BTreeMap<String, Value>) -> Result<Cost, Error> {
    let count = if p.contains_key("symbol") {
        1
    } else {
        p.get("symbols")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    let count = u64::try_from(count).map_err(|_| Error::Validation("symbol count"))?;
    let weight = match op.name {
        // REST and the WebSocket API share this table, last changed on 2026-11-24:
        // https://developers.binance.com/en/docs/products/spot/rest-api#order-book
        // https://developers.binance.com/en/docs/products/spot/web-socket-api#order-book
        // On 2027-01-01 the venue's REST counter, and on 2027-01-02 that of both, rose by 250,
        // not 500, per request in the last band; see "Spot changelog 2026-11-24" in
        // docs/spot-coinm-coverage.md.
        "depth" => match p.get("limit").and_then(Value::as_u64).unwrap_or(100) {
            1..=100 => 5,
            101..=500 => 25,
            501..=1000 => 50,
            1001..=5000 => 250,
            5001..=7500 => 500,
            // The table ends here, so a larger request has no documented weight.
            _ => return Err(Error::Validation("Spot depth limit")),
        },
        "getOpenOrders" | "openOrdersStatus" => {
            if count == 1 {
                6
            } else {
                80
            }
        }
        "ticker24hr" => match count {
            1..=20 => 2,
            21..=100 => 40,
            _ => 80,
        },
        "tickerPrice" | "tickerBookTicker" | "tickerBook" => {
            if p.contains_key("symbol") {
                2
            } else {
                4
            }
        }
        "ticker" | "tickerTradingDay" => count
            .checked_mul(4)
            .ok_or(Error::Validation("symbol weight"))?
            .min(200),
        "executionRules" => {
            if count == 0 {
                40
            } else {
                count
                    .checked_mul(2)
                    .ok_or(Error::Validation("symbol weight"))?
                    .min(40)
            }
        }
        "myTrades" => {
            if p.contains_key("orderId") {
                5
            } else {
                20
            }
        }
        "orderTest" | "sorOrderTest" => {
            if p.get("computeCommissionRates").and_then(Value::as_bool) == Some(true) {
                20
            } else {
                1
            }
        }
        "myPreventedMatches" => {
            if p.contains_key("orderId") {
                20
            } else {
                2
            }
        }
        _ => op.weight,
    };
    let rest = op.path.starts_with("/api/");
    let orders = match op.name {
        "newOrder" | "orderPlace" | "sorOrder" | "sorOrderPlace" | "orderCancelReplace" => 1,
        "orderListOco" | "orderOco" | "orderListPlace" | "orderListPlaceOco" | "orderListOto"
        | "orderListOpo" | "orderListPlaceOto" | "orderListPlaceOpo" => 2,
        "orderListOtoco" | "orderListOpoco" | "orderListPlaceOtoco" | "orderListPlaceOpoco" => 3,
        _ => 0,
    };
    Ok(Cost {
        exit: crate::core::rate::reserve::ExitEligibility::from_flag(matches!(
            op.name,
            "deleteOrder"
                | "deleteOpenOrders"
                | "deleteOrderList"
                | "orderCancel"
                | "openOrdersCancelAll"
                | "orderListCancel"
        )),
        weight: if rest { weight } else { 0 },
        ws_weight: if rest { 0 } else { weight },
        raw_requests: u64::from(rest),
        orders10: orders,
        orders_day: orders,
        // "CANCEL_ONLY will always cancel the order":
        // https://developers.binance.com/en/docs/products/spot/rest-api#cancel-an-existing-order-and-send-a-new-order-trade
        cancels_past_order_limit: op.name == "orderCancelReplace"
            && p.get("orderRateLimitExceededMode").and_then(Value::as_str) == Some("CANCEL_ONLY"),
        ..Default::default()
    })
}

/// Binance charges nothing for a successful order request, and the documented weight for a
/// failed one: <https://developers.binance.com/en/docs/products/spot/CHANGELOG#2026-03-27>.
pub(crate) fn free(_charged: u64, _result: &Value) -> u64 {
    0
}

/// A successful amendment is free only when it makes its order expire:
/// <https://developers.binance.com/en/docs/products/spot/CHANGELOG#2026-04-02>.
///
/// `EXHAUSTED` is the one expiry reason documented for that:
/// <https://developers.binance.com/en/docs/products/spot/enums#expiry-reasons>. An `EXPIRED`
/// status does not say why the order expired, so the charge stays without the reason.
pub(crate) fn free_if_exhausted(charged: u64, result: &Value) -> u64 {
    let reason = result
        .get("amendedOrder")
        .and_then(|order| order.get("expiryReason"));
    if reason.and_then(Value::as_str) == Some("EXHAUSTED") {
        0
    } else {
        charged
    }
}

/// Hands an exchange information reply's `rateLimits` to the client's IP pool.
pub(crate) fn adopt_stated_limits(
    client: &crate::core::HttpClient,
    response: crate::Response<super::rest_models::ExchangeInfoResponse>,
) -> Result<crate::Response<super::rest_models::ExchangeInfoResponse>, Error> {
    let adoption =
        client.adopt_stated_limits(response.data.rate_limits.iter().flatten().map(stated));
    crate::core::http::with_stated_limit_evidence(response, adoption)
}

fn stated(
    item: &super::rest_models::ExchangeInfoResponseRateLimitsItem,
) -> crate::core::StatedLimit<'_> {
    crate::core::StatedLimit {
        kind: item
            .rate_limit_type
            .as_ref()
            .map(super::enums::RateLimitType::as_str),
        interval: item
            .interval
            .as_ref()
            .map(super::enums::RateLimitInterval::as_str),
        interval_num: item.interval_num,
        limit: item.limit,
    }
}

/// Adopt the same counted windows from a WebSocket `exchangeInfo` result as REST.
/// Validates the entire statement before changing either limit.
pub(crate) fn adopt_stated_ws_limits(
    client: &super::WsClient,
    response: crate::Response<super::ws_models::ExchangeInfoResponse>,
) -> Result<crate::Response<super::ws_models::ExchangeInfoResponse>, Error> {
    let adoption = client
        .budgets
        .adopt_stated(response.data.rate_limits.iter().flatten().map(|item| {
            crate::core::StatedLimit {
                kind: item
                    .rate_limit_type
                    .as_ref()
                    .map(super::enums::RateLimitType::as_str),
                interval: item
                    .interval
                    .as_ref()
                    .map(super::enums::RateLimitInterval::as_str),
                interval_num: item.interval_num,
                limit: item.limit,
            }
        }));
    crate::core::http::with_stated_limit_evidence(response, adoption)
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_pure_cancellations_are_eligible_without_placing_orders() {
        use crate::core::Request;
        let empty = std::collections::BTreeMap::new();
        for op in [
            crate::spot::rest_requests::DeleteOrder::OP,
            crate::spot::rest_requests::DeleteOpenOrders::OP,
            crate::spot::rest_requests::DeleteOrderList::OP,
            crate::spot::ws_requests::OrderCancel::OP,
            crate::spot::ws_requests::OpenOrdersCancelAll::OP,
            crate::spot::ws_requests::OrderListCancel::OP,
        ] {
            let cost = super::cost(op, &empty).unwrap();
            assert!(cost.exit.is_eligible(), "{}", op.name);
            assert_eq!(cost.orders10, 0, "{}", op.name);
            assert_eq!(cost.orders60, 0, "{}", op.name);
        }
    }

    #[test]
    fn cancel_replace_and_spot_sells_remain_ordinary() {
        use crate::core::Request;
        let p = std::collections::BTreeMap::from([("side".into(), serde_json::json!("SELL"))]);
        assert!(
            !super::cost(crate::spot::rest_requests::OrderCancelReplace::OP, &p)
                .unwrap()
                .exit
                .is_eligible()
        );
        assert!(
            !super::cost(crate::spot::rest_requests::NewOrder::OP, &p)
                .unwrap()
                .exit
                .is_eligible()
        );
    }
}
