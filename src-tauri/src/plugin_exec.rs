//! Capability-gated subprocess runner for plugins (`child_process`, `jasper.exec`).
//!
//! Security invariants (see `docs/PLUGIN_PERMISSIONS.md` §5):
//! - Binaries are resolved by Rust and pinned by canonical path; a binary
//!   inside the open vault is REFUSED so a synced vault cannot supply code.
//! - No implicit shell: `exec()` / `shell: true` and known shells/interpreters
//!   classify as [`ExecLevel::ShellOrInterpreter`] (Level 4, stronger warning).
//! - Working directory stays strictly inside the vault root.
//! - Environment starts empty (`env_clear()`) with a strict allowlist; loader
//!   and injection variables (`LD_*`, `DYLD_*`, `NODE_OPTIONS`, `GIT_SSH_COMMAND`,
//!   etc.) are dropped from both inherited and plugin-supplied env maps.
//! - Process count, argument count/size, output size, and runtime are capped.
//! - Process trees are killed on disable, revoke, vault close, or quit.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::plugin_exec_proc::{kill_trees, ProcHandle};
use crate::plugin_tokens::WorkerIdentity;

pub const MAX_RUNNING_PROCS: usize = 8;
pub const MAX_ARGS: usize = 256;
pub const MAX_ARG_BYTES: usize = 32 * 1024;
pub const MAX_TOTAL_ARGS_BYTES: usize = 256 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_STDIN_CHUNK: usize = 1024 * 1024;
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const MAX_TIMEOUT_SECS: u64 = 600;
pub const MAX_RECENT_RUNS: usize = 50;
pub const MAX_DENIALS: u32 = 3;

const INHERIT_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "TMP",
    "TEMP",
    "TMPDIR",
    "APPDATA",
    "LOCALAPPDATA",
    "SYSTEMROOT",
    "WINDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "DEVELOPER_DIR",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
];

const BLOCKED_EXTRA_EXACT: &[&str] = &[
    "NODE_OPTIONS",
    "NODE_EXTRA_CA_CERTS",
    "RUBYOPT",
    "PERL5OPT",
    "BASH_ENV",
    "ENV",
    "ZDOTDIR",
    "IFS",
    "PROMPT_COMMAND",
    "GIT_SSH_COMMAND",
    "GIT_EXEC_PATH",
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
    "PATH",
    "HOME",
    "USERPROFILE",
];

const LEVEL4_PROGRAMS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "csh",
    "tcsh",
    "ksh",
    "cmd",
    "powershell",
    "pwsh",
    "node",
    "deno",
    "bun",
    "python",
    "python2",
    "python3",
    "ruby",
    "perl",
    "php",
    "lua",
    "osascript",
    "wscript",
    "cscript",
    "claude",
    "codex",
    "opencode",
    "grok",
    "env",
    "xargs",
    "find",
    "awk",
    "sed",
];

/// Listed only after the mild question could already have saved their bare
/// path, so that path must not count as full access (see `grant_key`). A name
/// added to [`LEVEL4_PROGRAMS`] goes here too.
const LISTED_LATER: &[&str] = &["opencode", "grok"];

