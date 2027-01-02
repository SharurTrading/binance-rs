// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Names what a decoded model keeps without reading it: a field it has no name for, and a
//! value its type refuses. Each is named by its place in the message, such as `.o.rm` or
//! `.a.P[].ma`, where `[]` is any item of a list.

use binance_client::{StatedIdentity, coinm, margin, options, spot, usdm};
use std::collections::BTreeMap;
use usdm::event_payloads::UnknownMessage;

#[path = "unread_models.rs"]
mod models;

/// The place of everything unread in a message that decodes, or why it does not decode.
pub(super) type Checked = Result<Vec<String>, String>;

/// Decode `value` and name what its model leaves unread.
pub(super) fn typed<T: serde::de::DeserializeOwned + Unread>(value: serde_json::Value) -> Checked {
    let decoded: T = serde_json::from_value(value).map_err(|error| error.to_string())?;
    Ok(places(&decoded))
}

/// The place of everything unread in `decoded`.
pub(super) fn places(decoded: &impl Unread) -> Vec<String> {
    let mut found = Vec::new();
    decoded.unread("", &mut found);
    found
}

pub(super) trait Unread {
    /// Add to `found` the place of everything unread in `self`, which is at `place`.
    fn unread(&self, place: &str, found: &mut Vec<String>);
}

/// A whole value that no type reads.
impl Unread for UnknownMessage {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        found.push(place.into());
    }
}

/// The fields of a structure that its model has no name for.
fn fields(extra: &UnknownMessage, place: &str, found: &mut Vec<String>) {
    let names = extra.as_value().as_object().into_iter().flatten();
    found.extend(names.map(|(name, _)| format!("{place}.{name}")));
}

impl<T: Unread> Unread for Option<T> {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        if let Some(value) = self {
            value.unread(place, found);
        }
    }
}

impl<T: Unread> Unread for Box<T> {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        (**self).unread(place, found);
    }
}

impl<T: Unread> Unread for Vec<T> {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        for item in self {
            item.unread(&format!("{place}[]"), found);
        }
    }
}

impl<K: std::fmt::Display, T: Unread> Unread for BTreeMap<K, T> {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        for (name, value) in self {
            value.unread(&format!("{place}.{name}"), found);
        }
    }
}

impl<T> Unread for StatedIdentity<T> {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        if let Self::Unreadable(value) = self {
            value.unread(place, found);
        }
    }
}

impl Unread for margin::UnreadableIsolatedAccount {
    fn unread(&self, place: &str, found: &mut Vec<String>) {
        self.row.unread(place, found);
    }
}

/// A member of a batch: accepted, refused, or kept because neither reads it.
macro_rules! batches {
    ($($product:ident)*) => {$(
        impl<T: Unread> Unread for $product::wire::BatchResult<T> {
            #[allow(unreachable_patterns, reason = "only other crates need the last arm")]
            fn unread(&self, place: &str, found: &mut Vec<String>) {
                match self {
                    Self::Success(value) => value.unread(place, found),
                    Self::Failure(value) => value.unread(place, found),
                    Self::Unknown(value) => value.unread(place, found),
                    _ => found.push(place.into()),
                }
            }
        }
    )*};
}
batches! { options spot usdm }

/// A candlestick. The only columns it keeps as sent are those the documentation says to ignore.
macro_rules! candlesticks {
    ($($row:ty)*) => {$(
        impl Unread for $row {
            fn unread(&self, _: &str, _: &mut Vec<String>) {}
        }
    )*};
}
candlesticks! {
    coinm::wire::Kline
    coinm::wire::PriceKline
    options::wire::Kline
    spot::wire::Kline
    usdm::wire::Kline
}

/// Structures, each with the fields that can keep something unread and their wire keys.
macro_rules! structures {
    ($($model:ty { $($field:ident $key:literal)* })*) => {$(
        impl Unread for $model {
            fn unread(&self, place: &str, found: &mut Vec<String>) {
                fields(&self.extra, place, found);
                $(self.$field.unread(&format!("{place}.{}", $key), found);)*
            }
        }
    )*};
}
use structures;
structures! {
    margin::Subscription {}
    options::wire::BatchFailure {}
    spot::wire::BatchFailure { data "data" }
    usdm::wire::BatchFailure {}
}

/// Enumerations, each with all its alternatives. An alternative that is not listed is unread.
macro_rules! enumerations {
    ($($model:ty { $($alternative:ident)* })*) => {$(
        impl Unread for $model {
            #[allow(unreachable_patterns, reason = "only an unlisted alternative reaches the last arm")]
            fn unread(&self, place: &str, found: &mut Vec<String>) {
                match self {
                    $(Self::$alternative(value) => value.unread(place, found),)*
                    _ => found.push(place.into()),
                }
            }
        }
    )*};
}
use enumerations;
