//! Security helpers: vault path containment, file-size limits, and BiDi sanitizers.
//!
//! Every filesystem op funnels through [`resolve_in_vault`] so a caller-supplied
//! relative path can never escape the vault.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

/// Files larger than this are rejected by text-read operations.
pub const MAX_TEXT_FILE_SIZE: u64 = 10 * 1024 * 1024; // 10 MiB

/// Files larger than this are rejected by binary read/write operations.
pub const MAX_BINARY_FILE_SIZE: u64 = 100 * 1024 * 1024; // 100 MiB

/// Flat tree node matching Jasper's `VAULT` shape (`{ kind, name, rel_path, depth }`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileNode {
    pub kind: &'static str, // "file" | "folder"
    pub name: String,
    pub rel_path: String, // forward-slashed, relative to the vault root
    pub depth: usize,     // 0 = top level
}

/// Errors from vault operations.
///
/// Serializable so frontends receive a structured `{ code, message }`.
#[derive(Debug, thiserror::Error, Serialize, PartialEq, Eq)]
#[serde(tag = "code", content = "message")]
pub enum VaultError {
    #[error("no vault is open")]
    NoVault,
    #[error("path escapes the vault")]
    OutsideVault,
    #[error("invalid path: {0}")]
    InvalidPath(String),
    #[error("not found")]
    NotFound,
    #[error("already exists")]
    AlreadyExists,
    /// A save was refused: the file no longer holds what the edit started from.
    #[error("the file changed on disk")]
    Changed,
    #[error("io error: {0}")]
    Io(String),
    #[error("bases: {0}")]
    Bases(String),
}

impl From<std::io::Error> for VaultError {
    fn from(e: std::io::Error) -> Self {
        VaultError::Io(e.to_string())
    }
}

/// Reserved DOS device names (case-insensitive). These names target system
/// devices even with extensions (`CON.txt`, `CON.tar.gz`, `NUL.md`, `COM1.log`).
/// `CONIN$`/`CONOUT$` and the superscript-digit ports (`COM¹`) open devices
/// too.
const RESERVED_DOS_NAMES: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "CONIN$",
    "CONOUT$",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

/// Pure lexical validation for a vault-relative path (no filesystem access).
///
/// Rejects empty paths, NUL bytes, leading `/` or `\`, backslash separators,
/// empty/`.`/`..` segments, and Windows filename hazards in every component.
pub fn validate_vault_rel_path(rel: &str) -> Result<(), VaultError> {
    if rel.is_empty() {
        return Err(VaultError::InvalidPath("empty path".into()));
    }
    if rel.contains('\0') {
        return Err(VaultError::InvalidPath("path contains NUL byte".into()));
    }
    if rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\\') {
        return Err(VaultError::InvalidPath(
            "absolute path or backslash separator not allowed".into(),
        ));
    }
    for component in rel.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(VaultError::InvalidPath(format!(
                "invalid path segment `{component}`"
            )));
        }
        validate_component_name(OsStr::new(component))?;
    }
    Ok(())
}

/// Resolve a caller-supplied *relative* path to an absolute path proven to live
/// inside `root`. `root` MUST already be canonical.
///
/// Accepts a not-yet-existing leaf (for create/write) by canonicalizing its
/// parent instead.
///
/// ## TOCTOU caveat
/// Canonicalizes then returns `PathBuf`; a concurrent symlink swap between this
/// check and open/read/write is an accepted residual risk for a local-first
/// desktop app.
///
/// A path that names no entry (`""`, `"."`) is refused: it would resolve to the
/// root itself, and a delete or rename on it would act on the whole vault. Use
/// [`resolve_dir_in_vault`] where the root is a valid answer (a target folder).
pub fn resolve_in_vault(root: &Path, rel: &str) -> Result<PathBuf, VaultError> {
    resolve_checked(root, rel, false)
}

/// Like [`resolve_in_vault`], but `""` or `"."` resolves to `root`. Only for
/// callers that take a destination folder, never for one that deletes,
/// renames or writes the resolved path itself.
pub fn resolve_dir_in_vault(root: &Path, rel: &str) -> Result<PathBuf, VaultError> {
    resolve_checked(root, rel, true)
}

