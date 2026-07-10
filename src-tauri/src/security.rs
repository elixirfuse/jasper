//! Security helpers: vault path containment.
//!
//! Every filesystem op funnels through [`resolve_in_vault`], so a
//! frontend-supplied relative path can never escape the vault. See the threat
//! model in [`lib`](crate) for the full rationale.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::fsio::VaultError;

/// Flat tree node matching the frontend `VAULT` shape in `src/js/data.js`
/// (`{ type/kind, name, depth }`), plus `rel_path` so later cards (rename,
/// move, watch, open) can address a node. Hierarchy lives in `rel_path` and
/// `depth`.
#[derive(Debug, Serialize, PartialEq)]
pub struct FileNode {
    pub kind: &'static str, // "file" | "folder"
    pub name: String,
    pub rel_path: String, // forward-slashed, relative to the vault root
    pub depth: usize,     // 0 = top level (matches frontend)
}

/// Resolve a frontend-supplied *relative* path to an absolute path that is
/// proven to live inside `root`. `root` MUST already be canonical.
///
/// Accepts a not-yet-existing leaf (for create/write) by canonicalizing the
/// parent instead, so a future create command can reuse this without a
/// chicken-and-egg failure — the parent still has to be inside the vault.
///
/// ## Filename validation
/// In addition to path-structure checks (no `..`, no absolute paths), each
/// normal component is validated against Windows filename hazards: reserved
/// DOS device names (`CON`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`), NTFS
/// Alternate Data Stream separator (`:`), and trailing dots/spaces. These
/// names are rejected even on non-Windows hosts so a vault synced across
/// platforms doesn't silently create unmanageable files on Windows machines.
///
/// ## TOCTOU caveat
/// This function canonicalizes the path to resolve symlinks and verify
/// containment, then returns the resolved `PathBuf`. The caller separately
/// opens/reads/writes the returned path. A symlink swap between the
/// canonicalize call and the subsequent filesystem operation could escape
/// containment. Exploiting this requires a concurrent writer inside the vault
/// (another process, a hostile synced vault) — outside the primary threat
/// model of "note content / frontend" — and is accepted as a residual risk.
/// A proper fix (open-then-verify via `O_NOFOLLOW` or `fstat` comparison)
/// would add complexity disproportionate to the risk for a local-first,
/// single-user desktop app.
pub fn resolve_in_vault(root: &Path, rel: &str) -> Result<PathBuf, VaultError> {
    let rel_path = Path::new(rel);

    if rel_path.is_absolute() {
        return Err(VaultError::InvalidPath("absolute path not allowed".into()));
    }
    // Reject anything that isn't a plain forward component. In particular `..`
    // (ParentDir) is refused outright rather than normalized.
    // Also validate each Normal component's name for Windows filename hazards
    // so reserved device names and ADS cannot be created through any entry point.
    for comp in rel_path.components() {
        match comp {
            Component::Normal(s) => {
                validate_component_name(s)?;
            }
            Component::CurDir => {}
            _ => return Err(VaultError::InvalidPath("path traversal not allowed".into())),
        }
    }

    let joined = root.join(rel_path);
    let canonical = match joined.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            // Leaf may not exist yet: canonicalize the parent, re-attach the name.
            let parent = joined
                .parent()
                .ok_or_else(|| VaultError::InvalidPath("no parent".into()))?;
            let name = joined
                .file_name()
                .ok_or_else(|| VaultError::InvalidPath("no file name".into()))?;
            parent.canonicalize()?.join(name)
        }
    };

    if !canonical.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    Ok(canonical)
}

