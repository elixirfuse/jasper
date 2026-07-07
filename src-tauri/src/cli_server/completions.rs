//! Autocomplete candidate compiler for the TUI (EH-0010, ref EH-0006 §4).
//!
//! Pure: no IO, no socket, no filesystem walk. The daemon (bite 2 of this
//! card) is responsible for collecting the raw candidate lists — registered
//! command ids from `crate::hotkeys::default_hotkeys`, the active vault's
//! file list, and registered vault ids from `crate::config::GlobalConfig` —
//! and handing them to [`compile`] along with whatever prefix the user has
//! typed so far. Keeping the filter/cap logic here (rather than inline in the
//! daemon's TUI loop) lets it be covered by ordinary unit tests without a
//! socket or a real vault.

/// Hard cap on file candidates: a huge vault's full file list would blow up
/// the per-keystroke prefix-filter cost and the rendered completion menu.
/// Command and vault-id lists are never capped — both are small by
/// construction (a hotkey command registry, a set of user-registered vaults).
pub const MAX_FILE_CANDIDATES: usize = 1000;

/// The three categorized sources [`compile`] draws candidates from, before
/// prefix filtering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CandidateSources {
    /// Registered command ids (e.g. `toggle-bold`).
    pub commands: Vec<String>,
    /// Vault-relative file paths for the active vault. Pass the full list —
    /// [`compile`] applies [`MAX_FILE_CANDIDATES`] itself.
    pub files: Vec<String>,
    /// Registered vault ids (the `vault=<id>` completion target).
    pub vaults: Vec<String>,
}

/// Filter every candidate source by `prefix` (case-sensitive — this mirrors
/// literal shell-style completion, matching whatever text the user has typed
/// after `file=`/`vault=`/at the start of the line), capping the file list to
/// [`MAX_FILE_CANDIDATES`] first so a huge vault's index isn't scanned in
/// full on every keystroke. An empty `prefix` matches everything, so this
/// also doubles as "list all candidates" for a bare Tab press. Result order
/// is stable: commands, then files, then vaults.
pub fn compile(sources: &CandidateSources, prefix: &str) -> Vec<String> {
    let capped_files = sources.files.iter().take(MAX_FILE_CANDIDATES);
    sources
        .commands
        .iter()
        .chain(capped_files)
        .chain(sources.vaults.iter())
        .filter(|candidate| candidate.starts_with(prefix))
        .cloned()
        .collect()
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    fn sources(commands: &[&str], files: &[&str], vaults: &[&str]) -> CandidateSources {
        CandidateSources {
            commands: commands.iter().map(|s| s.to_string()).collect(),
            files: files.iter().map(|s| s.to_string()).collect(),
            vaults: vaults.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn empty_prefix_returns_everything_in_order() {
        let s = sources(&["toggle-bold"], &["Notes/A.md"], &["vault-1"]);
        assert_eq!(
            compile(&s, ""),
            vec!["toggle-bold", "Notes/A.md", "vault-1"]
        );
    }

    #[test]
    fn filters_commands_by_prefix() {
        let s = sources(&["toggle-bold", "toggle-italic", "close-tab"], &[], &[]);
        assert_eq!(compile(&s, "toggle-"), vec!["toggle-bold", "toggle-italic"]);
    }

    #[test]
    fn filters_files_by_prefix() {
        let s = sources(&[], &["Notes/A.md", "Notes/B.md", "Inbox/Todo.md"], &[]);
        assert_eq!(compile(&s, "Notes/"), vec!["Notes/A.md", "Notes/B.md"]);
    }

    #[test]
    fn filters_vaults_by_prefix() {
        let s = sources(&[], &[], &["work-vault", "personal-vault", "other"]);
        assert_eq!(compile(&s, "work"), vec!["work-vault"]);
    }

    #[test]
    fn no_match_returns_empty() {
        let s = sources(&["toggle-bold"], &["Notes/A.md"], &["vault-1"]);
        assert!(compile(&s, "zzz").is_empty());
    }

    #[test]
    fn caps_file_list_at_max_candidates() {
        let files: Vec<String> = (0..(MAX_FILE_CANDIDATES + 50))
            .map(|i| format!("File{i}.md"))
            .collect();
        let s = CandidateSources {
            commands: Vec::new(),
            files,
            vaults: Vec::new(),
        };
        let out = compile(&s, "");
        assert_eq!(out.len(), MAX_FILE_CANDIDATES);
        // The cap keeps the first N, so the tail beyond the cap never appears.
        assert!(!out.contains(&format!("File{}.md", MAX_FILE_CANDIDATES + 10)));
    }

    #[test]
    fn cap_does_not_truncate_commands_or_vaults() {
        // Regression: the cap must apply only to `files`, not to the merged
        // output — commands/vaults sitting after a capped file list must
        // still come through.
        let files: Vec<String> = (0..(MAX_FILE_CANDIDATES + 5))
            .map(|i| format!("File{i}.md"))
            .collect();
        let s = CandidateSources {
            commands: vec!["toggle-bold".to_string()],
            files,
            vaults: vec!["vault-1".to_string()],
        };
        let out = compile(&s, "");
        assert!(out.contains(&"toggle-bold".to_string()));
        assert!(out.contains(&"vault-1".to_string()));
        assert_eq!(out.len(), MAX_FILE_CANDIDATES + 2);
    }
}
