// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

use super::Error;
use serde::{Serialize, Serializer};
use std::fmt::Display;

/// Typed identities that one documented parameter takes as a single comma-separated value.
#[derive(Clone, Debug)]
pub(crate) struct CommaSeparated<T>(Vec<T>);
impl<T: Display> CommaSeparated<T> {
    /// Refuse what the joined text could not state: no member at all, or a member that the
    /// venue would read as two.
    pub(crate) fn validate(&self) -> Result<(), Error> {
        if self.0.is_empty() {
            return Err(Error::Validation("empty comma-separated parameter"));
        }
        if self.0.iter().any(|member| member.to_string().contains(',')) {
            return Err(Error::Validation(
                "comma inside a comma-separated parameter member",
            ));
        }
        Ok(())
    }
}
impl<T> From<Vec<T>> for CommaSeparated<T> {
    fn from(members: Vec<T>) -> Self {
        Self(members)
    }
}
impl<T: Display> Serialize for CommaSeparated<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let members: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        s.serialize_str(&members.join(","))
    }
}
