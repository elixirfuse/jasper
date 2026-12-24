//! Pure URI scheme classification and obfuscation detection shared across frontends.

use crate::security::is_bidi_override;

/// Schemes that must never be followed: script runners (`javascript`,
/// `vbscript`), local files (`file`, the CVE-2023-2110 traversal vector), and
/// inline documents (`data`). Shared by link classification here and the
/// Tauri webview's navigation policy.
/// `smb`/`cifs`/`afp`/`nfs` and Windows `search-ms`/`search` make the OS
/// connect to a share and offer the user's credentials (NTLM hash), so they
/// are denied like `file:` rather than offered to the OS.
pub const DENIED_SCHEMES: &[&str] = &[
    "javascript",
    "vbscript",
    "file",
    "data",
    "smb",
    "cifs",
    "afp",
    "nfs",
    "search-ms",
    "search",
];

/// Schemes handed to the OS (browser, mail, phone) rather than loaded in-app.
pub const EXTERNAL_SCHEMES: &[&str] = &["http", "https", "mailto", "tel", "sms"];

/// Classification of a Markdown link or URI target before navigation or fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkDisposition {
    ExternalHttp,
    VaultProtocol,
    ExternalContact,
    Relative,
    ConfirmScheme { scheme: String },
    Blocked { reason: String },
}

/// Returns true if `raw` contains ASCII control bytes, numeric HTML entity
/// obfuscation (`&#...`), or Trojan-Source BiDi overrides/isolates (raw or
/// UTF-8 percent-encoded, e.g. `%E2%80%AE` produced by `url::Url::parse`).
pub fn contains_obfuscated_uri_chars(raw: &str) -> bool {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f)
        || raw.trim_start().starts_with("&#")
        || raw.chars().any(is_bidi_override)
    {
        return true;
    }
    if raw.contains('%') {
        let upper = raw.to_ascii_uppercase();
        const ENCODED_BIDI: &[&str] = &[
            "%E2%80%AA",
            "%E2%80%AB",
            "%E2%80%AC",
            "%E2%80%AD",
            "%E2%80%AE",
            "%E2%81%A6",
            "%E2%81%A7",
            "%E2%81%A8",
            "%E2%81%A9",
        ];
        if ENCODED_BIDI.iter().any(|seq| upper.contains(seq)) {
            return true;
        }
    }
    false
}

/// Classifies a raw Markdown URI into an allowed destination, confirmation
/// prompt, or `Blocked`.
pub fn classify_uri(raw_url: &str) -> LinkDisposition {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return LinkDisposition::Blocked {
            reason: "empty link target".to_string(),
        };
    }
    if contains_obfuscated_uri_chars(trimmed) {
        return LinkDisposition::Blocked {
            reason: "obfuscated, BiDi, or control-character URI".to_string(),
        };
    }
    // `//host`, and the backslash spellings browsers normalize to it
    // (`\\host`, `/\host`, `\/host`), all point at another host.
    let mut lead = trimmed.bytes();
    if matches!(lead.next(), Some(b'/' | b'\\')) && matches!(lead.next(), Some(b'/' | b'\\')) {
        return LinkDisposition::Blocked {
            reason: "protocol-relative URL".to_string(),
        };
    }
    if trimmed.starts_with('#') {
        return LinkDisposition::Relative;
    }
    if let Some((scheme, rest)) = split_uri_scheme(trimmed) {
        let lower = scheme.to_ascii_lowercase();
        // One letter before the colon is a Windows drive (`C:/...`), not a
        // URI scheme: opening it through the OS would launch a local file.
        if lower.len() == 1 {
            return LinkDisposition::Blocked {
                reason: "Windows drive path".to_string(),
            };
        }
        // `about:` is blocked in note links; the webview allows `about:blank`
        // for its own navigation, so it is not in DENIED_SCHEMES.
        if DENIED_SCHEMES.contains(&lower.as_str()) || lower == "about" {
            return LinkDisposition::Blocked {
                reason: format!("disallowed scheme `{lower}`"),
            };
        }
        return match lower.as_str() {
            "https" | "http" if rest.starts_with("//") => LinkDisposition::ExternalHttp,
            "https" | "http" => LinkDisposition::Blocked {
                reason: format!("malformed `{lower}` URL missing `//`"),
            },
            "jasper-vault" if rest.starts_with("//") => LinkDisposition::VaultProtocol,
            "jasper-vault" => LinkDisposition::Blocked {
                reason: "malformed `jasper-vault` URL missing `//`".to_string(),
            },
            "jasper-plugin" => LinkDisposition::Blocked {
                reason: "internal scheme `jasper-plugin`".to_string(),
            },
            "mailto" | "tel" | "sms" if !rest.is_empty() => LinkDisposition::ExternalContact,
            "mailto" | "tel" | "sms" => LinkDisposition::Blocked {
                reason: format!("empty `{lower}` target"),
            },
            _ => LinkDisposition::ConfirmScheme { scheme: lower },
        };
    }
    LinkDisposition::Relative
}

