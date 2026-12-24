//! `jasper://` deep-link parsing and validation (Obsidian URI parity).
//!
//! Pure: no Tauri, no filesystem. The Tauri glue (`commands/deep_link.rs`)
//! resolves the vault and routes the result through the same primary-window
//! queue as OS file opens.
//!
//! Supported (mirrors Obsidian's `open` / `new` / `search` handlers):
//!
//! ```text
//! jasper://open?vault=<name|id>&file=<linkpath[#Heading]>[&heading=<h>]
//! jasper://open?path=<absolute path>            (OS-delivered only)
//! jasper://vault/<vault>/<file path>            (shorthand for open)
//! jasper://new?vault=..&file=<path>|name=<name>&content=..
//!              [&append|&prepend|&overwrite][&silent][&heading=<h>]
//! jasper://search?vault=..&query=..
//! ```
//!
//! `heading=` is a Jasper extension: an explicit alias for the `#Heading`
//! subpath (scroll target after opening). Obsidian only takes it inside
//! `file=`.
//!
//! Every parameter is untrusted (any web page can trigger a registered
//! scheme). Vault-relative paths are rejected if absolute, if any component
//! is `..`/`.` or dot-prefixed (so `.jasper/plugins/...` is unreachable), or
//! if they contain control characters or `:`. `new` only ever targets `.md`.
//! Sizes are capped. `obsidian://` is accepted only when the caller allows it
//! (in-app link clicks); Jasper never registers that scheme with the OS.

use percent_encoding::percent_decode_str;

/// Whole-URI cap (Windows command lines top out at 32K chars anyway).
pub const MAX_URI_LEN: usize = 256 * 1024;
/// Cap on `content=` for `new`.
pub const MAX_CONTENT_LEN: usize = 128 * 1024;
const MAX_FIELD_LEN: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WriteMode {
    /// Create a new note (never touches an existing one).
    Create,
    Append,
    Prepend,
    Overwrite,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLink {
    Open {
        vault: Option<String>,
        /// Vault-relative linkpath (resolved like a wikilink by the frontend).
        file: Option<String>,
        /// Absolute filesystem path (`path=` / `jasper:///abs`).
        path: Option<String>,
        subpath: Option<String>,
    },
    New {
        vault: Option<String>,
        /// Validated vault-relative `.md` path, or None for "Untitled".
        file: Option<String>,
        content: Option<String>,
        mode: WriteMode,
        silent: bool,
        subpath: Option<String>,
    },
    Search {
        vault: Option<String>,
        query: String,
    },
    Periodic {
        vault: Option<String>,
        period: String,
        date: Option<String>,
    },
}

impl DeepLink {
    pub fn vault(&self) -> Option<&str> {
        match self {
            DeepLink::Open { vault, .. }
            | DeepLink::New { vault, .. }
            | DeepLink::Search { vault, .. }
            | DeepLink::Periodic { vault, .. } => vault.as_deref(),
        }
    }
}

/// True if `s` looks like a deep link this app should try to handle (used to
/// pick deep links out of argv before CLI-style dispatch).
pub fn is_jasper_uri(s: &str) -> bool {
    s.get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("jasper://"))
}

