// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! What the venue documents about the orders of a FIX `NewOrderList` and how they fit
//! together, in "Supported Order List Types":
//! <https://developers.binance.com/en/docs/products/spot/fix-api>.

use super::{
    Fields, Value,
    request::{code, limit_maker, order, order_terms, require, triggered},
};
use crate::{
    Error,
    core_trading::spot::order_lists::{PairLeg, Side, check_opo_sides, check_pair},
};

pub(super) fn validate(list: &Fields) -> Result<(), Error> {
    require(list, &["NoOrders"])?;
    let Some(Value::Group(orders)) = list.get("NoOrders") else {
        return Err(Error::Validation("FIX list orders"));
    };
    let opo = matches!(list.get("OPO"), Some(Value::Boolean(true)));
    match (code(list, "ContingencyType"), orders.as_slice()) {
        (Some("1"), [_, _]) if opo => {
            return Err(Error::Validation("a FIX OPO list has ContingencyType 2"));
        }
        (Some("1"), [below, above]) => {
            order(below)?;
            order(above)?;
            validate_pair(below, above)?;
        }
        (Some("2"), [working, pending @ ..]) if matches!(pending.len(), 1 | 2) => {
            validate_working(working)?;
            for pending in pending {
                if opo {
                    check_opo_sides(side(working)?, side(pending)?)?;
                    validate_opo_pending(pending)?;
                } else {
                    order(pending)?;
                }
            }
            if let [below, above] = pending {
                validate_pair(below, above)?;
            }
        }
        _ => return Err(Error::Validation("documented FIX list size")),
    }
    validate_triggers(orders)
}

fn validate_working(working: &Fields) -> Result<(), Error> {
    order(working)?;
    match code(working, "OrdType") {
        Some("2") => Ok(()),
        Some("P") if !triggered(working) => Ok(()),
        _ => Err(Error::Validation(
            "the working order of a FIX list is LIMIT or LIMIT_MAKER",
        )),
    }
}

// The venue takes the quantity of these orders from the fill of the working order:
// https://developers.binance.com/en/docs/products/spot/faqs/opo
fn validate_opo_pending(pending: &Fields) -> Result<(), Error> {
    if pending.get("OrderQty").is_some() || pending.get("CashOrderQty").is_some() {
        return Err(Error::Validation(
            "the pending orders of a FIX OPO list state no quantity",
        ));
    }
    order_terms(pending)
}

fn validate_pair(below: &Fields, above: &Fields) -> Result<(), Error> {
    let pair_side = side(below)?;
    if side(above)? != pair_side {
        return Err(Error::Validation(
            "the orders of a FIX pair are on the same side",
        ));
    }
    check_pair(
        pair_side,
        pair_leg(pair_side, above)?,
        pair_leg(pair_side, below)?,
    )
}

fn side(order: &Fields) -> Result<Side, Error> {
    match code(order, "Side") {
        Some("1") => Ok(Side::Buy),
        Some("2") => Ok(Side::Sell),
        _ => Err(Error::Validation("FIX order side")),
    }
}

// "Supported Order Types" on the same page tells a stop-loss from a take-profit by the
// direction of its trigger. Only take-profits appear there without a direction, which they
// may leave out when they trail without a trigger price.
fn pair_leg(pair_side: Side, order: &Fields) -> Result<PairLeg, Error> {
    match code(order, "OrdType") {
        Some("3" | "4") => (),
        Some("P") if triggered(order) => (),
        _ if limit_maker(order) => return Ok(PairLeg::Profit),
        _ => {
            return Err(Error::Validation(
                "a FIX pair takes LIMIT_MAKER, stop-loss and take-profit orders",
            ));
        }
    }
    match (pair_side, code(order, "TriggerPriceDirection")) {
        (Side::Buy, Some("U")) | (Side::Sell, Some("D")) => Ok(PairLeg::StopLoss),
        (Side::Buy, Some("D")) | (Side::Sell, Some("U")) | (_, None) => Ok(PairLeg::Profit),
        (_, Some(_)) => Err(Error::Validation("FIX trigger direction")),
    }
}

fn validate_triggers(orders: &[Fields]) -> Result<(), Error> {
    for (index, order) in orders.iter().enumerate() {
        if let Some(Value::Group(triggers)) = order.get("NoListTriggeringInstructions") {
            for trigger in triggers {
                let Some(Value::Integer(other)) = trigger.get("ListTriggerTriggerIndex") else {
                    return Err(Error::Validation("FIX list trigger index"));
                };
                let other = usize::try_from(*other)
                    .map_err(|_| Error::Validation("FIX list trigger index"))?;
                if other >= orders.len() || other == index {
                    return Err(Error::Validation("FIX list trigger references another leg"));
                }
            }
        }
    }
    Ok(())
}
