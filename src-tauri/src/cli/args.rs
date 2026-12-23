//! CLI Request model and argument parsing.

/// A parsed, vault-agnostic CLI request. The `vault` field is the optional
/// `vault=` argument (None = "resolve via cwd/active"); the rest is the verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliRequest {
    /// `file=<rel-path>` — open a file in the editor.
    OpenFile {
        vault: Option<String>,
        rel_path: String,
    },
    /// `search="<query>"` — open the search panel seeded with a query.
    Search {
        vault: Option<String>,
        query: String,
    },
    /// A bare command id (e.g. `toggle-bold`) — invoke a registered command.
    Command { vault: Option<String>, id: String },
    /// A vault verb (`create`, `append`, `files`, ...; see `cli::ops`).
    Op {
        vault: Option<String>,
        op: super::ops::VaultOp,
    },
    /// No argv (tty=true) — interactive TUI mode (deferred; daemon replies
    /// "not yet supported").
    Interactive,
    /// No argv (tty=false) — nothing to do.
    None,
}

/// A `vault=` argument's resolution target — the explicit string the user gave.
/// Kept separate from the resolved `VaultEntry` so parsing stays pure.
pub type VaultArg = Option<String>;

/// Tokenize a CLI argv into structured tokens, handling quoted values. Splits
/// on whitespace outside double quotes; quotes are stripped from the value.
/// `key=value` tokens keep both halves; bare tokens stay whole. Outer
/// whitespace goes, except after `content=`: that is text to be written as
/// given (`append ... content=$'line\n' raw`). Pure.
fn tokenize(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    for raw in argv {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        let text = raw.trim_start();
        let s = if text.starts_with("content=") {
            text
        } else {
            s
        };
        out.push(strip_quotes(s));
    }
    out
}

/// Strip a single layer of surrounding double quotes (handles `search="a b"` →
/// `search=a b`). Single quotes are left intact (Obsidian uses double quotes),
/// and so are quotes that are part of the text: `"Hello" she said "bye"`.
pub(super) fn strip_quotes(s: &str) -> String {
    s.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|inner| !inner.contains('"'))
        .unwrap_or(s)
        .to_owned()
}

/// Parse a `key=value` token, returning `(key, value)` or `None` for a bare
/// token. Only the first `=` splits, so values may contain `=`.
fn split_kv(tok: &str) -> Option<(&str, &str)> {
    tok.split_once('=')
}

