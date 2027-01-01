// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Refusal classification shared by the linear and the inverse Futures products.

use crate::core::error::refusal_status;
use serde_json::Value;

/// Whether a venue answer is a documented refusal of the request on a Futures product
/// whose error-code page documents `codes` as refusals.
///
/// Below HTTP 500, except `408`, the answer's code decides: a documented refusal is
/// definitive, and any other code leaves the outcome unknown. A `408` leaves it unknown
/// whatever the code. A `503` carrying a message the general-info page documents as a
/// failed operation is definitive as well.
pub(crate) fn definitive(status: u16, value: &Value, codes: &[i64]) -> bool {
    (refusal_status(status)
        && value
            .get("code")
            .and_then(Value::as_i64)
            .is_some_and(|code| codes.contains(&code)))
        || documented_503_failure(status, value)
}

fn documented_503_failure(status: u16, value: &Value) -> bool {
    // Pinned in schema/futures-general-info.json against the documented 503 variants
    // of both Futures general-info pages: each message below is documented as a
    // failed operation. The sibling "Unknown error, please check your request or try
    // again later." and the 5XX "Request occur unknown error." are documented
    // execution-unknown and must never match here.
    status == 503
        && matches!(
            value
                .get("msg")
                .or_else(|| value.get("message"))
                .and_then(Value::as_str),
            Some(
                "Service Unavailable."
                    | "Internal error; unable to process your request. Please try again."
                    | "Request throttled by system-level protection. Reduce-only/close-position orders are exempt. Please try again."
            )
        )
}

/// Codes both Futures error-code pages document as refusals of a request, in the
/// USDⓈ-M page's order.
pub(crate) const BATCH_DEFINITIVE: [i64; 125] = [
    -1002, -1004, -1005, -1011, -1013, -1014, -1015, -1016, -1020, -1021, -1022, -1023, -1100,
    -1101, -1102, -1103, -1104, -1105, -1106, -1108, -1109, -1110, -1111, -1112, -1113, -1114,
    -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1125, -1127, -1128, -1130, -1136, -2010,
    -2011, -2013, -2014, -2015, -2016, -2018, -2019, -2020, -2021, -2022, -2023, -2024, -2025,
    -2026, -2027, -2028, -4000, -4001, -4002, -4003, -4004, -4005, -4006, -4007, -4008, -4009,
    -4010, -4011, -4012, -4013, -4014, -4015, -4016, -4017, -4018, -4019, -4020, -4021, -4022,
    -4023, -4024, -4025, -4026, -4027, -4028, -4029, -4030, -4031, -4032, -4033, -4044, -4045,
    -4046, -4047, -4048, -4049, -4050, -4051, -4052, -4053, -4054, -4055, -4056, -4057, -4058,
    -4059, -4060, -4061, -4062, -4067, -4068, -4082, -4084, -4086, -4087, -4088, -4104, -4120,
    -4135, -4137, -4138, -4139, -4142, -4189, -4192, -4202,
];

/// Whether a failed batch member's code is a refusal. A member's failure carries no
/// product, so a code one page documents alone, and any other code, leave the
/// member's outcome unknown.
pub(crate) fn batch_member_refused(code: i64) -> bool {
    BATCH_DEFINITIVE.contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USDM_PAGE: &str = include_str!("../../../schema/usdm-error-codes.json");
    const COINM_PAGE: &str = include_str!("../../../schema/coinm-error-codes.json");

    fn definitive_codes(page: &str) -> Vec<i64> {
        let page: Value = serde_json::from_str(page).unwrap();
        serde_json::from_value(page["definitive"].clone()).unwrap()
    }

    #[test]
    fn batch_codes_are_the_refusals_both_futures_pages_document() {
        let usdm = definitive_codes(USDM_PAGE);
        let coinm = definitive_codes(COINM_PAGE);
        let both: Vec<i64> = usdm
            .iter()
            .filter(|code| coinm.contains(code))
            .copied()
            .collect();
        assert_eq!(BATCH_DEFINITIVE, both.as_slice());
    }
}
