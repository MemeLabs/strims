// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::fmt;

/// Why a net was refused or a run couldn't start.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The weights file isn't JSON. `offset` is the byte where parsing
    /// stopped.
    Json { offset: usize, reason: &'static str },
    /// The weights are malformed. `path` names the value (`layers[0].o`),
    /// `reason` what's wrong with it.
    Weights { path: String, reason: String },
    /// A run was given no tokens: token 0 is the query.
    NoTokens,
    /// A run over `n` tokens needs buffers this target can't hold: a length
    /// overflows `usize`, or allocating it failed.
    TooManyTokens { n: usize },
    /// A run's field slice has the wrong length: `kind` is `"numeric"` or
    /// `"categorical"`, `expected` is n times the net's fields of that kind.
    FieldCount {
        kind: &'static str,
        expected: usize,
        found: usize,
    },
    /// A token's categorical value is outside its field's table.
    Categorical {
        token: usize,
        field: usize,
        value: u32,
        values: usize,
    },
}

impl Error {
    pub(crate) fn weights(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Error::Weights {
            path: path.into(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Json { offset, reason } => write!(f, "weights JSON at byte {offset}: {reason}"),
            Error::Weights { path, reason } => write!(f, "weights {path}: {reason}"),
            Error::NoTokens => write!(f, "a run needs at least the query token"),
            Error::TooManyTokens { n } => {
                write!(f, "{n} tokens need more memory than this target can hold")
            }
            Error::FieldCount {
                kind,
                expected,
                found,
            } => write!(
                f,
                "{kind} fields: expected {expected} values, found {found}"
            ),
            Error::Categorical {
                token,
                field,
                value,
                values,
            } => write!(
                f,
                "token {token} categorical field {field}: value {value} is outside its {values} values"
            ),
        }
    }
}

impl std::error::Error for Error {}
