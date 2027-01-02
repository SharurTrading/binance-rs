// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes one SAPI error-code page documents as refusals of a request.
//!
//! Binance serves that page byte for byte the same for Wallet, Convert, Sub Account, Algo,
//! Alpha and Copy Trading. Each product pins its own copy in `schema/*-error-codes.json`.
//! A product whose page changes needs a list of its own.

/// Codes the page documents as refusals, in the page's order. Every other code it documents
/// leaves the outcome open. A code it does not document is unknown as well, unless the
/// product pins it from another of its official pages, as Wallet does.
pub(crate) const DEFINITIVE: [i64; 190] = [
    -1002, -1014, -1015, -1016, -1020, -1021, -1022, -1100, -1101, -1102, -1103, -1104, -1105,
    -1106, -1111, -1112, -1114, -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1125, -1127,
    -1128, -1130, -1131, -1134, -1145, -1151, -2010, -2011, -2013, -2014, -2015, -2016, -3001,
    -3002, -3003, -3004, -3005, -3006, -3008, -3009, -3010, -3011, -3012, -3013, -3014, -3015,
    -3016, -3017, -3018, -3019, -3020, -3021, -3022, -3023, -3024, -3025, -3026, -3027, -3028,
    -3036, -3038, -3041, -3043, -3999, -4001, -4002, -4003, -4004, -4006, -4007, -4008, -4011,
    -4012, -4013, -4014, -4015, -4016, -4017, -4018, -4019, -4021, -4022, -4023, -4024, -4025,
    -4026, -4028, -4029, -4033, -4034, -4035, -4036, -4039, -4042, -4043, -4044, -4046, -4047,
    -4106, -4107, -5001, -5002, -5003, -5004, -5005, -5006, -5007, -5008, -5009, -5011, -5021,
    -6001, -6003, -6004, -6005, -6006, -6007, -6008, -6011, -6012, -6014, -6015, -6016, -6017,
    -6018, -6020, -7001, -7002, -20121, -20124, -20130, -20132, -20194, -20195, -20196, -20198,
    -20204, -10002, -10007, -10008, -10009, -10010, -10011, -10012, -10013, -10017, -10018, -10020,
    -10021, -10022, -10024, -10026, -10028, -10029, -10030, -10031, -10034, -10039, -10040, -10041,
    -10042, -10043, -10044, -10045, -10046, -10047, -13000, -13001, -13002, -13003, -13004, -13005,
    -13006, -13007, -18002, -18003, -18006, -18007, -21001, -21002, -21004, -21005, -21007, -2022,
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn definitive_codes_equal_the_refusals_every_product_pins_from_the_shared_page() {
        let pages: [Value; 6] = [
            include_str!("../../schema/wallet-error-codes.json"),
            include_str!("../../schema/convert-error-codes.json"),
            include_str!("../../schema/sub-account-error-codes.json"),
            include_str!("../../schema/algo-error-codes.json"),
            include_str!("../../schema/alpha-error-codes.json"),
            include_str!("../../schema/copy-trading-error-codes.json"),
        ]
        .map(|page| serde_json::from_str(page).unwrap());
        for page in &pages {
            let source = &page["source"];
            let documented: Vec<i64> = serde_json::from_value(page["definitive"].clone()).unwrap();
            assert_eq!(DEFINITIVE.to_vec(), documented, "{source}");
            assert_eq!(page["sha256"], pages[0]["sha256"], "{source}");
        }
    }
}
