//! Error type shared by every importer in the jasper import engine.

use std::fmt;

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, ImportError>;

/// The outcome class of one import-log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogOutcome {
    /// Informational message.
    Message,
    /// An item was not imported (duplicate, empty, filtered out).
    Skipped,
    /// An item failed to import.
    Failed,
}

/// Everything that can go wrong while converting a foreign export into
/// jasper vault notes.
///
/// Importers are expected to be resilient: a single unreadable note must be
/// reported through [`crate::context::ImportContext::report_failed`] rather
/// than aborting the whole run, so most call sites turn errors into log
/// entries and keep going. `Result` is reserved for failures that make the
/// remaining work meaningless (e.g. the source tree itself is unreadable).
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// Underlying filesystem error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The source data is present but malformed in a way we cannot recover
    /// from (bad JSON shape, truncated archive, unknown schema...).
    #[error("invalid data: {0}")]
    InvalidData(String),

    /// The operation needs a dependency or feature that was compiled out
    /// (e.g. SQLite readers under a no-`sqlite` feature build).
    #[error("unsupported: {0}")]
    Unsupported(String),

    /// A network-backed importer failed (HTTP status, auth refused,
    /// throttled, transport error). The message should be host-displayable.
    #[error("network error: {0}")]
    Network(String),

    /// The host cancelled the import.
    #[error("cancelled")]
    Cancelled,

    /// Archive (zip) error reported as a message; keeps `zip` optional.
    #[error("archive error: {0}")]
    Archive(String),

    /// Database error reported as a message; keeps `sqlite` optional.
    #[error("database error: {0}")]
    Database(String),

    /// Catch-all with a human-readable message.
    #[error("{0}")]
    Other(String),
}

impl ImportError {
    /// Convenience constructor for [`ImportError::InvalidData`].
    pub fn invalid_data(msg: impl Into<String>) -> Self {
        ImportError::InvalidData(msg.into())
    }

    /// Convenience constructor for [`ImportError::Other`].
    pub fn other(msg: impl Into<String>) -> Self {
        ImportError::Other(msg.into())
    }

    /// True when the error simply reports that the run was cancelled.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, ImportError::Cancelled)
    }
}

impl fmt::Display for LogOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LogOutcome::Message => f.write_str("message"),
            LogOutcome::Skipped => f.write_str("skipped"),
            LogOutcome::Failed => f.write_str("failed"),
        }
    }
}