fn split_uri_scheme(uri: &str) -> Option<(&str, &str)> {
    let colon = uri.find(':')?;
    let before = &uri[..colon];
    if before.is_empty()
        || before.contains('/')
        || before.contains('?')
        || before.contains('#')
        || !before
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    Some((before, &uri[colon + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_allowed_confirm_and_blocked_uris() {
        assert_eq!(
            classify_uri("https://obsidian.md"),
            LinkDisposition::ExternalHttp
        );
        assert_eq!(
            classify_uri("jasper-vault://tok/img.png"),
            LinkDisposition::VaultProtocol
        );
        assert_eq!(
            classify_uri("mailto:hi@example.com"),
            LinkDisposition::ExternalContact
        );
        assert_eq!(
            classify_uri("tel:+155512345"),
            LinkDisposition::ExternalContact
        );
        assert_eq!(
            classify_uri("sms:+155512345"),
            LinkDisposition::ExternalContact
        );
        assert_eq!(
            classify_uri("Notes/Daily.md#section"),
            LinkDisposition::Relative
        );
        assert_eq!(classify_uri("#heading"), LinkDisposition::Relative);
        assert_eq!(
            classify_uri("OBSIDIAN://open?vault=demo"),
            LinkDisposition::ConfirmScheme {
                scheme: "obsidian".to_string()
            }
        );
        assert_eq!(
            classify_uri("slack://channel/123"),
            LinkDisposition::ConfirmScheme {
                scheme: "slack".to_string()
            }
        );
        assert!(matches!(
            classify_uri("javascript:alert(1)"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            classify_uri("java\tscript:alert(1)"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            classify_uri("https://example.com/\u{202E}exe"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            classify_uri("https://example.com/%e2%80%aeexe"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            classify_uri("data:text/html,<script>"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            classify_uri("file:///etc/passwd"),
            LinkDisposition::Blocked { .. }
        ));
        assert!(matches!(
            classify_uri("//evil.example/payload"),
            LinkDisposition::Blocked { .. }
        ));
    }

    #[test]
    fn blocks_backslash_host_links_and_windows_drive_paths() {
        // Browsers read `\\` as `/`, so these all reach another host.
        for raw in [
            "\\\\evil.example/x",
            "/\\evil.example/x",
            "\\/evil.example/x",
        ] {
            assert!(
                matches!(classify_uri(raw), LinkDisposition::Blocked { .. }),
                "{raw:?}"
            );
        }
        // A drive letter is not a URI scheme; handing it to the OS opens a file.
        for raw in [
            "C:/Windows/System32/calc.exe",
            "c:\\Windows\\calc.exe",
            "D:x.md",
        ] {
            assert!(
                matches!(classify_uri(raw), LinkDisposition::Blocked { .. }),
                "{raw:?}"
            );
        }
        // Two-letter and longer schemes still ask for confirmation.
        assert_eq!(
            classify_uri("ms://x"),
            LinkDisposition::ConfirmScheme {
                scheme: "ms".to_string()
            }
        );
        // A plain relative path with a backslash later on is still relative.
        assert_eq!(classify_uri("Notes/a\\b.md"), LinkDisposition::Relative);
    }
}