/// Reserved DOS device names (case-insensitive). These names target system
/// devices even with an extension — `CON.txt`, `NUL.md`, `COM1.log` all map
/// to the console/null/serial device on Windows.
const RESERVED_DOS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate a single path-component name against Windows filename hazards.
/// Rejects reserved DOS device names (case-insensitive, with or without
/// extension), NTFS Alternate Data Stream separators (`:`), and trailing
/// dots or spaces (which Windows silently strips, creating unmanageable
/// files). All checks apply cross-platform so synced vaults stay safe.
///
/// `pub(crate)` so `create_vault` can validate a new vault's folder name with
/// the same rules — a vault folder is itself a path component that must stay
/// portable across synced platforms.
pub(crate) fn validate_component_name(comp: &std::ffi::OsStr) -> Result<(), VaultError> {
    let Some(s) = comp.to_str() else {
        return Ok(()); // non-UTF-8 names are OS-specific and can't be named
                       // from the frontend — but aren't inherently dangerous.
    };

    // NTFS Alternate Data Stream (e.g. `note.md:hidden`).
    if s.contains(':') {
        return Err(VaultError::InvalidPath(format!(
            "invalid character ':' in path component: {s}"
        )));
    }

    // Trailing dots or spaces produce unmanageable files on Windows.
    if s.ends_with('.') || s.ends_with(' ') {
        return Err(VaultError::InvalidPath(format!(
            "trailing dot or space in path component: {s}"
        )));
    }

    // Reserved DOS device names: check the stem (before the extension).
    // `CON.txt` also targets the console device on Windows.
    let stem = match s.rfind('.') {
        Some(idx) => &s[..idx],
        None => s,
    };
    let upper = stem.to_ascii_uppercase();
    if RESERVED_DOS_NAMES.contains(&upper.as_str()) {
        return Err(VaultError::InvalidPath(format!(
            "reserved device name: {s}"
        )));
    }

    Ok(())
}

/// Create any missing parent directories for a vault-relative `rel`.
///
/// Validates every component (rejecting `..`, absolute paths, and the Windows
/// filename hazards [`validate_component_name`] covers) BEFORE touching the
/// filesystem, so a traversal like `../evil/x` can't `create_dir_all` outside
/// the vault. Used by attachment writes so a configured nested subfolder
/// (`assets/images`) is created on demand instead of failing the write when
/// only the leaf's grandparent exists (`std::fs::create_dir` is one level).
///
/// The same TOCTOU/symlink residual risk documented on [`resolve_in_vault`]
/// applies: a symlinked component swapped in concurrently could redirect the
/// `create_dir_all`. As a backstop the created parent is canonicalized and
/// re-checked for containment.
pub fn ensure_parent_dirs(root: &Path, rel: &str) -> Result<(), VaultError> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(VaultError::InvalidPath("absolute path not allowed".into()));
    }
    for comp in rel_path.components() {
        match comp {
            Component::Normal(s) => validate_component_name(s)?,
            Component::CurDir => {}
            _ => return Err(VaultError::InvalidPath("path traversal not allowed".into())),
        }
    }
    let Some(parent) = rel_path.parent() else {
        return Ok(());
    };
    let abs_parent = root.join(parent); // `parent == ""` → root (a no-op)
    std::fs::create_dir_all(&abs_parent).map_err(|e| VaultError::Io(e.to_string()))?;
    // Containment backstop: reject if a symlinked segment redirected the mkdir
    // outside the vault.
    if !abs_parent.canonicalize()?.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    Ok(())
}

/// Vault-relative forward-slashed path of `abs` under `root`.
pub fn rel_of(root: &Path, abs: &Path) -> Result<String, VaultError> {
    Ok(abs
        .strip_prefix(root)
        .map_err(|_| VaultError::OutsideVault)?
        .to_string_lossy()
        .replace('\\', "/"))
}

