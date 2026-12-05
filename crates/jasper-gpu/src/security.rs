//! Security invariants for the native GPU frontend.
//!
//! Delegates path containment, URI classification, and BiDi sanitization to
//! [`jasper_core`] while adding editor-buffer limit error variants.

use thiserror::Error;

pub use jasper_core::nav_policy::{classify_uri, LinkDisposition};
pub use jasper_core::security::{
    is_bidi_directional_mark, is_bidi_override, sanitize_identifier_text, sanitize_prose_text,
};

/// Maximum note size accepted into an editor buffer (10 MiB, matching `jasper-core`).
pub const MAX_DOCUMENT_BYTES: usize = jasper_core::security::MAX_TEXT_FILE_SIZE as usize;
/// Maximum single-line byte length to avoid pathological layout/shaping stalls.
pub const MAX_LINE_BYTES: usize = 256 * 1024;
/// Maximum structural nesting depth for untrusted Markdown/inline spans.
pub const MAX_NESTING_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecurityError {
    #[error("document exceeds size limit ({actual} bytes > max {max} bytes)")]
    DocumentTooLarge { actual: usize, max: usize },
    #[error("line {line} exceeds length limit ({actual} bytes > max {max} bytes)")]
    LineTooLong {
        line: usize,
        actual: usize,
        max: usize,
    },
    #[error("invalid edit range: {0}")]
    InvalidEditRange(String),
    #[error("invalid vault relative path: {0}")]
    InvalidVaultPath(String),
    #[error("blocked URI scheme: {0}")]
    BlockedUriScheme(String),
}

/// Validates Markdown link targets before any click/navigation/fetch action.
pub struct LinkPolicy;

impl LinkPolicy {
    /// Classifies a raw Markdown URL into an allowed destination, confirmation
    /// prompt, or `Blocked`.
    pub fn classify(raw_url: &str) -> LinkDisposition {
        classify_uri(raw_url)
    }
}

/// Validates a vault-relative path cross-platform (no traversal, ADS, or DOS names).
pub fn validate_vault_rel_path(rel: &str) -> Result<(), SecurityError> {
    jasper_core::security::validate_vault_rel_path(rel)
        .map_err(|e| SecurityError::InvalidVaultPath(e.to_string()))
}

/// Strips Trojan-Source BiDi overrides/isolates and unsafe control bytes while
/// preserving legitimate RTL directional marks (`U+200E`, `U+200F`, `U+061C`).
pub fn sanitize_display_text(input: &str) -> String {
    sanitize_prose_text(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_policy_blocks_dangerous_schemes_and_supports_confirm_and_contact() {
        assert_eq!(
            LinkPolicy::classify("https://obsidian.md"),
            LinkDisposition::ExternalHttp
        );
        assert_eq!(
            LinkPolicy::classify("jasper-vault://tok/img.png"),
            LinkDisposition::VaultProtocol
        );
        assert_eq!(
            LinkPolicy::classify("mailto:team@example.com"),
            LinkDisposition::ExternalContact
        );
        assert_eq!(
            LinkPolicy::classify("tel:+15551234"),
            LinkDisposition::ExternalContact
        );
        assert_eq!(
            LinkPolicy::classify("sms:+15551234"),
            LinkDisposition::ExternalContact
        );
        assert_eq!(
            LinkPolicy::classify("obsidian://open?vault=notes"),
            LinkDisposition::ConfirmScheme {
                scheme: "obsidian".to_string()
            }
        );
        assert_eq!(
            LinkPolicy::classify("slack://channel?id=C123"),
            LinkDisposition::ConfirmScheme {
                scheme: "slack".to_string()
            }
        );
        assert_eq!(
            LinkPolicy::classify("Notes/Daily.md#section"),
            LinkDisposition::Relative
        );
        assert_eq!(LinkPolicy::classify("#heading"), LinkDisposition::Relative);
        assert!(matches!(
            LinkPolicy::classify("javascript:alert(1)"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            LinkPolicy::classify("java\tscript:alert(1)"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            LinkPolicy::classify("https://example.com/\u{202E}cod"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            LinkPolicy::classify("data:text/html,<script>"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            LinkPolicy::classify("file:///etc/passwd"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            LinkPolicy::classify("//evil.example/payload"),
            LinkDisposition::Blocked { .. }
        ));
    }

    #[test]
    fn vault_path_validation_rejects_traversal_and_windows_hazards() {
        assert!(validate_vault_rel_path("Notes/Meeting 2026.md").is_ok());
        assert!(validate_vault_rel_path("../secret.md").is_err());
        assert!(validate_vault_rel_path("/etc/passwd").is_err());
        assert!(validate_vault_rel_path("folder/CON.md").is_err());
        assert!(validate_vault_rel_path("folder/CON.tar.gz").is_err());
        assert!(validate_vault_rel_path("note.md:hidden").is_err());
        assert!(validate_vault_rel_path("trailing.").is_err());
        assert!(validate_vault_rel_path("trailing ").is_err());
    }

    #[test]
    fn prose_preserves_rtl_marks_and_identifier_strips_all_bidi() {
        let rtl = "שלום\u{200F} \u{200E}hi\u{061C} \u{202E}dlrow\x00\x07\tok\n";
        assert_eq!(
            sanitize_display_text(rtl),
            "שלום\u{200F} \u{200E}hi\u{061C} dlrow\tok\n"
        );
        assert_eq!(sanitize_identifier_text(rtl), "שלום hi dlrow\tok\n");
    }
}
