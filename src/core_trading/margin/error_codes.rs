// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the official Margin pages document as refusals of a request.

/// Codes the Margin error-code page documents as refusals, in the page's order and
/// pinned in `schema/margin-error-codes.json`. Every other code that page documents
/// leaves the outcome open, and a code it does not document is unknown as well, unless it is
/// one of [`DOCUMENTED_ELSEWHERE`].
pub(crate) const DEFINITIVE: [i64; 200] = [
    -1002, -1014, -1015, -1016, -1020, -1021, -1022, -1100, -1101, -1102, -1103, -1104, -1105,
    -1106, -1109, -1110, -1111, -1112, -1114, -1115, -1116, -1117, -1118, -1119, -1120, -1121,
    -1122, -1123, -1124, -1125, -1127, -1128, -1130, -1131, -1134, -1145, -1151, -2010, -2011,
    -2013, -2014, -2015, -2016, -2017, -2018, -3001, -3002, -3003, -3004, -3005, -3006, -3008,
    -3009, -3010, -3011, -3012, -3013, -3014, -3015, -3016, -3017, -3018, -3019, -3020, -3021,
    -3022, -3023, -3024, -3025, -3026, -3027, -3028, -3036, -3038, -3041, -3043, -3045, -3064,
    -3111, -3113, -3114, -3999, -4001, -4002, -4003, -4004, -4006, -4007, -4008, -4011, -4012,
    -4013, -4014, -4015, -4016, -4017, -4018, -4019, -4021, -4022, -4023, -4024, -4025, -4026,
    -4028, -4029, -4033, -4034, -4035, -4036, -4039, -4042, -4043, -4044, -4046, -4047, -5001,
    -5002, -5003, -5004, -5005, -5006, -5007, -5008, -5009, -5011, -5021, -6001, -6003, -6004,
    -6005, -6006, -6007, -6008, -6011, -6012, -6014, -6015, -6016, -6017, -6018, -6020, -7001,
    -7002, -20121, -20124, -20130, -20132, -20194, -20195, -20196, -20198, -20204, -10002, -10007,
    -10008, -10009, -10010, -10011, -10012, -10013, -10017, -10018, -10020, -10021, -10022, -10024,
    -10026, -10028, -10029, -10030, -10031, -10034, -10039, -10040, -10041, -10042, -10043, -10044,
    -10045, -10046, -10047, -13000, -13001, -13002, -13003, -13004, -13005, -13006, -13007, -18002,
    -18003, -18006, -18007, -21001, -21002, -21004, -21005, -21007, -2022,
];

/// The codes of [`DEFINITIVE`] that refuse a repayment. They refuse the request only when
/// the request is itself a repayment: an order can repay after it is cancelled or after it
/// executes, so on a cancel or an order such a code can describe the repayment alone.
pub(crate) const REPAYMENT: [i64; 15] = [
    -3010, -3015, -3016, -3024, -3036, -3041, -10012, -10017, -10018, -10034, -10039, -10040,
    -10045, -21005, -21007,
];

/// Refusals other official Margin pages document and the error-code page leaves out.
/// `schema/margin-error-codes.json` names the page of each under `documented_elsewhere`.
pub(crate) const DOCUMENTED_ELSEWHERE: [i64; 4] = [-1209, -3086, -3116, -3118];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/margin-error-codes.json");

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

    #[test]
    fn refusals_documented_elsewhere_equal_the_pinned_ones_and_are_not_on_the_page() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let pinned: Vec<i64> = page["documented_elsewhere"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["code"].as_i64().unwrap())
            .collect();
        assert_eq!(DOCUMENTED_ELSEWHERE.to_vec(), pinned);
        assert!(
            DOCUMENTED_ELSEWHERE
                .iter()
                .all(|code| !DEFINITIVE.contains(code))
        );
    }
}
