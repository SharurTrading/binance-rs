// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the COIN-M Futures error-code page documents as refusals of a request.

/// Codes the COIN-M error-code page documents as refusals, in the page's order and
/// pinned in `schema/coinm-error-codes.json`. Every other code that page documents
/// states an unknown execution or no disposition, and a code it does not document is
/// unknown as well, unless it is one of [`OBSERVED`].
pub(crate) const DEFINITIVE: [i64; 147] = [
    -1002, -1004, -1005, -1011, -1013, -1014, -1015, -1016, -1020, -1021, -1022, -1023, -1100,
    -1101, -1102, -1103, -1104, -1105, -1106, -1108, -1109, -1110, -1111, -1112, -1113, -1114,
    -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1125, -1127, -1128, -1130, -1136, -2010,
    -2011, -2013, -2014, -2015, -2016, -2018, -2019, -2020, -2021, -2022, -2023, -2024, -2025,
    -2026, -2027, -2028, -4000, -4001, -4002, -4003, -4004, -4005, -4006, -4007, -4008, -4009,
    -4010, -4011, -4012, -4013, -4014, -4015, -4016, -4017, -4018, -4019, -4020, -4021, -4022,
    -4023, -4024, -4025, -4026, -4027, -4028, -4029, -4030, -4031, -4032, -4033, -4044, -4045,
    -4046, -4047, -4048, -4049, -4050, -4051, -4052, -4053, -4054, -4055, -4056, -4057, -4058,
    -4059, -4060, -4061, -4062, -4067, -4068, -4082, -4084, -4086, -4087, -4088, -4089, -4090,
    -4104, -4110, -4111, -4112, -4113, -4120, -4135, -4137, -4138, -4139, -4142, -4150, -4151,
    -4152, -4154, -4155, -4178, -4192, -4194, -4195, -4196, -4197, -4198, -4199, -4200, -4201,
    -4202, -4220, -4188, -4189,
];

/// Refusals the error-code page leaves out, each stated in the venue's own words and pinned
/// in `schema/coinm-error-codes.json` under `observed`.
///
/// `-5022`: "Due to the order could not be executed as maker, the Post Only order will be
/// rejected. The order will not be recorded in the order history", the answer COIN-M Demo
/// gave a post-only order on 2026-12-24. The USDⓈ-M page documents the same code.
pub(crate) const OBSERVED: [i64; 1] = [-5022];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/coinm-error-codes.json");

    #[test]
    fn definitive_codes_equal_the_codes_the_pinned_page_documents_as_refusals() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let mut documented: Vec<i64> = serde_json::from_value(page["definitive"].clone()).unwrap();
        let mut shipped = DEFINITIVE.to_vec();
        documented.sort_unstable();
        shipped.sort_unstable();
        assert_eq!(shipped, documented);
    }

    #[test]
    fn observed_refusals_equal_the_pinned_ones_and_are_not_on_the_page() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let pinned: Vec<i64> = page["observed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["code"].as_i64().unwrap())
            .collect();
        assert_eq!(OBSERVED.to_vec(), pinned);
        assert!(OBSERVED.iter().all(|code| !DEFINITIVE.contains(code)));
    }
}