/// Build a [`FileNode`] for an absolute path inside `root`.
pub fn node_for(root: &Path, abs: &Path) -> Result<FileNode, VaultError> {
    let rel = rel_of(root, abs)?;
    let depth = abs
        .strip_prefix(root)
        .map_err(|_| VaultError::OutsideVault)?
        .components()
        .count()
        .saturating_sub(1);
    let is_dir = std::fs::symlink_metadata(abs)?.is_dir();
    Ok(FileNode {
        kind: if is_dir { "folder" } else { "file" },
        name: abs
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        rel_path: rel,
        depth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    // ── resolve_in_vault containment ──────────────────────

    #[test]
    fn rejects_absolute_path() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "/etc/passwd"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_parentdir_traversal() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "../etc/passwd"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_mid_path_traversal() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "foo/../../../etc/passwd"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn accepts_normal_path() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // resolve_in_vault canonicalizes the parent for non-existing leaves,
        // so the parent directory must exist.
        fs::create_dir_all(root.join("notes")).unwrap();
        let abs = resolve_in_vault(&root, "notes/hello.md").unwrap();
        assert!(abs.starts_with(&root));
    }

    #[test]
    fn rejects_symlink_outside_vault() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // Create a symlink inside the vault pointing outside.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", root.join("escape_link")).unwrap();
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(
                r"C:\Windows\System32\drivers\etc\hosts",
                root.join("escape_link"),
            )
            .unwrap();
        }
        assert!(matches!(
            resolve_in_vault(&root, "escape_link"),
            Err(VaultError::OutsideVault)
        ));
    }

    // ── filename validation ───────────────────────────────

    #[test]
    fn rejects_con_with_extension() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "CON.md"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_nul_bare() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "NUL"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_com1_case_insensitive() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "com1.txt"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_lpt9() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "LPT9.doc"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_colon_ads() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "note.md:hidden"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_trailing_dot() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "myfile."),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn rejects_trailing_space() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "myfile "),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn accepts_normal_filenames() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // resolve_in_vault needs existing parent directories for non-existing
        // leaf paths (it canonicalizes the parent to verify containment).
        fs::create_dir_all(root.join("tags")).unwrap();
        fs::create_dir_all(root.join("deep/nested/folder")).unwrap();
        // These should all resolve successfully.
        assert!(resolve_in_vault(&root, "normal file.md").is_ok());
        assert!(resolve_in_vault(&root, "tags/note #1.md").is_ok());
        assert!(resolve_in_vault(&root, "deep/nested/folder/file.txt").is_ok());
        assert!(resolve_in_vault(&root, "CONfig.md").is_ok()); // not exactly CON
        assert!(resolve_in_vault(&root, "LPT0.md").is_ok()); // LPT0 not reserved
    }

    #[test]
    fn rejects_con_in_subdirectory() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(matches!(
            resolve_in_vault(&root, "subfolder/CON.md"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    // ── node_for / rel_of ─────────────────────────────────

    #[test]
    fn rel_of_returns_forward_slashed() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let child = root.join("a").join("b.md");
        fs::create_dir_all(child.parent().unwrap()).unwrap();
        fs::write(&child, "").unwrap();
        let rel = rel_of(&root, &child).unwrap();
        assert_eq!(rel, "a/b.md");
    }

    #[test]
    fn ensure_parent_dirs_creates_nested_and_rejects_traversal() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // Nested subfolder is created on demand (the A4 fix): create_dir would
        // have failed because `assets` didn't exist.
        ensure_parent_dirs(&root, "assets/images/Pasted-1.png").unwrap();
        assert!(root.join("assets/images").is_dir());
        // A root-level file has an empty parent — no-op, still Ok.
        ensure_parent_dirs(&root, "top.png").unwrap();
        // Traversal is refused before any mkdir.
        assert!(matches!(
            ensure_parent_dirs(&root, "../evil/x.png"),
            Err(VaultError::InvalidPath(_))
        ));
        assert!(!root.parent().unwrap().join("evil").exists());
    }

    #[test]
    fn node_for_file_and_folder() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/note.md"), "").unwrap();

        let dir_node = node_for(&root, &root.join("sub")).unwrap();
        assert_eq!(dir_node.kind, "folder");
        assert_eq!(dir_node.name, "sub");

        let file_node = node_for(&root, &root.join("sub/note.md")).unwrap();
        assert_eq!(file_node.kind, "file");
        assert_eq!(file_node.name, "note.md");
    }
}
