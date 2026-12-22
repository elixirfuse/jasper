//! Vault-mutating / vault-reading CLI verbs (`create`, `append`, `prepend`,
//! `rename`, `move`, `property:set`, `base:views`, `files`, `help`).
//!
//! Pure core: parsing is I/O-free; [`execute_op`] does its file work against a
//! `root` and is run by `cli_server::ops_exec` INSIDE the serialized mutation
//! worker after the echo-suppression entries for [`op_paths`] are recorded
//! (same ordering as the GUI commands). Every path goes through
//! `resolve_in_vault`; writes never follow a path outside the vault.

use std::path::Path;

use crate::bases::frontmatter_set::set_frontmatter_value;
use crate::{fsio, metadata, VaultError};

pub use super::ops_insert::insert_text;

/// Usage text returned by `jasper help` and on a malformed verb.
pub const CLI_HELP: &str = "\
usage: jasper [vault=<id|name>] <verb> [key=value ...]
  file=<path>                      open a file
  search=\"<query>\"                 open search with a query
  <command-id>                     run an allowlisted command
  create path=<p> [content=<t>] [template=<t>]
  append path=<p> content=<t> [heading=<h>] [raw]
  prepend path=<p> content=<t> [heading=<h>] [raw]
  rename path=<p> name=<new name>
  move path=<p> to=<folder/ or new path>
  property:set path=<p> key=<k> value=<v>
  base:views file=<p.base>
  files [ext=md]
  <daily|weekly|monthly|quarterly>:path [date=YYYY-MM-DD]
  <daily|weekly|monthly|quarterly>:read [date=YYYY-MM-DD]
  <daily|weekly|monthly|quarterly>:append content=<t> [date=YYYY-MM-DD] [heading=<h>] [raw]
  <daily|weekly|monthly|quarterly>:prepend content=<t> [date=YYYY-MM-DD] [heading=<h>] [raw]
  publish:site
  publish:status [new|changed|deleted] [total]
  publish:list [total]
  publish:add [file=<name>|path=<p>|changed]
  publish:remove [file=<name>|path=<p>]
  publish:open [file=<name>|path=<p>]
  help
Writes target the vault open in Jasper. Without `raw`, \\n and \\t in
content are decoded and newlines are added so text lands on its own lines.";

/// A parsed vault verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultOp {
    /// `help`, or a parse error message (always followed by the usage text).
    Usage(String),
    Create {
        path: String,
        content: Option<String>,
        template: Option<String>,
    },
    Insert {
        path: String,
        content: String,
        heading: Option<String>,
        raw: bool,
        prepend: bool,
    },
    Rename {
        path: String,
        name: String,
    },
    Move {
        path: String,
        to: String,
    },
    PropertySet {
        path: String,
        key: String,
        value: String,
    },
    BaseViews {
        file: String,
    },
    Files {
        ext: Option<String>,
    },
    PublishSite,
    PublishStatus {
        new: bool,
        changed: bool,
        deleted: bool,
        total: bool,
    },
    PublishList {
        total: bool,
    },
    PublishAdd {
        file: Option<String>,
        path: Option<String>,
        changed: bool,
    },
    PublishRemove {
        file: Option<String>,
        path: Option<String>,
    },
    PublishOpen {
        file: Option<String>,
        path: Option<String>,
    },
    PeriodicPath {
        period: crate::periodic_notes::Period,
        date: Option<String>,
    },
    PeriodicRead {
        period: crate::periodic_notes::Period,
        date: Option<String>,
    },
    PeriodicInsert {
        period: crate::periodic_notes::Period,
        date: Option<String>,
        content: String,
        heading: Option<String>,
        raw: bool,
        prepend: bool,
    },
}

impl VaultOp {
    /// True for verbs that change the vault (run through the mutation worker).
    pub fn is_write(&self) -> bool {
        !matches!(
            self,
            VaultOp::Usage(_)
                | VaultOp::BaseViews { .. }
                | VaultOp::Files { .. }
                | VaultOp::PublishSite
                | VaultOp::PublishStatus { .. }
                | VaultOp::PublishList { .. }
                | VaultOp::PublishAdd { .. }
                | VaultOp::PublishRemove { .. }
                | VaultOp::PublishOpen { .. }
                | VaultOp::PeriodicPath { .. }
                | VaultOp::PeriodicRead { .. }
        )
    }
}