fn strip_scheme(raw: &str, allow_obsidian: bool) -> Option<&str> {
    for (scheme, ok) in [("jasper://", true), ("obsidian://", allow_obsidian)] {
        if ok
            && raw
                .get(..scheme.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
        {
            return Some(&raw[scheme.len()..]);
        }
    }
    None
}

fn decode(s: &str) -> Result<String, String> {
    percent_decode_str(s)
        .decode_utf8()
        .map(|c| c.into_owned())
        .map_err(|_| "deep link is not valid UTF-8".to_owned())
}

fn clean_field(v: String, max: usize, what: &str) -> Result<String, String> {
    if v.len() > max {
        return Err(format!("{what} is too long"));
    }
    Ok(v)
}

/// An absolute `path=` value. Refuses network paths (`\\host\share`,
/// `//host`, `\\?\UNC\...`, `file://host/...`) BEFORE anything touches the
/// filesystem: canonicalizing a UNC path makes Windows connect to the share
/// and offer the user's NTLM hash, and any web page can fire a `jasper://`
/// link. Opening a note on a share still works through the file association.
fn local_abs_path(v: String) -> Result<String, String> {
    let v = clean_field(v, 4096, "path")?;
    let t = v.trim_start();
    let mut lead = t.chars().take(2);
    let two_seps =
        matches!(lead.next(), Some('/' | '\\')) && matches!(lead.next(), Some('/' | '\\'));
    if two_seps || t.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:")) {
        return Err("deep links cannot open network paths".into());
    }
    Ok(v)
}

/// The path of a `jasper:///<rest>` link. On Windows the slash is not part of
/// the path (`jasper:///C:/x.md`). It still counts for the network check, or
/// `jasper:////host/share` would pass there as a path on the current drive.
fn triple_slash_path(rest: String, windows: bool) -> Result<String, String> {
    let rooted = local_abs_path(format!("/{rest}"))?;
    if windows {
        local_abs_path(rest)
    } else {
        Ok(rooted)
    }
}

/// Validate a vault-relative path from a deep link. Returns it with `\`
/// normalized to `/` and surrounding whitespace trimmed.
pub fn valid_rel(raw: &str) -> Option<String> {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty() || s.len() > MAX_FIELD_LEN || s.starts_with('/') {
        return None;
    }
    if s.chars().any(|c| c.is_control() || c == ':') {
        return None;
    }
    let ok = s
        .split('/')
        .all(|c| !c.is_empty() && !c.starts_with('.') && !c.ends_with(' '));
    ok.then_some(s)
}

/// `new` target: `.md` only. A missing extension gets `.md`; any other
/// extension is refused (no writing `.canvas`, `.base`, scripts, ...).
fn new_note_rel(raw: &str) -> Option<String> {
    let rel = valid_rel(raw)?;
    let base = rel.rsplit('/').next().unwrap_or(&rel);
    match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.eq_ignore_ascii_case("md") => Some(rel),
        // A dot inside a name like "v1.2 notes" is not an extension we
        // recognize as a file type, so append .md rather than refuse. The same
        // for digits alone ("23.12.2026", "Release v1.2"): no file type is that.
        Some((_, ext))
            if ext.chars().all(|c| c.is_ascii_alphanumeric())
                && ext.len() <= 8
                && (ext.is_empty() || !ext.chars().all(|c| c.is_ascii_digit())) =>
        {
            None
        }
        _ => Some(format!("{rel}.md")),
    }
}

fn flag(params: &[(String, String)], key: &str) -> bool {
    params
        .iter()
        .any(|(k, v)| k == key && !matches!(v.as_str(), "false" | "0"))
}

fn param(params: &[(String, String)], key: &str) -> Option<String> {
    params
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
}

/// Split `Note#Heading` into (`Note`, `Heading`). A `heading=` param wins.
fn split_subpath(file: &str, heading: Option<String>) -> (String, Option<String>) {
    let (f, sub) = match file.split_once('#') {
        Some((f, s)) => (
            f.to_owned(),
            Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        ),
        None => (file.to_owned(), None),
    };
    (f, heading.or(sub))
}

fn bounded_heading(params: &[(String, String)]) -> Result<Option<String>, String> {
    match param(params, "heading") {
        Some(h) => Ok(Some(clean_field(h, MAX_FIELD_LEN, "heading")?)),
        None => Ok(None),
    }
}