/// Split a raw line (e.g. one submitted inside the interactive TUI, EH-0009)
/// into whitespace-separated tokens, treating a double-quoted span as a
/// single token so `search="multi word"` survives intact for [`tokenize`]'s
/// `strip_quotes` to unwrap. Unlike a shell, this doesn't support escaping a
/// quote inside a quoted span — matching the rest of this module's "no shell,
/// just enough quoting for `key="value with spaces"`" scope. An unterminated
/// trailing quote is tolerated: everything after it becomes part of the token.
pub fn split_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for c in line.chars() {
        if c == '"' {
            cur.push(c);
            in_quotes = !in_quotes;
        } else if c.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Parse CLI argv (including argv[0]) into a [`CliRequest`]. Pure: no IO, no
/// state. `tty` selects between [`CliRequest::Interactive`] (tty, no args) and
/// [`CliRequest::None`] (no tty, no args). Recognized verbs are matched in
/// order: `file=`, `search=`, then a bare command id. An explicit `vault=` is
/// peeled off the front and attached to whichever verb wins.
pub fn parse_cli_args(argv: &[String], tty: bool) -> CliRequest {
    // Drop argv[0] (program name), then tokenize the rest.
    let rest: Vec<String> = if argv.is_empty() {
        Vec::new()
    } else {
        argv[1..].to_vec()
    };
    let toks = tokenize(&rest);
    if toks.is_empty() {
        return if tty {
            CliRequest::Interactive
        } else {
            CliRequest::None
        };
    }

    // Peel an optional leading `vault=<id|basename|path>`.
    let mut vault: VaultArg = None;
    let mut verbs = Vec::with_capacity(toks.len());
    for tok in &toks {
        if vault.is_none() {
            if let Some(("vault", v)) = split_kv(tok) {
                vault = Some(strip_quotes(v));
                continue;
            }
        }
        verbs.push(tok.clone());
    }

    // Vault verbs (`create path=...`, `files`, `help`, ...) are keyed on the
    // FIRST token so their own `file=`/`path=` args can't be mistaken for the
    // open-file verb below.
    if let Some(op) = super::ops::parse_op(&verbs) {
        return CliRequest::Op { vault, op };
    }
    // First recognized verb wins; remaining tokens are ignored (forward-compat).
    for tok in &verbs {
        if let Some(("file", v)) = split_kv(tok) {
            return CliRequest::OpenFile {
                vault,
                rel_path: strip_quotes(v),
            };
        }
        if let Some(("search", v)) = split_kv(tok) {
            return CliRequest::Search {
                vault,
                query: strip_quotes(v),
            };
        }
    }
    // No file=/search=: treat the first remaining bare token as a command id.
    if let Some(tok) = verbs.first() {
        return CliRequest::Command {
            vault,
            id: tok.clone(),
        };
    }
    // Only a `vault=` was given with no verb — treat as None (focus that vault
    // would be a future enhancement; for now it's a no-op).
    CliRequest::None
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        std::iter::once("jasper")
            .chain(items.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn parse_file_unquoted() {
        let r = parse_cli_args(&argv(&["file=Notes/Welcome.md"]), false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: None,
                rel_path: "Notes/Welcome.md".into()
            }
        );
    }

    #[test]
    fn parse_search_quoted_preserves_spaces() {
        let r = parse_cli_args(&argv(&["search=\"multi word query\""]), false);
        assert_eq!(
            r,
            CliRequest::Search {
                vault: None,
                query: "multi word query".into()
            }
        );
    }

    #[test]
    fn parse_vault_then_file() {
        let r = parse_cli_args(&argv(&["vault=myvault", "file=Inbox/Todo.md"]), false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: Some("myvault".into()),
                rel_path: "Inbox/Todo.md".into()
            }
        );
    }

    #[test]
    fn parse_vault_quoted_value() {
        let r = parse_cli_args(&argv(&["vault=\"my vault\"", "file=x.md"]), false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: Some("my vault".into()),
                rel_path: "x.md".into()
            }
        );
    }

    #[test]
    fn parse_bare_command_id() {
        let r = parse_cli_args(&argv(&["toggle-bold"]), false);
        assert_eq!(
            r,
            CliRequest::Command {
                vault: None,
                id: "toggle-bold".into()
            }
        );
    }

    #[test]
    fn parse_empty_tty_is_interactive() {
        assert_eq!(parse_cli_args(&argv(&[]), true), CliRequest::Interactive);
    }

    #[test]
    fn parse_empty_no_tty_is_none() {
        assert_eq!(parse_cli_args(&argv(&[]), false), CliRequest::None);
    }

    #[test]
    fn parse_drops_argv0() {
        let r = parse_cli_args(&["jasper".into(), "file=x.md".into()], false);
        assert_eq!(
            r,
            CliRequest::OpenFile {
                vault: None,
                rel_path: "x.md".into()
            }
        );
    }

    #[test]
    fn parse_vault_only_is_none() {
        assert_eq!(parse_cli_args(&argv(&["vault=x"]), false), CliRequest::None);
    }

    #[test]
    fn split_line_respects_quotes() {
        let toks = split_line(r#"search="multi word" vault=x"#);
        assert_eq!(toks, vec!["search=\"multi word\"", "vault=x"]);
    }

    #[test]
    fn split_line_collapses_whitespace() {
        let toks = split_line("  toggle-bold   ");
        assert_eq!(toks, vec!["toggle-bold"]);
    }

    #[test]
    fn strip_quotes_takes_one_outer_pair_only() {
        for (raw, want) in [
            ("\"hi there\"", "hi there"),
            ("\"\"", ""),
            ("\"", "\""),
            ("\"Hello\" she said \"bye\"", "\"Hello\" she said \"bye\""),
            ("say \"hi\"", "say \"hi\""),
        ] {
            assert_eq!(strip_quotes(raw), want);
        }
    }

    #[test]
    fn tokenize_trims_all_but_content() {
        let toks = tokenize(&[
            " append ".into(),
            "path=a.md ".into(),
            "content= one\n  ".into(),
            "\n".into(),
            "raw\n".into(),
        ]);
        assert_eq!(toks, ["append", "path=a.md", "content= one\n  ", "raw"]);
    }

    #[test]
    fn parse_file_with_equals_in_value() {
        let r = parse_cli_args(&argv(&["search=a=b=c"]), false);
        assert_eq!(
            r,
            CliRequest::Search {
                vault: None,
                query: "a=b=c".into()
            }
        );
    }
}