const VERBS: &[&str] = &[
    "create",
    "append",
    "prepend",
    "rename",
    "move",
    "property:set",
    "base:views",
    "files",
    "publish:site",
    "publish:status",
    "publish:list",
    "publish:add",
    "publish:remove",
    "publish:open",
    "daily:path",
    "daily:read",
    "daily:append",
    "daily:prepend",
    "weekly:path",
    "weekly:read",
    "weekly:append",
    "weekly:prepend",
    "monthly:path",
    "monthly:read",
    "monthly:append",
    "monthly:prepend",
    "quarterly:path",
    "quarterly:read",
    "quarterly:append",
    "quarterly:prepend",
    "help",
];

/// Parse verb tokens (quotes already stripped, `vault=` already peeled). Returns
/// `None` when the first token is not one of [`VERBS`].
pub fn parse_op(toks: &[String]) -> Option<VaultOp> {
    let verb = toks.first()?.as_str();
    if !VERBS.contains(&verb) {
        return None;
    }
    let get = |k: &str| {
        toks[1..].iter().find_map(|t| {
            t.split_once('=')
                .filter(|(key, _)| *key == k)
                .map(|(_, v)| unquote(v))
        })
    };
    let flag = |k: &str| toks[1..].iter().any(|t| t == k);
    let need = |k: &str| get(k).filter(|v| !v.is_empty()).ok_or_else(|| k.to_owned());
    let built: Result<VaultOp, String> = (|| {
        Ok(match verb {
            "help" => VaultOp::Usage(CLI_HELP.to_owned()),
            "create" => VaultOp::Create {
                path: need("path")?,
                content: get("content"),
                template: get("template").filter(|t| !t.is_empty()),
            },
            "append" | "prepend" => VaultOp::Insert {
                path: need("path")?,
                content: get("content").ok_or("content")?,
                heading: get("heading").filter(|h| !h.is_empty()),
                raw: flag("raw"),
                prepend: verb == "prepend",
            },
            "rename" => VaultOp::Rename {
                path: need("path")?,
                name: need("name")?,
            },
            "move" => VaultOp::Move {
                path: need("path")?,
                to: get("to").ok_or("to")?,
            },
            "property:set" => VaultOp::PropertySet {
                path: need("path")?,
                key: need("key")?,
                value: get("value").ok_or("value")?,
            },
            "base:views" => VaultOp::BaseViews {
                file: need("file")?,
            },
            "publish:site" => VaultOp::PublishSite,
            "publish:status" => VaultOp::PublishStatus {
                new: flag("new"),
                changed: flag("changed"),
                deleted: flag("deleted"),
                total: flag("total"),
            },
            "publish:list" => VaultOp::PublishList {
                total: flag("total"),
            },
            "publish:add" => {
                let changed = flag("changed");
                let file = get("file").filter(|s| !s.is_empty());
                let path = get("path").filter(|s| !s.is_empty());
                if !changed && file.is_none() && path.is_none() {
                    return Err("file|path|changed".into());
                }
                VaultOp::PublishAdd {
                    file,
                    path,
                    changed,
                }
            }
            "publish:remove" => {
                let file = get("file").filter(|s| !s.is_empty());
                let path = get("path").filter(|s| !s.is_empty());
                if file.is_none() && path.is_none() {
                    return Err("file|path".into());
                }
                VaultOp::PublishRemove { file, path }
            }
            "publish:open" => VaultOp::PublishOpen {
                file: get("file").filter(|s| !s.is_empty()),
                path: get("path").filter(|s| !s.is_empty()),
            },
            v if v.contains(':') => {
                if let Some((p_str, sub)) = v.split_once(':') {
                    if let Some(period) = crate::periodic_notes::Period::parse(p_str) {
                        let date = get("date").filter(|s| !s.is_empty());
                        match sub {
                            "path" => VaultOp::PeriodicPath { period, date },
                            "read" => VaultOp::PeriodicRead { period, date },
                            "append" | "prepend" => VaultOp::PeriodicInsert {
                                period,
                                date,
                                content: get("content").ok_or("content")?,
                                heading: get("heading").filter(|h| !h.is_empty()),
                                raw: flag("raw"),
                                prepend: sub == "prepend",
                            },
                            _ => unreachable!(),
                        }
                    } else {
                        unreachable!()
                    }
                } else {
                    unreachable!()
                }
            }
            _ => VaultOp::Files {
                ext: get("ext").filter(|e| !e.is_empty()),
            },
        })
    })();
    Some(built.unwrap_or_else(|missing| {
        VaultOp::Usage(format!("error: {verb} needs {missing}=\n{CLI_HELP}"))
    }))
}

fn unquote(v: &str) -> String {
    v.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(v)
        .to_owned()
}

