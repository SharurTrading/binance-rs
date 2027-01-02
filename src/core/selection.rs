// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Which of the parameters that select what a request reads may, or must, be sent.

use super::ParameterView;
use crate::Error;

/// Refuse a request without any of `names`, for a page that says one of them must be sent.
pub(crate) fn at_least_one(
    p: &impl ParameterView,
    names: &[&str],
    refusal: &'static str,
) -> Result<(), Error> {
    if names.iter().any(|name| p.contains_key(name)) {
        Ok(())
    } else {
        Err(Error::Validation(refusal))
    }
}

/// Refuse a request with two or more of `names`, for a page that says they exclude each other.
pub(crate) fn at_most_one(
    p: &impl ParameterView,
    names: &[&str],
    refusal: &'static str,
) -> Result<(), Error> {
    if names.iter().filter(|name| p.contains_key(name)).count() > 1 {
        Err(Error::Validation(refusal))
    } else {
        Ok(())
    }
}
