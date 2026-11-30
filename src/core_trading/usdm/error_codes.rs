// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! The venue codes the USDⓈ-M Futures error-code page documents as refusals of a request.

/// Codes the USDⓈ-M error-code page documents as refusals, in the page's order and
/// pinned in `schema/usdm-error-codes.json`. Every other code that page documents
/// states an unknown execution or no disposition, and a code it does not document is
/// unknown as well.
pub(crate) const DEFINITIVE: [i64; 196] = [
    -1002, -1004, -1005, -1011, -1013, -1014, -1015, -1016, -1020, -1021, -1022, -1023, -1100,
    -1101, -1102, -1103, -1104, -1105, -1106, -1108, -1109, -1110, -1111, -1112, -1113, -1114,
    -1115, -1116, -1117, -1118, -1119, -1120, -1121, -1122, -1125, -1126, -1127, -1128, -1130,
    -1136, -2010, -2011, -2013, -2014, -2015, -2016, -2017, -2018, -2019, -2020, -2021, -2022,
    -2023, -2024, -2025, -2026, -2027, -2028, -4000, -4001, -4002, -4003, -4004, -4005, -4006,
    -4007, -4008, -4009, -4010, -4011, -4012, -4013, -4014, -4015, -4016, -4017, -4018, -4019,
    -4020, -4021, -4022, -4023, -4024, -4025, -4026, -4027, -4028, -4029, -4030, -4031, -4032,
    -4033, -4044, -4045, -4046, -4047, -4048, -4049, -4050, -4051, -4052, -4053, -4054, -4055,
    -4056, -4057, -4058, -4059, -4060, -4061, -4062, -4063, -4064, -4065, -4066, -4067, -4068,
    -4069, -4070, -4071, -4072, -4073, -4074, -4075, -4076, -4077, -4079, -4080, -4081, -4082,
    -4084, -4085, -4086, -4087, -4088, -4104, -4105, -4106, -4107, -4109, -4114, -4115, -4116,
    -4117, -4118, -4120, -4131, -4135, -4137, -4138, -4139, -4140, -4141, -4142, -4144, -4161,
    -4164, -4165, -4167, -4168, -4169, -4170, -4171, -4172, -4183, -4184, -4189, -4192, -4202,
    -4203, -4205, -4206, -4208, -4209, -4210, -4211, -4400, -4401, -4402, -4403, -4425, -5021,
    -5022, -5024, -5025, -5026, -5027, -5028, -5029, -5037, -5038, -5039, -5040, -5041, -5043,
    -5047,
];

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../schema/usdm-error-codes.json");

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