fn resolve_checked(root: &Path, rel: &str, allow_root: bool) -> Result<PathBuf, VaultError> {
    let rel_path = Path::new(rel);

    if rel_path.is_absolute() {
        return Err(VaultError::InvalidPath("absolute path not allowed".into()));
    }
    let mut names_entry = false;
    for comp in rel_path.components() {
        match comp {
            Component::Normal(s) => {
                validate_component_name(s)?;
                names_entry = true;
            }
            Component::CurDir => {}
            _ => return Err(VaultError::InvalidPath("path traversal not allowed".into())),
        }
    }
    if !names_entry {
        if allow_root {
            return Ok(root.to_path_buf());
        }
        return Err(VaultError::InvalidPath("path names the vault root".into()));
    }

    let joined = root.join(rel_path);
    let canonical = match joined.canonicalize() {
        Ok(p) => p,
        Err(_) => {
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
    // A hidden folder (`.jasper`, `.trash`) is reached only by naming it.
    // Windows canonicalization expands 8.3 short names, so `JASPER~1/plugins`
    // shows up here as `.jasper/plugins`; a symlink into one does the same.
    if !has_hidden_component(rel_path) {
        let inside = canonical.strip_prefix(root).unwrap_or(Path::new(""));
        if has_hidden_component(inside) {
            return Err(VaultError::OutsideVault);
        }
    }
    Ok(canonical)
}

fn has_hidden_component(p: &Path) -> bool {
    p.components().any(|c| match c {
        Component::Normal(s) => s.to_string_lossy().starts_with('.'),
        _ => false,
    })
}

/// Validate a single path-component name against Windows filename hazards.
/// Rejects reserved DOS device names (case-insensitive, checking the stem
/// before the *first* dot so `CON.tar.gz` is caught as well as `CON.txt`),
/// NTFS Alternate Data Stream separators (`:`), and trailing dots or spaces.
pub fn validate_component_name(comp: &OsStr) -> Result<(), VaultError> {
    let Some(s) = comp.to_str() else {
        return Ok(());
    };

    if s.contains(':') {
        return Err(VaultError::InvalidPath(format!(
            "invalid character ':' in path component: {s}"
        )));
    }

    if s.ends_with('.') || s.ends_with(' ') {
        return Err(VaultError::InvalidPath(format!(
            "trailing dot or space in path component: {s}"
        )));
    }

    // Check stem before the first dot so multi-extension names (`CON.tar.gz`)
    // are also blocked.
    let stem = s.split('.').next().unwrap_or("");
    let upper = stem.to_ascii_uppercase();
    if RESERVED_DOS_NAMES.contains(&upper.as_str()) {
        return Err(VaultError::InvalidPath(format!(
            "reserved device name: {s}"
        )));
    }

    Ok(())
}

/// [`validate_component_name`] for a name about to be given to a new file or
/// folder. Also refuses U+0001 to U+001F, which Windows allows in no name.
///
/// Not part of [`validate_component_name`]: [`resolve_in_vault`] runs that one
/// for reads, deletes and the old name of a rename too, and files with such
/// names exist (macOS keeps a folder's custom icon in `Icon\r`). Those must
/// stay in reach, or they could not even be renamed.
pub fn validate_new_name(name: &OsStr) -> Result<(), VaultError> {
    validate_component_name(name)?;
    let s = name.to_string_lossy();
    if s.chars().any(|c| c < ' ') {
        // Escaped: the message is shown to the user.
        return Err(VaultError::InvalidPath(format!(
            "control character in name: {s:?}"
        )));
    }
    Ok(())
}

/// [`validate_new_name`] for every name that creating `rel` would add: its own,
/// and those of the folders above it that do not exist yet.
pub fn validate_new_path(root: &Path, rel: &str) -> Result<(), VaultError> {
    let rel = Path::new(rel);
    for (depth, path) in rel.ancestors().enumerate() {
        let Some(name) = path.file_name() else {
            continue;
        };
        if depth == 0 || !root.join(path).exists() {
            validate_new_name(name)?;
        }
    }
    Ok(())
}

/// Create any missing parent directories for a vault-relative `rel`.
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
    let abs_parent = root.join(parent);
    // Check the nearest existing ancestor before creating anything: a symlinked
    // folder inside the vault must not get new folders made at its target.
    let existing = abs_parent
        .ancestors()
        .find(|p| p.exists())
        .ok_or(VaultError::OutsideVault)?;
    if !existing.canonicalize()?.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    std::fs::create_dir_all(&abs_parent).map_err(|e| VaultError::Io(e.to_string()))?;
    if !abs_parent.canonicalize()?.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    Ok(())
}

/// An app-owned folder (`.jasper`) that exists in any form must resolve
/// inside the vault. Writers join `root/.jasper/...` directly, so a planted
/// symlink out of the vault (synced folders and git remotes carry symlinks)
/// would send every config write to its target. A link that points nowhere
/// is refused as well: creating its target would make it live. Missing is
/// fine, the app creates a real folder.
pub fn ensure_app_dir_contained(root: &Path, rel: &str) -> Result<(), VaultError> {
    let dir = root.join(rel);
    if std::fs::symlink_metadata(&dir).is_err() {
        return Ok(());
    }
    match dir.canonicalize() {
        Ok(canon) if canon.starts_with(root) => Ok(()),
        _ => Err(VaultError::OutsideVault),
    }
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

/// Trojan-Source bidirectional overrides, embeddings, and isolates
/// (`U+202A..=U+202E`, `U+2066..=U+2069`).
pub fn is_bidi_override(ch: char) -> bool {
    matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Invisible directional marks (`U+061C` ALM, `U+200E` LRM, `U+200F` RLM).
/// Legitimate in RTL prose, stripped in filenames/URIs/identifiers.
pub fn is_bidi_directional_mark(ch: char) -> bool {
    matches!(ch, '\u{061C}' | '\u{200E}' | '\u{200F}')
}

/// Caller-supplied text for a native confirm dialog, as one plain line: no direction overrides or marks
/// (U+202E can make `moc.live` read as `evil.com`), no zero-width
/// characters, and every line break or control character becomes a space,
/// so the text cannot start a paragraph of its own in the dialog.
pub fn single_line_display(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if is_bidi_override(ch)
            || is_bidi_directional_mark(ch)
            || matches!(ch, '\u{200B}'..='\u{200D}' | '\u{FEFF}')
        {
            continue;
        }
        let ch = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{85}') {
            ' '
        } else {
            ch
        };
        if !(ch.is_whitespace() && out.ends_with(char::is_whitespace)) {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Strips Trojan-Source BiDi overrides/isolates and unsafe control characters
/// from prose while preserving legitimate RTL directional marks (`LRM`/`RLM`/`ALM`).
pub fn sanitize_prose_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if is_bidi_override(ch) || (ch.is_control() && ch != '\t' && ch != '\n') {
            continue;
        }
        out.push(ch);
    }
    out
}

/// Strips all BiDi overrides/marks and unsafe control characters from
/// identifiers, filenames, URIs, and code headers.
pub fn sanitize_identifier_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if is_bidi_override(ch)
            || is_bidi_directional_mark(ch)
            || (ch.is_control() && ch != '\t' && ch != '\n')
        {
            continue;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