/// Template settings from the vault config (folder, date fmt, time fmt).
#[derive(Debug, Clone, Default)]
pub struct TemplateCfg {
    pub folder: String,
    pub date_fmt: String,
    pub time_fmt: String,
}

/// Result of an executed op.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OpResult {
    /// Reply line for the CLI caller.
    pub message: String,
    /// Files whose content changed (reindex).
    pub written: Vec<String>,
    /// `(old, new)` for rename/move (re-key the cache entry).
    pub renamed: Option<(String, String)>,
    /// Files touched by the link-rewrite pass.
    pub refs: Vec<String>,
}

fn has_ext(p: &str) -> bool {
    let leaf = p.rsplit('/').next().unwrap_or(p);
    leaf.rfind('.').is_some_and(|i| i > 0)
}

fn ext_of(p: &str) -> &str {
    let leaf = p.rsplit('/').next().unwrap_or(p);
    leaf.rfind('.')
        .filter(|i| *i > 0)
        .map(|i| &leaf[i..])
        .unwrap_or("")
}

/// Normalized create path: `.md` appended when no extension is given.
pub fn create_rel(path: &str) -> String {
    // Only trailing slashes are trimmed: a leading `/` must stay so
    // `resolve_in_vault` rejects it as absolute instead of silently re-rooting.
    let p = path.trim_end_matches('/');
    if has_ext(p) {
        p.to_owned()
    } else {
        format!("{p}.md")
    }
}

/// New path for `rename path=… name=…` (same folder; keeps the extension when
/// `name` has none). `name` must be a single path component.
pub fn rename_target(path: &str, name: &str) -> Result<String, VaultError> {
    if name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err(VaultError::InvalidPath(
            "name must not contain a path".into(),
        ));
    }
    let leaf = if has_ext(name) {
        name.to_owned()
    } else {
        format!("{name}{}", ext_of(path))
    };
    Ok(match path.rfind('/') {
        Some(i) => format!("{}/{leaf}", &path[..i]),
        None => leaf,
    })
}

/// New path for `move path=… to=…`: an existing folder, `""`, or a value
/// ending in `/` means "into that folder"; anything else is the full new path.
pub fn move_target(root: &Path, path: &str, to: &str) -> Result<String, VaultError> {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    let folder = to.trim_end_matches('/');
    let is_dir = to.is_empty()
        || to.ends_with('/')
        || crate::resolve_in_vault(root, folder).is_ok_and(|p| p.is_dir());
    Ok(if !is_dir {
        to.to_owned()
    } else if folder.is_empty() {
        leaf.to_owned()
    } else {
        format!("{folder}/{leaf}")
    })
}

/// Vault paths the op will write, known before it runs (echo suppression).
pub fn op_paths(root: &Path, op: &VaultOp) -> Result<Vec<String>, VaultError> {
    Ok(match op {
        VaultOp::Create { path, .. } => vec![create_rel(path)],
        VaultOp::Insert { path, .. } | VaultOp::PropertySet { path, .. } => vec![path.clone()],
        VaultOp::Rename { path, name } => vec![path.clone(), rename_target(path, name)?],
        VaultOp::Move { path, to } => vec![path.clone(), move_target(root, path, to)?],
        _ => Vec::new(),
    })
}

/// Decode `\n` / `\t` escapes (shells make real newlines awkward to pass).
pub(super) fn decode_escapes(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\t", "\t")
}

