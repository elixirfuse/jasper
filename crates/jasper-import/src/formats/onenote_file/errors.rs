//! OneNote-format error classification (port of `errors.ts`).
//!
//! Every failure carries a stable machine code so the shell can tell
//! "this file kind is not supported" (reported as a skip) apart from
//! "this file is damaged" (reported as a failure).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use std::fmt;

/// The failure classes an import reports differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneNoteErrorKind {
    /// A file this reader recognizes as out of scope.
    Unsupported,
    /// Content the source itself refuses to expose (rights-protected).
    Protected,
    /// Truncated or structurally invalid data.
    Malformed,
    /// A configured safety limit was exceeded.
    Limit,
}

/// An error raised while reading OneNote container or store data.
#[derive(Debug, Clone)]
pub struct OneNoteError {
    /// Stable machine code, e.g. `ONENOTE_CAB_CHECKSUM`.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Byte offset the failure was detected at, when known.
    pub offset: Option<u64>,
    /// Coarse failure class derived from the code.
    pub kind: OneNoteErrorKind,
}

impl OneNoteError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            offset: None,
            kind: kind_of(code),
        }
    }

    pub fn at(code: &'static str, message: impl Into<String>, offset: u64) -> Self {
        Self {
            code,
            message: message.into(),
            offset: Some(offset),
            kind: kind_of(code),
        }
    }
}

fn kind_of(code: &str) -> OneNoteErrorKind {
    if code.ends_with("_LIMIT") || code == "ONENOTE_OFFSET_RANGE" {
        return OneNoteErrorKind::Limit;
    }
    if code == "ONENOTE_ONEX_PROTECTED" {
        return OneNoteErrorKind::Protected;
    }

    const UNSUPPORTED: &[&str] = &[
        "ONENOTE_CAB_MSZIP",
        "ONENOTE_CAB_COMPRESSION",
        "ONENOTE_CAB_LZX_WINDOW",
        "ONENOTE_NOT_REVISION_STORE",
        "ONENOTE_UNKNOWN_FILE_FORMAT",
        "ONENOTE_ONEX_UNSUPPORTED",
        "ONENOTE_PROPERTY_TYPE",
    ];
    if UNSUPPORTED.contains(&code) {
        return OneNoteErrorKind::Unsupported;
    }
    OneNoteErrorKind::Malformed
}

impl fmt::Display for OneNoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.offset {
            Some(offset) => write!(f, "{} (at 0x{:x})", self.message, offset),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for OneNoteError {}

/// Result alias for the OneNote readers.
pub type OrResult<T> = Result<T, OneNoteError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_codes() {
        assert_eq!(
            kind_of("ONENOTE_CAB_EXPANDED_LIMIT"),
            OneNoteErrorKind::Limit
        );
        assert_eq!(kind_of("ONENOTE_OFFSET_RANGE"), OneNoteErrorKind::Limit);
        assert_eq!(
            kind_of("ONENOTE_ONEX_PROTECTED"),
            OneNoteErrorKind::Protected
        );
        assert_eq!(kind_of("ONENOTE_CAB_MSZIP"), OneNoteErrorKind::Unsupported);
        assert_eq!(
            kind_of("ONENOTE_PROPERTY_TYPE"),
            OneNoteErrorKind::Unsupported
        );
        assert_eq!(kind_of("ONENOTE_CAB_CHECKSUM"), OneNoteErrorKind::Malformed);
    }

    #[test]
    fn renders_offset() {
        let err = OneNoteError::at("ONENOTE_CAB_CHECKSUM", "bad checksum", 0x1a0);
        assert_eq!(err.to_string(), "bad checksum (at 0x1a0)");
        let err = OneNoteError::new("ONENOTE_CAB_CHECKSUM", "bad checksum");
        assert_eq!(err.to_string(), "bad checksum");
    }
}
