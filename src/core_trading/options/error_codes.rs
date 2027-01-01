// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the Options error-code page documents as refusals of a request.

/// Codes the Options error-code page documents as refusals, in the page's order and
/// pinned in `schema/options-error-codes.json`. Every other code that page documents
/// leaves the outcome open, and a code it does not document is unknown as well.
pub(crate) const DEFINITIVE: [i64; 111] = [
    -1002, -1014, -1015, -1016, -1020, -1021, -1022, -1100, -1101, -1102, -1103, -1104, -1105,
    -1106, -1111, -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1125, -1127, -1128, -1129,
    -1130, -1131, -2010, -2013, -2014, -2015, -2018, -2027, -4001, -4002, -4003, -4004, -4005,
    -4013, -4029, -4030, -4055, -4056, -5001, -5002, -5003, -5004, -5005, -5006, -5007, -5008,
    -5009, -5010, -6001, -6002, -6003, -6004, -6005, -6006, -6008, -6009, -6011, -6012, -6013,
    -6014, -6015, -6016, -6017, -6018, -6019, -6020, -6021, -6022, -6025, -6026, -6027, -6028,
    -6029, -6030, -6031, -6032, -6033, -6034, -6035, -6036, -6038, -6039, -6040, -6042, -6043,
    -6044, -6045, -6046, -6047, -6048, -6049, -6050, -6051, -6052, -6053, -6054, -6055, -6056,
    -6057, -6059, -6060, -6061, -6062, -6063, -6073,
];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/options-error-codes.json");

    #[test]
    fn definitive_codes_equal_the_codes_the_pinned_page_documents_as_refusals() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let documented: Vec<i64> = serde_json::from_value(page["definitive"].clone()).unwrap();
        assert_eq!(DEFINITIVE.to_vec(), documented);
    }
}
