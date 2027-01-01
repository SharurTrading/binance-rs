// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Taking one symbol's row out of a listing the venue only serves whole.

use super::http::transport_after_response;
use super::{Error, Outcome, Response, Symbol, TransportFailure};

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
    let failed = |failure| transport_after_response(&meta, Outcome::ReadFailed, failure);
    let rows = rows.ok_or_else(|| failed(TransportFailure::ResponseDecodeFailed))?;
    let mut found = None;
    let mut unnamed = false;
    for row in rows {
        match name(&row) {
            Some(named) if named == symbol => {
                if found.replace(row).is_some() {
                    return Err(failed(TransportFailure::ResponseDecodeFailed));
                }
            }
            Some(_) => {}
            None => unnamed = true,
        }
    }
    match found {
        Some(data) => Ok(Response { data, meta }),
        None if unnamed => Err(failed(TransportFailure::ResponseDecodeFailed)),
        None => Err(failed(TransportFailure::SymbolNotListed)),
    }
}
