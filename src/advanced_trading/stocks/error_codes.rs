// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the Stocks error-code page documents as refusals of a request.

/// Codes the Stocks error-code page documents as refusals, in the page's order and
/// pinned in `schema/stocks-error-codes.json`. Every other code that page documents
/// leaves the outcome open, and a code it does not document is unknown as well.
pub(crate) const DEFINITIVE: [i64; 169] = [
    -1002, -1014, -1015, -1016, -1020, -1021, -1022, -1100, -1101, -1102, -1103, -1104, -1105,
    -1106, -1111, -1112, -1114, -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1125, -1127,
    -1128, -1130, -1131, -1134, -1145, -1151, -2010, -2011, -2013, -2014, -2015, -2016, -3001,
    -3002, -3003, -3004, -3005, -3006, -3008, -3009, -3010, -3011, -3012, -3013, -3014, -3015,
    -3016, -3017, -3018, -3019, -3020, -3021, -3022, -3023, -3024, -3025, -3026, -3027, -3028,
    -3036, -3038, -3041, -3043, -3999, -4001, -4002, -4003, -4004, -4006, -4007, -4008, -4011,
    -4012, -4013, -4014, -4015, -4016, -4017, -4018, -4019, -4021, -4022, -4023, -4024, -4025,
    -4026, -4028, -4029, -4033, -4034, -4035, -4036, -4039, -4042, -4043, -4044, -4046, -4047,
    -4106, -5001, -5002, -5003, -5004, -5005, -5006, -5007, -5008, -5009, -5011, -5021, -26004,
    486_105, 486_201, 486_203, 486_207, 486_208, 486_209, 486_213, 486_215, 486_216, 486_217,
    486_218, 486_401, 486_402, 486_403, 486_405, 486_407, 486_408, 486_409, 486_410, 486_412,
    486_413, 486_414, 486_416, 486_417, 486_418, 486_419, 486_420, 486_421, 486_422, 486_423,
    486_424, 486_426, 486_427, 486_428, 486_431, 486_432, 486_433, 486_434, 486_435, 486_436,
    486_437, 486_438, 486_439, 486_440, 486_441, 486_442, 486_443, 486_444, 486_445, 486_449,
    486_702, 486_717,
];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/stocks-error-codes.json");

    #[test]
    fn definitive_codes_equal_the_codes_the_pinned_page_documents_as_refusals() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let documented: Vec<i64> = serde_json::from_value(page["definitive"].clone()).unwrap();
        assert_eq!(DEFINITIVE.to_vec(), documented);
    }
}
