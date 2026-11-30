// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the Spot error-code page documents as refusals of a request.

/// Codes the Spot error-code page documents as refusals, pinned in
/// `schema/spot-error-codes.json`. The order follows the page's except that
/// `-2022` and `-2038` close the list; the page names `-2038` only in the
/// heading of its matching-engine error section, which documents it beside
/// `-2010` and `-2011`. Every other documented code states an unknown execution or
/// no disposition, belongs to the FIX session or SBE encoding layer, or is a
/// documented partial; a code the page does not document is unknown as well.
pub(crate) const DEFINITIVE: [i64; 67] = [
    -1002, -1013, -1014, -1015, -1016, -1018, -1020, -1021, -1022, -1100, -1101, -1102, -1103,
    -1104, -1105, -1106, -1108, -1111, -1112, -1114, -1115, -1116, -1117, -1118, -1119, -1120,
    -1121, -1122, -1125, -1127, -1128, -1130, -1134, -1135, -1139, -1145, -1151, -1158, -1160,
    -1165, -1166, -1168, -1194, -1196, -1197, -1198, -1199, -1210, -1211, -1220, -1222, -1223,
    -1224, -1225, -2010, -2011, -2013, -2014, -2015, -2016, -2035, -2036, -2039, -2042, -2043,
    -2022, -2038,
];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/spot-error-codes.json");

    #[test]
    fn definitive_codes_equal_the_codes_the_pinned_page_documents_as_refusals() {
        let page: serde_json::Value = serde_json::from_str(PAGE).unwrap();
        let mut documented: Vec<i64> = serde_json::from_value(page["definitive"].clone()).unwrap();
        let mut shipped = DEFINITIVE.to_vec();
        documented.sort_unstable();
        shipped.sort_unstable();
        assert_eq!(shipped, documented);
    }
}
