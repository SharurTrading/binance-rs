// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Taking one symbol's row out of a listing the venue only serves whole.

use super::decode::malformed_field;
use super::http::{refused_response, transport_after_response};
use super::{Error, Outcome, Response, Symbol, TransportFailure};

/// The member of both futures listings that holds the rows.
const ROWS: &str = "symbols";

/// Narrows a listing reply to the one row that names `symbol`, keeping its metadata.
///
/// Only a listing whose every row names its symbol can show that `symbol` is unlisted.
/// A reply without a listing, a miss beside an unnamed row, and two rows for `symbol`
/// are unreadable replies instead: each leaves the symbol's definition unsettled.
pub(crate) fn row_for_symbol<T>(
    reply: Response<Option<Vec<T>>>,
    symbol: &Symbol,
    name: impl Fn(&T) -> Option<&Symbol>,
) -> Result<Response<T>, Error> {
    let Response { data: rows, meta } = reply;
    let refused = |field: String, expected| {
        refused_response(&meta, Outcome::ReadFailed, malformed_field(field, expected))
    };
    let rows = rows.ok_or_else(|| refused(ROWS.to_owned(), "an array"))?;
    let mut found = None;
    let mut unnamed = None;
    for (index, row) in rows.into_iter().enumerate() {
        match name(&row) {
            Some(named) if named == symbol => {
                if found.replace(row).is_some() {
                    return Err(refused(ROWS.to_owned(), "one row for each symbol"));
                }
            }
            Some(_) => {}
            None => unnamed = unnamed.or(Some(index)),
        }
    }
    match (found, unnamed) {
        (Some(data), _) => Ok(Response { data, meta }),
        (None, Some(row)) => Err(refused(format!("{ROWS}[{row}].symbol"), "a required field")),
        (None, None) => Err(transport_after_response(
            &meta,
            Outcome::ReadFailed,
            TransportFailure::SymbolNotListed,
        )),
    }
}