/// Parse and validate a deep link. `allow_obsidian` admits `obsidian://`
/// (in-app clicks only).
pub fn parse(raw: &str, allow_obsidian: bool) -> Result<DeepLink, String> {
    if raw.len() > MAX_URI_LEN {
        return Err("deep link is too long".into());
    }
    let rest = strip_scheme(raw.trim(), allow_obsidian).ok_or("not a jasper:// link")?;

    // `jasper:///abs/path` (Obsidian's `obsidian:///path`): open by path.
    if let Some(abs) = rest.strip_prefix('/') {
        let path = triple_slash_path(decode(abs)?, cfg!(windows))?;
        return Ok(DeepLink::Open {
            vault: None,
            file: None,
            path: Some(path),
            subpath: None,
        });
    }
    // `jasper://vault/<vault>/<file...>` shorthand.
    if let Some(tail) = rest.strip_prefix("vault/") {
        let tail = tail.split(['?', '#']).next().unwrap_or("");
        let mut parts = tail.split('/').map(decode);
        let vault = parts.next().transpose()?.filter(|v| !v.is_empty());
        let file: Vec<String> = parts.collect::<Result<_, _>>()?;
        let file = file.join("/");
        let file = if file.is_empty() {
            None
        } else {
            Some(valid_rel(&file).ok_or("invalid file path in deep link")?)
        };
        return Ok(DeepLink::Open {
            vault: vault
                .map(|v| clean_field(v, MAX_FIELD_LEN, "vault"))
                .transpose()?,
            file,
            path: None,
            subpath: None,
        });
    }

    // `action?query#hash`. A hash after the query is Obsidian's subpath form.
    let (before_hash, hash) = match rest.find('?') {
        Some(q) => match rest[q..].find('#') {
            Some(h) => (&rest[..q + h], Some(&rest[q + h + 1..])),
            None => (rest, None),
        },
        None => (rest, None),
    };
    let (action, query) = before_hash.split_once('?').unwrap_or((before_hash, ""));
    let action = action.trim_end_matches('/').to_ascii_lowercase();
    let mut params: Vec<(String, String)> = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        params.push((decode(k)?, decode(v)?));
    }
    let vault = param(&params, "vault")
        .map(|v| clean_field(v, MAX_FIELD_LEN, "vault"))
        .transpose()?;
    let hash_heading = hash.map(decode).transpose()?.filter(|h| !h.is_empty());
    let heading = bounded_heading(&params)?.or(hash_heading);

    match action.as_str() {
        "open" => {
            if let Some(p) = param(&params, "path") {
                return Ok(DeepLink::Open {
                    vault,
                    file: None,
                    path: Some(local_abs_path(p)?),
                    subpath: None,
                });
            }
            let (file, subpath) = match param(&params, "file") {
                Some(f) => {
                    let (f, sub) = split_subpath(&f, heading);
                    (
                        Some(valid_rel(&f).ok_or("invalid file path in deep link")?),
                        sub,
                    )
                }
                None => (None, None),
            };
            Ok(DeepLink::Open {
                vault,
                file,
                path: None,
                subpath,
            })
        }
        "new" => {
            let mode = if flag(&params, "overwrite") {
                WriteMode::Overwrite
            } else if flag(&params, "prepend") {
                WriteMode::Prepend
            } else if flag(&params, "append") {
                WriteMode::Append
            } else {
                WriteMode::Create
            };
            // Obsidian: `file=` is a path; `name=` is a bare name (separators
            // stripped) created in the default new-note location.
            let file = match (param(&params, "file"), param(&params, "name")) {
                (Some(f), _) => Some(new_note_rel(&f).ok_or("invalid note path in deep link")?),
                (None, Some(n)) => {
                    let n = n.replace(['/', '\\'], "");
                    Some(new_note_rel(&n).ok_or("invalid note name in deep link")?)
                }
                (None, None) => None,
            };
            let content = param(&params, "content")
                .map(|c| clean_field(c, MAX_CONTENT_LEN, "content"))
                .transpose()?;
            Ok(DeepLink::New {
                vault,
                file,
                content,
                mode,
                silent: flag(&params, "silent"),
                subpath: heading,
            })
        }
        "search" => Ok(DeepLink::Search {
            vault,
            query: clean_field(
                param(&params, "query").unwrap_or_default(),
                MAX_FIELD_LEN,
                "query",
            )?,
        }),
        "daily" | "weekly" | "monthly" | "quarterly" => {
            let date = match param(&params, "date") {
                Some(raw_date) => {
                    let parsed = crate::periodic_notes::CivilDate::parse_iso(&raw_date)
                        .ok_or("invalid date in periodic deep link")?;
                    Some(parsed.to_iso())
                }
                None => None,
            };
            Ok(DeepLink::Periodic {
                vault,
                period: action,
                date,
            })
        }
        other => Err(format!("unsupported deep-link action: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> DeepLink {
        parse(s, false).unwrap()
    }

    #[test]
    fn open_with_file_and_heading_forms() {
        let want = DeepLink::Open {
            vault: Some("My Vault".into()),
            file: Some("Folder/Note".into()),
            path: None,
            subpath: Some("Intro".into()),
        };
        assert_eq!(
            p("jasper://open?vault=My%20Vault&file=Folder%2FNote%23Intro"),
            want
        );
        assert_eq!(
            p("jasper://open?vault=My%20Vault&file=Folder/Note&heading=Intro"),
            want
        );
        assert_eq!(
            p("JASPER://open?vault=My%20Vault&file=Folder/Note#Intro"),
            want
        );
    }

    #[test]
    fn vault_shorthand_and_absolute_path() {
        assert_eq!(
            p("jasper://vault/V/a%20b/c.md"),
            DeepLink::Open {
                vault: Some("V".into()),
                file: Some("a b/c.md".into()),
                path: None,
                subpath: None
            }
        );
        match p("jasper://open?path=%2Ftmp%2Fx.md") {
            DeepLink::Open { path, .. } => assert_eq!(path.as_deref(), Some("/tmp/x.md")),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn absolute_path_links_refuse_network_paths() {
        // Canonicalizing a UNC path makes Windows contact the share (and send
        // the user's NTLM hash) before any check runs. Any web page can fire
        // a `jasper://` link, so a network path is refused at parse time.
        for bad in [
            "jasper://open?path=%5C%5Cattacker%5Cshare%5Cx.md",
            "jasper://open?path=%2F%2Fattacker%2Fshare%2Fx.md",
            "jasper://open?path=%5C%2Fattacker%2Fshare%2Fx.md",
            "jasper://open?path=%5C%5C%3F%5CUNC%5Chost%5Cs%5Cx.md",
            "jasper://open?path=%20%5C%5Chost%5Cs%5Cx.md",
            "jasper://open?path=file%3A%2F%2Fhost%2Fshare%2Fx.md",
            "jasper:////attacker/share/x.md",
            "jasper:///%5C%5Cattacker%5Cshare%5Cx.md",
        ] {
            assert!(parse(bad, false).is_err(), "{bad}");
        }
        assert!(parse("jasper://open?path=%2Ftmp%2Fx.md", false).is_ok());
        assert!(parse("jasper://open?path=C%3A%5Cnotes%5Cx.md", false).is_ok());
    }

    #[test]
    fn triple_slash_links_refuse_network_paths_on_every_platform() {
        for windows in [true, false] {
            for bad in [
                "/host/share/x.md",
                "\\\\host\\share",
                "\\host",
                "//host/share",
            ] {
                assert!(
                    triple_slash_path(bad.into(), windows).is_err(),
                    "{bad} windows={windows}"
                );
            }
        }
        // Only Windows drops the slash, so only there can these start the path.
        for bad in [" \\\\host\\share", "file://host/share"] {
            assert!(triple_slash_path(bad.into(), true).is_err(), "{bad}");
        }
        let path = |rest: &str, windows| triple_slash_path(rest.into(), windows).unwrap();
        assert_eq!(path("C:/notes/x.md", true), "C:/notes/x.md");
        assert_eq!(path("tmp/x.md", false), "/tmp/x.md");
    }

    #[test]
    fn rejects_traversal_hidden_and_absolute_rel() {
        for bad in [
            "jasper://open?file=..%2Fsecret",
            "jasper://open?file=a/../b",
            "jasper://open?file=.jasper/app.json",
            "jasper://open?file=%2Fetc%2Fpasswd",
            "jasper://open?file=C:%5Cx",
            "jasper://open?file=a%00b",
            "jasper://vault/V/../x",
            "jasper://new?file=.jasper/plugins/x/main.js",
            "jasper://new?file=evil.js",
            "jasper://new?file=board.canvas",
        ] {
            assert!(parse(bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn new_modes_names_and_md_only() {
        match p("jasper://new?vault=V&name=a%2Fb&content=hi&append&silent&heading=H") {
            DeepLink::New {
                file,
                content,
                mode,
                silent,
                subpath,
                ..
            } => {
                assert_eq!(file.as_deref(), Some("ab.md"));
                assert_eq!(content.as_deref(), Some("hi"));
                assert_eq!(mode, WriteMode::Append);
                assert!(silent);
                assert_eq!(subpath.as_deref(), Some("H"));
            }
            o => panic!("{o:?}"),
        }
        match p("jasper://new?file=Inbox/v1.2%20notes&overwrite=true&silent=false") {
            DeepLink::New {
                file, mode, silent, ..
            } => {
                assert_eq!(file.as_deref(), Some("Inbox/v1.2 notes.md"));
                assert_eq!(mode, WriteMode::Overwrite);
                assert!(!silent);
            }
            o => panic!("{o:?}"),
        }
        for (name, want) in [
            ("23.12.2026", "23.12.2026.md"),
            ("Release%20v1.2", "Release v1.2.md"),
        ] {
            match p(&format!("jasper://new?name={name}")) {
                DeepLink::New { file, .. } => assert_eq!(file.as_deref(), Some(want)),
                o => panic!("{o:?}"),
            }
        }
        for bad in ["Note.", "x.js", "x.mp3", "x.7z"] {
            assert!(parse(&format!("jasper://new?name={bad}"), false).is_err());
        }
        assert!(matches!(
            p("jasper://new"),
            DeepLink::New {
                file: None,
                mode: WriteMode::Create,
                ..
            }
        ));
    }

    #[test]
    fn search_scheme_gate_and_caps() {
        assert_eq!(
            p("jasper://search?vault=V&query=tag%3A%23x"),
            DeepLink::Search {
                vault: Some("V".into()),
                query: "tag:#x".into()
            }
        );
        assert!(parse("obsidian://open?file=a", false).is_err());
        assert!(parse("obsidian://open?file=a", true).is_ok());
        assert!(parse("https://open?file=a", true).is_err());
        assert!(parse("jasper://sync-setup?token=x", false).is_err());
        let big = format!("jasper://new?content={}", "a".repeat(MAX_CONTENT_LEN + 1));
        assert!(parse(&big, false).is_err());
        assert!(parse("jasper://open?file=%FF", false).is_err());
        assert!(is_jasper_uri("Jasper://x") && !is_jasper_uri("/tmp/x.md"));
    }

    #[test]
    fn periodic_deep_links_parse_and_validate_date() {
        assert_eq!(
            p("jasper://weekly?vault=V&date=2026-12-09"),
            DeepLink::Periodic {
                vault: Some("V".into()),
                period: "weekly".into(),
                date: Some("2026-12-09".into()),
            }
        );
        assert_eq!(
            parse("obsidian://daily", true).unwrap(),
            DeepLink::Periodic {
                vault: None,
                period: "daily".into(),
                date: None,
            }
        );
        assert!(parse("jasper://quarterly?date=2026-02-30", false).is_err());
    }
}
