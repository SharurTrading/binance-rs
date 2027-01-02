// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which fields the type of a FIX order rules out.
//! docs/spot-coinm-coverage.md#spot-order-types lists the pages behind each rule.

use super::{
    Fields,
    request::{code, limit_maker, triggered},
};
use crate::{Error, core_trading::spot::order_fields::MARKET_ICEBERG};

// The FIX page refers to its "Supported Order Types" for the combinations of fields an order
// can have. `ExecInst (18)` `6` is there only as part of a LIMIT_MAKER, and the trigger fields
// only with the stop types. Nothing says what the venue does with them elsewhere: an order
// whose instruction or trigger it ignored would trade at once.
// https://developers.binance.com/en/docs/products/spot/fix-api
pub(super) fn validate(fields: &Fields) -> Result<(), Error> {
    let kind = code(fields, "OrdType");
    if matches!(kind, Some("1" | "2")) && triggered(fields) {
        return Err(Error::Validation("FIX trigger needs a stop order type"));
    }
    if code(fields, "ExecInst") == Some("6") && !limit_maker(fields) {
        return Err(Error::Validation(
            "FIX ExecInst 6 needs a limit order without a trigger",
        ));
    }
    let at_market = matches!(kind, Some("1" | "3"));
    if at_market && fields.get("Price").is_some() {
        return Err(Error::Validation(
            "FIX market and stop orders have no price",
        ));
    }
    if fields.get("MaxFloor").is_none() {
        return Ok(());
    }
    // The FIX page leaves the type open for `MaxFloor (111)`. The order page names the limit
    // types: docs/spot-coinm-coverage.md#where-the-pages-leave-the-iceberg-type-open
    if at_market {
        return Err(Error::Validation(MARKET_ICEBERG));
    }
    // Error -1160 asks GTC of an iceberg. Only a LIMIT_MAKER is that without
    // `TimeInForce (59)`. docs/spot-coinm-coverage.md#spot-iceberg-orders compares the pages:
    // https://developers.binance.com/en/docs/products/spot/errors
    let gtc = match code(fields, "TimeInForce") {
        Some(time_in_force) => time_in_force == "1",
        None => limit_maker(fields),
    };
    if gtc {
        Ok(())
    } else {
        Err(Error::Validation("FIX iceberg requires GTC"))
    }
}