/// Run `op` against `root`. Call inside the mutation worker for write ops.
pub fn execute_op(root: &Path, op: &VaultOp, tpl: &TemplateCfg) -> Result<OpResult, VaultError> {
    let mut out = OpResult::default();
    match op {
        VaultOp::Usage(m) => out.message = m.clone(),
        VaultOp::Create {
            path,
            content,
            template,
        } => {
            let rel = create_rel(path);
            let mut text = String::new();
            if let Some(t) = template {
                let raw = read_template(root, t, &tpl.folder)?;
                let title = Path::new(&rel)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned());
                text = crate::commands::templates::engine::substitute_template_vars(
                    &raw,
                    title.as_deref().unwrap_or(""),
                    if tpl.date_fmt.is_empty() {
                        "YYYY-MM-DD"
                    } else {
                        &tpl.date_fmt
                    },
                    if tpl.time_fmt.is_empty() {
                        "HH:mm"
                    } else {
                        &tpl.time_fmt
                    },
                );
            }
            if let Some(c) = content {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&decode_escapes(c));
            }
            // Before any folder is made for it.
            crate::security::validate_new_path(root, &rel)?;
            crate::security::ensure_parent_dirs(root, &rel)?;
            fsio::create_note_at(root, &rel, &text, None)?;
            out.message = format!("created {rel}");
            out.written.push(rel);
        }
        VaultOp::Insert {
            path,
            content,
            heading,
            raw,
            prepend,
        } => {
            let text = fsio::read_file_at(root, path)?;
            let updated = insert_text(&text, content, heading.as_deref(), *raw, *prepend)?;
            fsio::write_file_at(root, path, &updated, None)?;
            out.message = format!(
                "{} {path}",
                if *prepend {
                    "prepended to"
                } else {
                    "appended to"
                }
            );
            out.written.push(path.clone());
        }
        VaultOp::Rename { path, .. } | VaultOp::Move { path, .. } => {
            let to = op_paths(root, op)?.pop().unwrap_or_default();
            let res = fsio::rename_at(root, path, &to)?;
            // Rename already landed: a rewrite failure is partial success,
            // reported in the reply (same contract as `RenameResultWithLinks`).
            out.message = match metadata::rewrite_links(root, &res.old_rel, &res.new_rel) {
                Ok(rep) => {
                    let failed = rep
                        .failure_message()
                        .map(|m| format!(", but {m}"))
                        .unwrap_or_default();
                    out.refs = rep.touched_files;
                    format!(
                        "moved {} -> {} ({} link(s) updated){failed}",
                        res.old_rel, res.new_rel, rep.links_touched
                    )
                }
                Err(e) => format!(
                    "moved {} -> {}, but link rewrite failed: {e:?}",
                    res.old_rel, res.new_rel
                ),
            };
            out.renamed = Some((res.old_rel, res.new_rel));
        }
        VaultOp::PropertySet { path, key, value } => {
            if !path.to_ascii_lowercase().ends_with(".md") {
                return Err(VaultError::InvalidPath(
                    "property:set needs a .md note".into(),
                ));
            }
            let text = fsio::read_file_at(root, path)?;
            let updated =
                set_frontmatter_value(&text, key, Some(value)).map_err(VaultError::Bases)?;
            if updated != text {
                fsio::write_file_at(root, path, &updated, None)?;
                out.written.push(path.clone());
            }
            out.message = format!("set {key} on {path}");
        }
        VaultOp::BaseViews { file } => {
            if !file.to_ascii_lowercase().ends_with(".base") {
                return Err(VaultError::InvalidPath(
                    "base:views needs a .base file".into(),
                ));
            }
            let schema = crate::bases::parse_base(&fsio::read_file_at(root, file)?)
                .map_err(|e| VaultError::Bases(format!("{e:?}")))?;
            out.message = schema
                .views
                .iter()
                .map(|v| v.name.clone())
                .collect::<Vec<_>>()
                .join("\n");
        }
        VaultOp::Files { ext } => {
            let want = ext
                .as_deref()
                .map(|e| format!(".{}", e.trim_start_matches('.').to_ascii_lowercase()));
            out.message = fsio::read_tree(root)?
                .into_iter()
                .filter(|n| n.kind == "file")
                .filter(|n| {
                    want.as_ref()
                        .is_none_or(|w| n.rel_path.to_ascii_lowercase().ends_with(w))
                })
                .map(|n| n.rel_path)
                .collect::<Vec<_>>()
                .join("\n");
        }
        VaultOp::PublishSite
        | VaultOp::PublishStatus { .. }
        | VaultOp::PublishList { .. }
        | VaultOp::PublishAdd { .. }
        | VaultOp::PublishRemove { .. }
        | VaultOp::PublishOpen { .. } => {
            return Err(VaultError::InvalidPath(
                "publish commands require the app session".into(),
            ));
        }
        VaultOp::PeriodicPath { .. }
        | VaultOp::PeriodicRead { .. }
        | VaultOp::PeriodicInsert { .. } => {
            let def =
                crate::periodic_notes::PeriodicNotesConfig::from_vault_config(&Default::default());
            return super::ops_periodic::execute_periodic_op(root, &def, tpl, 1, op);
        }
    }
    Ok(out)
}

fn read_template(root: &Path, t: &str, folder: &str) -> Result<String, VaultError> {
    let rel = create_rel(t);
    match fsio::read_file_at(root, &rel) {
        Err(VaultError::NotFound) if !folder.trim_matches('/').is_empty() => {
            fsio::read_file_at(root, &format!("{}/{rel}", folder.trim_matches('/')))
        }
        other => other,
    }
}