#[cfg(unix)]
const FALLBACK_BIN_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecLevel {
    /// Level 3: one named non-shell executable (e.g., `git`).
    Program,
    /// Level 4: shell, interpreter, or AI agent (full access to computer).
    ShellOrInterpreter,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecSpawnRequest {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub shell: bool,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningProcInfo {
    pub proc_id: String,
    pub plugin_id: String,
    pub program: String,
    pub args_preview: String,
    pub pid: u32,
    pub started_at_ms: u64,
    pub level: ExecLevel,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRunInfo {
    pub plugin_id: String,
    pub program: String,
    pub args_preview: String,
    pub exit_code: Option<i32>,
    pub started_at_ms: u64,
    pub ended_at_ms: u64,
    pub level: ExecLevel,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn validate_args(args: &[String]) -> Result<(), String> {
    if args.len() > MAX_ARGS {
        return Err(format!("too many arguments (max {MAX_ARGS})"));
    }
    let mut total = 0usize;
    for a in args {
        if a.contains('\0') {
            return Err("argument contains NUL byte".to_owned());
        }
        if a.len() > MAX_ARG_BYTES {
            return Err(format!(
                "argument exceeds max length ({MAX_ARG_BYTES} bytes)"
            ));
        }
        total = total.saturating_add(a.len());
        if total > MAX_TOTAL_ARGS_BYTES {
            return Err(format!(
                "total arguments exceed max size ({MAX_TOTAL_ARGS_BYTES} bytes)"
            ));
        }
    }
    Ok(())
}

pub fn clamp_timeout(timeout_ms: Option<u64>) -> Duration {
    let secs = timeout_ms
        .map(|ms| ms.div_ceil(1000))
        .unwrap_or(DEFAULT_TIMEOUT_SECS)
        .clamp(1, MAX_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

pub fn args_preview(args: &[String]) -> String {
    let joined = args.join(" ");
    let clean = jasper_core::security::single_line_display(&joined);
    if clean.chars().count() <= 160 {
        clean
    } else {
        let cut: String = clean.chars().take(160).collect();
        format!("{cut}…")
    }
}

fn file_name_lower(path: &Path) -> String {
    let full = path.to_string_lossy();
    full.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The file's name is a script or one of [`LEVEL4_PROGRAMS`], spelled exactly.
fn is_listed(path: &Path) -> bool {
    let name = file_name_lower(path);
    [".cmd", ".bat", ".ps1", ".vbs", ".js"]
        .iter()
        .any(|ext| name.ends_with(ext))
        || LEVEL4_PROGRAMS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

/// A listed program under its versioned name (`python3.15`, `node-22`,
/// `python3.13-intel64`), or a file named after nothing but its version
/// (`claude/versions/2.1.355`), which says nothing about what it is. Without
/// this, asking for the file behind `python3` by its own name got the mild
/// question.
fn is_versioned(path: &Path) -> bool {
    let name = file_name_lower(path);
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    let starts_with_digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
    let bare = stem.strip_prefix('v').unwrap_or(stem);
    if starts_with_digit(bare) && bare.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return true;
    }
    LEVEL4_PROGRAMS.iter().any(|program| {
        stem.strip_prefix(program)
            .map(|rest| rest.strip_prefix(['-', '_', '@']).unwrap_or(rest))
            .is_some_and(starts_with_digit)
    })
}

pub fn classify_program(path: &Path, shell_flag: bool) -> ExecLevel {
    if shell_flag || is_listed(path) || is_versioned(path) {
        ExecLevel::ShellOrInterpreter
    } else {
        ExecLevel::Program
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

fn is_bare_name(program: &str) -> bool {
    !program.contains(['/', '\\'])
}

fn find_candidate(program: &str) -> Option<PathBuf> {
    if !is_bare_name(program) {
        let p = PathBuf::from(program);
        return is_executable_file(&p).then_some(p);
    }
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    #[cfg(unix)]
    let mut dirs = dirs;
    #[cfg(unix)]
    for extra in FALLBACK_BIN_DIRS {
        let p = PathBuf::from(extra);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    for dir in dirs {
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        for ext in [".exe", ".cmd", ".bat"] {
            let with_ext = dir.join(format!("{program}{ext}"));
            if is_executable_file(&with_ext) {
                return Some(with_ext);
            }
        }
    }
    None
}

/// What a plugin's program name stands for on this machine.
#[derive(Debug, Clone)]
pub struct ResolvedProgram {
    /// The file that is run, checked against the vault and granted.
    pub canon: PathBuf,
    pub level: ExecLevel,
    /// The link it was found under (`~/.cargo/bin/cargo`, a link to `rustup`).
    /// Multi-call programs choose their tool by this name.
    pub link: Option<PathBuf>,
    /// Asked for by name alone and found on PATH, not by a path the plugin chose.
    pub by_name: bool,
}

impl ResolvedProgram {
    /// What a grant or a refusal is saved under: the canonical path. When that
    /// path's own name is not a listed shell or interpreter, the reason for the
    /// full-access question is part of it: allowing `volta-shim (started as
    /// yarn)` must not allow `node`, a link to the same file, and a grant saved
    /// for `python3.15` after the mild question must not count as full access.
    pub fn grant_key(&self) -> String {
        let canon = self.canon.to_string_lossy();
        let name = file_name_lower(&self.canon);
        let listed_later = LISTED_LATER.contains(&name.strip_suffix(".exe").unwrap_or(&name));
        if self.level == ExecLevel::Program || (is_listed(&self.canon) && !listed_later) {
            return canon.into_owned();
        }
        match self.link.as_deref().and_then(Path::file_name) {
            Some(name) => format!("{canon} (started as {})", name.to_string_lossy()),
            None => format!("{canon} (full access)"),
        }
    }

    /// Whether a worker plugin's declared `permissions.exec` covers this. The
    /// file's own name counts, and so does the name it has on PATH (`python3`
    /// for `python3.15`). A path the plugin passed gives no name: it could be
    /// any link called `git`.
    pub fn allowed_by(&self, worker: &WorkerIdentity) -> bool {
        let path_name = self.link.as_deref().filter(|_| self.by_name);
        worker.allows_exec(&self.canon) || path_name.is_some_and(|l| worker.allows_exec(l))
    }
}

/// The link `found` names, or `None` when it is the file itself. A link inside
/// the vault gives no name: some interpreters load files from beside it.
#[cfg(unix)]
fn link_path(found: &Path, canon: &Path, canon_vault: &Path) -> Option<PathBuf> {
    let link = std::fs::canonicalize(found.parent()?)
        .ok()?
        .join(found.file_name()?);
    (link != canon && !link.starts_with(canon_vault)).then_some(link)
}

#[cfg(not(unix))]
fn link_path(_found: &Path, _canon: &Path, _canon_vault: &Path) -> Option<PathBuf> {
    None // no argv[0] of its own on Windows
}

/// Resolve `program` to a canonical executable strictly OUTSIDE `vault_root`.
pub fn resolve_program(
    program: &str,
    vault_root: &Path,
    shell_flag: bool,
) -> Result<ResolvedProgram, String> {
    if program.is_empty() || program.contains('\0') || program.chars().any(|c| c.is_control()) {
        return Err("invalid program name".to_owned());
    }
    let target = if shell_flag {
        #[cfg(unix)]
        {
            "/bin/sh".to_owned()
        }
        #[cfg(windows)]
        {
            std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_owned())
        }
    } else {
        program.to_owned()
    };
    let found = find_candidate(&target).ok_or_else(|| format!("program not found: {target}"))?;
    let canon = std::fs::canonicalize(&found)
        .map_err(|e| format!("cannot resolve program {target}: {e}"))?;
    if !is_executable_file(&canon) {
        return Err(format!("program is not an executable file: {target}"));
    }
    let canon_vault =
        std::fs::canonicalize(vault_root).unwrap_or_else(|_| vault_root.to_path_buf());
    if canon.starts_with(&canon_vault) {
        return Err("refusing to run an executable located inside the vault".to_owned());
    }
    let link = link_path(&found, &canon, &canon_vault);
    // It acts as the name it was found under says, so that can only raise the level.
    let is_shell = |p: &Path| classify_program(p, shell_flag) == ExecLevel::ShellOrInterpreter;
    let level = if is_shell(&canon) || is_shell(&found) {
        ExecLevel::ShellOrInterpreter
    } else {
        ExecLevel::Program
    };
    Ok(ResolvedProgram {
        canon,
        level,
        link,
        by_name: is_bare_name(&target),
    })
}

/// The command for a resolved program. It runs the canonical file that was
/// checked, never the link (which could be swapped after the check), but under
/// the link's name.
pub fn program_command(program: &ResolvedProgram) -> Command {
    let mut cmd = Command::new(&program.canon);
    #[cfg(unix)]
    if let Some(link) = &program.link {
        use std::os::unix::process::CommandExt;
        cmd.arg0(link);
    }
    configure_process_group(&mut cmd);
    cmd
}

/// Resolve working directory strictly inside `vault_root`.
pub fn resolve_cwd(vault_root: &Path, cwd: Option<&str>) -> Result<PathBuf, String> {
    let canon_vault =
        std::fs::canonicalize(vault_root).map_err(|e| format!("invalid vault root: {e}"))?;
    let Some(raw) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(canon_vault);
    };
    let p = Path::new(raw);
    let rel = if p.is_absolute() {
        let canon = std::fs::canonicalize(p)
            .map_err(|_| "working directory must exist inside the vault".to_owned())?;
        if !canon.starts_with(&canon_vault) {
            return Err("working directory must stay inside the vault".to_owned());
        }
        if !canon.is_dir() {
            return Err("working directory is not a folder".to_owned());
        }
        return Ok(canon);
    } else {
        raw.replace('\\', "/")
    };
    let resolved = crate::security::resolve_in_vault(&canon_vault, &rel)
        .map_err(|e| format!("invalid working directory: {e}"))?;
    if !resolved.is_dir() {
        return Err("working directory is not a folder".to_owned());
    }
    Ok(resolved)
}

fn is_blocked_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.starts_with("PYTHON")
        || BLOCKED_EXTRA_EXACT.iter().any(|b| *b == upper)
}

pub fn build_sanitized_env(extra: Option<&BTreeMap<String, String>>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for key in INHERIT_ENV {
        if let Ok(val) = std::env::var(key) {
            env.insert((*key).to_owned(), val);
        }
    }
    if let Some(map) = extra {
        for (k, v) in map {
            if k.is_empty()
                || k.contains('\0')
                || k.contains('=')
                || v.contains('\0')
                || is_blocked_env_key(k)
            {
                continue;
            }
            env.insert(k.clone(), v.clone());
        }
    }
    env
}

/// Configure `cmd` in its own process group so stopping kills child processes too.
pub fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn setpgid(pid: i32, pgid: i32) -> i32;
        }
        unsafe {
            cmd.pre_exec(|| {
                if setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP
    }
}

struct RunningProc {
    info: RunningProcInfo,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    proc: ProcHandle,
}

#[derive(Default)]
struct ExecState {
    running: HashMap<String, RunningProc>,
    recent: VecDeque<RecentRunInfo>,
    denials: HashMap<(String, String), u32>,
    /// Set by `stop_all`: the vault closed, nothing may start any more.
    closed: bool,
}

/// Per-vault subprocess registry. Replaced on teardown (after `stop_all`).
#[derive(Default)]
pub struct ExecSession(Mutex<ExecState>);

impl ExecSession {
    fn state(&self) -> MutexGuard<'_, ExecState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_denied(&self, plugin_id: &str, canon_path: &str) -> bool {
        self.state()
            .denials
            .get(&(plugin_id.to_owned(), canon_path.to_owned()))
            .is_some_and(|&n| n >= MAX_DENIALS)
    }

    pub fn record_denial(&self, plugin_id: &str, canon_path: &str) {
        let mut s = self.state();
        let entry = s
            .denials
            .entry((plugin_id.to_owned(), canon_path.to_owned()))
            .or_default();
        *entry = entry.saturating_add(1);
    }

    pub fn can_spawn(&self) -> bool {
        self.state().running.len() < MAX_RUNNING_PROCS
    }

    /// Track a started process. The cap and "vault closed" are checked here,
    /// in one step with the insert: starting takes a while (a dialog, the
    /// spawn itself), so an earlier check says nothing about now. A refused
    /// process is killed.
    pub fn register(
        &self,
        info: RunningProcInfo,
        stdin: Option<ChildStdin>,
        child: Child,
    ) -> Result<ProcHandle, String> {
        let proc = ProcHandle::new(child);
        let refused = {
            let mut s = self.state();
            if s.closed {
                "the vault was closed"
            } else if s.running.len() >= MAX_RUNNING_PROCS {
                "too many running plugin processes"
            } else {
                s.running.insert(
                    info.proc_id.clone(),
                    RunningProc {
                        info,
                        stdin: Arc::new(Mutex::new(stdin)),
                        proc: proc.clone(),
                    },
                );
                return Ok(proc);
            }
        };
        kill_trees(&[proc]);
        Err(refused.to_owned())
    }

    pub fn write_stdin(&self, proc_id: &str, data: &[u8], close: bool) -> Result<(), String> {
        if data.len() > MAX_STDIN_CHUNK {
            return Err(format!("stdin chunk exceeds max ({MAX_STDIN_CHUNK} bytes)"));
        }
        let stdin_arc = self
            .state()
            .running
            .get(proc_id)
            .map(|p| Arc::clone(&p.stdin))
            .ok_or_else(|| "process not found".to_owned())?;
        let mut guard = stdin_arc.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(stdin) = guard.as_mut() {
            if !data.is_empty() {
                stdin
                    .write_all(data)
                    .map_err(|e| format!("stdin write failed: {e}"))?;
                let _ = stdin.flush();
            }
        }
        if close {
            *guard = None;
        }
        Ok(())
    }

    pub fn finish(&self, proc_id: &str, exit_code: Option<i32>) {
        let mut s = self.state();
        if let Some(proc) = s.running.remove(proc_id) {
            s.recent.push_front(RecentRunInfo {
                plugin_id: proc.info.plugin_id,
                program: proc.info.program,
                args_preview: proc.info.args_preview,
                exit_code,
                started_at_ms: proc.info.started_at_ms,
                ended_at_ms: now_ms(),
                level: proc.info.level,
            });
            while s.recent.len() > MAX_RECENT_RUNS {
                s.recent.pop_back();
            }
        }
    }

    fn matching(&self, pred: impl Fn(&RunningProcInfo) -> bool) -> Vec<ProcHandle> {
        self.state()
            .running
            .values()
            .filter(|p| pred(&p.info))
            .map(|p| p.proc.clone())
            .collect()
    }

    pub fn kill(&self, proc_id: &str) -> bool {
        let procs = self.matching(|p| p.proc_id == proc_id);
        kill_trees(&procs);
        !procs.is_empty()
    }

    pub fn stop_plugin(&self, plugin_id: &str) {
        kill_trees(&self.matching(|p| p.plugin_id == plugin_id));
    }

    pub fn stop_matching(&self, plugin_id: &str, program_path: &str) {
        kill_trees(&self.matching(|p| p.plugin_id == plugin_id && p.program == program_path));
    }

    /// Stop everything for good; a later [`Self::register`] is refused.
    pub fn stop_all(&self) {
        self.state().closed = true;
        kill_trees(&self.matching(|_| true));
    }

    pub fn running_list(&self) -> Vec<RunningProcInfo> {
        self.state()
            .running
            .values()
            .map(|p| p.info.clone())
            .collect()
    }

    pub fn recent_list(&self) -> Vec<RecentRunInfo> {
        self.state().recent.iter().cloned().collect()
    }
}

#[cfg(test)]
#[path = "plugin_exec_tests.rs"]
mod tests;
