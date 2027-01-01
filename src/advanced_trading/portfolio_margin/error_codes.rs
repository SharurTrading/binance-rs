// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the Portfolio Margin error-code page documents as refusals of a request.

/// Codes the Portfolio Margin error-code page documents as refusals, in the page's order and
/// pinned in `schema/portfolio-margin-error-codes.json`. Every other code that page documents
/// leaves the outcome open, and a code it does not document is unknown as well. The documented
/// HTTP 503 failures, `-1008` among them, are settled apart from this list.
pub(crate) const DEFINITIVE: [i64; 175] = [
    -1002, -1004, -1005, -1011, -1013, -1014, -1015, -1016, -1020, -1021, -1022, -1023, -1100,
    -1101, -1102, -1103, -1104, -1105, -1106, -1108, -1109, -1110, -1111, -1112, -1113, -1114,
    -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1125, -1127, -1128, -1130, -1136, -2010,
    -2011, -2013, -2014, -2015, -2016, -2018, -2019, -2020, -2021, -2022, -2023, -2024, -2025,
    -2026, -2027, -2028, -4000, -4001, -4002, -4003, -4004, -4005, -4006, -4007, -4008, -4009,
    -4010, -4011, -4012, -4013, -4014, -4015, -4016, -4017, -4018, -4019, -4020, -4021, -4022,
    -4023, -4024, -4025, -4026, -4027, -4028, -4029, -4030, -4031, -4032, -4033, -4044, -4045,
    -4046, -4047, -4048, -4049, -4050, -4051, -4052, -4053, -4054, -4055, -4056, -4057, -4058,
    -4059, -4060, -4061, -4062, -4063, -4064, -4065, -4066, -4067, -4068, -4069, -4070, -4071,
    -4072, -4073, -4074, -4075, -4076, -4077, -4079, -4080, -4081, -4082, -4084, -4085, -4086,
    -4087, -4088, -4104, -4114, -4115, -4118, -4131, -4135, -4137, -4138, -4139, -4140, -4141,
    -4142, -4144, -4161, -4164, -4165, -4183, -4184, -4220, -4405, -4407, -4415, -4517, -4518,
    -4519, -5021, -5022, -5028, 51006, 51013, 51014, 51017, 51018, 51022, 51026, 51038, 51061,
    51068, 51113, 51122, 51169, 51238, 331_020,
];

/// The codes of [`DEFINITIVE`] that refuse a repayment. They refuse the request only when
/// the request is itself a repayment: an order can repay after it is cancelled or after it
/// executes, so on a cancel or an order such a code can describe the repayment alone.
pub(crate) const REPAYMENT: [i64; 2] = [51017, 51018];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/portfolio-margin-error-codes.json");

    fn codes(value: &serde_json::Value) -> Vec<i64> {
        serde_json::from_value(value.clone()).unwrap()
    }

    #[test]
    fn definitive_codes_equal_the_codes_the_pinned_page_documents_as_refusals() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        assert_eq!(DEFINITIVE.to_vec(), codes(&page["definitive"]));
    }

    #[test]
    fn repayment_codes_equal_the_pinned_ones_and_are_documented_refusals() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        assert_eq!(REPAYMENT.to_vec(), codes(&page["repayment"]["codes"]));
        assert!(REPAYMENT.iter().all(|code| DEFINITIVE.contains(code)));
    }
}
