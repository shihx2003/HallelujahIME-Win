//! Engine error type.

use std::fmt;

/// Errors produced while loading or mutating engine data.
#[derive(Debug)]
pub enum EngineError {
    /// SQLite failure (open, prepare, query, write).
    Sqlite(rusqlite::Error),
    /// File-system failure.
    Io(std::io::Error),
    /// Malformed `phonex_encoded_words.json`.
    Json(serde_json::Error),
    /// Caller supplied an unusable argument (e.g. an empty substitution key).
    InvalidInput(&'static str),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "sqlite error: {err}"),
            Self::Io(err) => write!(f, "i/o error: {err}"),
            Self::Json(err) => write!(f, "json error: {err}"),
            Self::InvalidInput(reason) => write!(f, "invalid input: {reason}"),
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::InvalidInput(_) => None,
        }
    }
}

impl From<rusqlite::Error> for EngineError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}

impl From<std::io::Error> for EngineError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for EngineError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Engine result alias.
pub type EngineResult<T> = Result<T, EngineError>;
