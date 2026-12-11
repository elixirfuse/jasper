//! Error and log outcome types for `jasper-export`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Outcome recorded for one item in an export run log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogOutcome {
    Message,
    Skipped,
    Failed,
}

impl std::fmt::Display for LogOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LogOutcome::Message => f.write_str("message"),
            LogOutcome::Skipped => f.write_str("skipped"),
            LogOutcome::Failed => f.write_str("failed"),
        }
    }
}

/// Fatal errors returned by an export run.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("invalid data: {0}")]
    InvalidData(String),

    #[error("unsupported: {0}")]
    Unsupported(String),

    #[error("export cancelled")]
    Cancelled,
}

impl From<jasper_core::security::VaultError> for ExportError {
    fn from(err: jasper_core::security::VaultError) -> Self {
        match err {
            jasper_core::security::VaultError::Io(m) => ExportError::Io(std::io::Error::other(m)),
            jasper_core::security::VaultError::InvalidPath(m) => ExportError::InvalidPath(m),
            jasper_core::security::VaultError::OutsideVault => {
                ExportError::InvalidPath(err.to_string())
            }
            other => ExportError::InvalidData(other.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, ExportError>;
