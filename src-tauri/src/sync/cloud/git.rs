//! A private git repository as an [`ObjectStore`]: the remote that needs no
//! server beyond a git host (GitHub, GitLab, Gitea, a plain bare repository).
//!
//! The repository is a bare clone under the app config dir, driven through
//! the user's own `git` with plumbing commands only. There is no working
//! tree and nothing is checked out, so nothing in the remote can execute:
//! hooks are disabled, every transport except `https`, `ssh` and `file` is
//! refused, and prompts are off so a missing credential fails instead of
//! waiting for a terminal that is not there. Credentials come from the
//! user's existing git setup (credential helper, ssh agent).
//!
//! Writes are collected and pushed once per sync cycle ([`ObjectStore::flush`]).
//! Until then this process reads its own writes back, and they outlive it:
//! the unpushed commit is kept under `refs/jasper/pending` and pushed on the
//! next start.
//!
//! Two devices push at once now and then. The second push is rejected; its
//! writes are then replayed on top of what the first pushed and pushed
//! again. Every key has one writer, so the two trees never disagree about a
//! value. The tree operations are in [`super::git_tree`].

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::io::CLOSED;
use super::store::StoreError;

/// The tree with no entries: what an empty remote branch holds.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// A commit written but not pushed, so a crash cannot lose it.
const PENDING_REF: &str = "refs/jasper/pending";
const TIMEOUT: Duration = Duration::from_secs(60);
/// How long a push or a fetch may go without any progress. It is also all the
/// time one gets once sync was told to stop, so whoever waits for the sync
/// thread knows how long that can take.
const NETWORK_STALL: Duration = Duration::from_secs(120);
/// And how long it may take while it does make progress: the first push of a
/// large vault over a slow line takes far longer than two minutes, and one
/// that is cut off starts again from nothing.
const NETWORK_TOTAL: Duration = Duration::from_secs(60 * 60);
const PUSH_ATTEMPTS: usize = 3;
/// Command output other than object content is never longer than this.
const MAX_CAPTURE: usize = 1024 * 1024;
/// Except a list of files, which grows with the vault: one line of 100 to 200
/// bytes per object, and a first push holds two objects for every file.
const MAX_LISTING: usize = 64 * 1024 * 1024;
static SCRATCH_IDS: AtomicU64 = AtomicU64::new(0);

/// What a git command may inherit from the app's environment. It needs the
/// user's own configuration (home, proxies, certificate bundle, ssh agent)
/// and nothing that could point git at a different repository or index. Not
/// the user's language either: what git prints is read here.
const INHERIT_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "TMP",
    "TEMP",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "SSH_AUTH_SOCK",
    "DEVELOPER_DIR",
    "XDG_CONFIG_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_SSH_VARIANT",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
];

/// Where a git remote lives.
pub struct GitRemote {
    pub url: String,
    pub branch: String,
}

struct GitState {
    /// The remote branch's commit as of the last fetch; `None` when the
    /// remote branch does not exist yet.
    head: Option<String>,
    /// The pending commit whose writes are already in `pending`.
    recovered: Option<String>,
    /// Writes not pushed yet: key → blob, or `None` for a deletion.
    pending: BTreeMap<String, Option<String>>,
}

/// What a transfer that was given up on is reported as.
const TOO_SLOW: &str = "git did not finish in time";

/// How long a transfer may take. A field so that tests need not wait.
struct Patience {
    stall: Duration,
    total: Duration,
}

pub struct GitStore {
    dir: PathBuf,
    branch: String,
    remote_ref: String,
    device: String,
    state: Mutex<GitState>,
    patience: Patience,
    /// A fetch went quiet for too long, so the next ones show more.
    slow_fetch: AtomicBool,
    /// Set when the sync thread that owns this store is told to stop.
    stop: Option<Arc<AtomicBool>>,
}

/// A command that finished, successfully or not.
struct Finished {
    ok: bool,
    stdout: Vec<u8>,
    /// Standard output had more than the caller asked to keep.
    overflow: bool,
    stderr: String,
}

pub(crate) fn io(error: impl std::fmt::Display) -> StoreError {
    StoreError::Io(error.to_string())
}

impl GitStore {
    /// Open (creating on first use) the bare clone at `dir`. The address has
    /// already been validated by [`super::state::RemoteConfig::normalize`];
    /// it is checked again here, and the transport allow-list is enforced on
    /// every command regardless.
    pub fn open(dir: &Path, remote: &GitRemote, device: &str) -> Result<Self, StoreError> {
        super::state::validate_git_address(&remote.url).map_err(io)?;
        if !super::state::is_valid_branch_name(&remote.branch) {
            return Err(StoreError::InvalidKey(
                remote.branch.chars().take(60).collect(),
            ));
        }
        std::fs::create_dir_all(dir).map_err(io)?;
        let store = Self {
            dir: dir.to_path_buf(),
            branch: remote.branch.clone(),
            remote_ref: format!("refs/remotes/origin/{}", remote.branch),
            device: device.to_owned(),
            state: Mutex::new(GitState {
                head: None,
                recovered: None,
                pending: BTreeMap::new(),
            }),
            patience: Patience {
                stall: NETWORK_STALL,
                total: NETWORK_TOTAL,
            },
            slow_fetch: AtomicBool::new(false),
            stop: None,
        };
        if !dir.join("HEAD").exists() {
            store.git(&["init", "--quiet", "--bare", "."], b"", 0)?;
        }
        let fetch = format!("+refs/heads/{0}:refs/remotes/origin/{0}", remote.branch);
        for (key, value) in [
            ("remote.origin.url", remote.url.as_str()),
            ("remote.origin.fetch", fetch.as_str()),
            // Paths are keys: they must round-trip byte for byte.
            ("core.precomposeunicode", "false"),
            ("core.ignorecase", "false"),
        ] {
            store.git(&["config", key, value], b"", 0)?;
        }
        store.reload_head()?;
        Ok(store)
    }

    /// End a long transfer when `stop` is set. One that just began may still
    /// finish, so the last edits before a vault is closed get out; what was
    /// not pushed is pushed on the next start.
    pub fn until(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// The repository's state. The guard is held for one statement: a lock
    /// taken in the condition of an `if` or a `match` scrutinee lives until
    /// the whole statement ends, and any command run in its body needs it.
    fn lock(&self) -> std::sync::MutexGuard<'_, GitState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The remote branch's commit as last fetched, or `None` if there is none.
    fn reload_head(&self) -> Result<(), StoreError> {
        let spec = format!("{}^{{commit}}", self.remote_ref);
        let head = self
            .git(&["rev-parse", "--verify", "--quiet", &spec], b"", 64)
            .ok()
            .map(|out| String::from_utf8_lossy(&out).trim().to_owned())
            .filter(|head| head.len() == 40 && head.bytes().all(|b| b.is_ascii_hexdigit()));
        self.lock().head = head;
        Ok(())
    }

    /// Run a command and fail on a non-zero exit, reading `stderr` for the
    /// reason. Output longer than `cap` is refused, never truncated into
    /// something that looks whole.
    fn git(&self, args: &[&str], stdin: &[u8], cap: usize) -> Result<Vec<u8>, StoreError> {
        let finished = self.execute(args, stdin, cap, &[])?;
        if !finished.ok {
            return Err(classify(&finished.stderr));
        }
        if finished.overflow {
            return Err(StoreError::TooLarge);
        }
        Ok(finished.stdout)
    }

    /// Run a command with extra environment variables and fail unless it
    /// succeeds. Used for the temporary index a commit is built with.
    fn git_env(
        &self,
        args: &[&str],
        stdin: &[u8],
        env: &[(&str, &str)],
    ) -> Result<Vec<u8>, StoreError> {
        let finished = self.execute(args, stdin, MAX_CAPTURE, env)?;
        if !finished.ok {
            return Err(classify(&finished.stderr));
        }
        Ok(finished.stdout)
    }

    /// A `git` command in this repository: nothing but the allow-listed
    /// environment, no prompts, and the settings from [`base_args`].
    fn command(&self) -> Command {
        let mut command = Command::new(git_program());
        for setting in base_args(&self.dir) {
            command.arg("-c").arg(setting);
        }
        command.arg("-C").arg(&self.dir).env_clear();
        for (key, value) in inherit_env() {
            command.env(key, value);
        }
        // A missing credential must fail, not wait for a prompt.
        command.env("GIT_TERMINAL_PROMPT", "0");
        command.env("LC_ALL", "C");
        command
    }

    /// Run a command and return what it printed, whatever its exit status.
    fn execute(
        &self,
        args: &[&str],
        stdin: &[u8],
        cap: usize,
        env: &[(&str, &str)],
    ) -> Result<Finished, StoreError> {
        self.run(args, stdin, cap, env, |child, _| wait(child, TIMEOUT))
    }

    /// [`Self::execute`] for the two commands that use the network. They must
    /// be told to print their progress, which is what shows they are alive;
    /// it is taken out of the messages again.
    fn transfer(&self, args: &[&str], cap: usize) -> Result<Finished, StoreError> {
        let mut finished = self.run(args, b"", cap, &[], |child, errors| {
            let stop = self.stop.as_deref();
            wait_for_transfer(child, &self.patience, errors, stop)
        })?;
        finished.stderr = without_progress(&finished.stderr);
        Ok(finished)
    }

    /// Run a command, with `wait` to say when it has taken too long: it gets
    /// the process and the file its messages go to.
    fn run(
        &self,
        args: &[&str],
        stdin: &[u8],
        cap: usize,
        env: &[(&str, &str)],
        wait: impl FnOnce(&mut Child, &Path) -> Result<bool, StoreError>,
    ) -> Result<Finished, StoreError> {
        let (scratch, id) = self.scratch();
        std::fs::create_dir_all(&scratch).map_err(io)?;
        let (input_path, output, errors) = (
            scratch.join(format!("{id}.in")),
            scratch.join(format!("{id}.out")),
            scratch.join(format!("{id}.err")),
        );
        let mut file = create_new(&input_path)?;
        file.write_all(stdin).map_err(io)?;
        drop(file);
        let input = std::fs::File::open(&input_path).map_err(io)?;
        let (output_file, error_file) = (create_new(&output)?, create_new(&errors)?);
        let mut command = self.command();
        for (key, value) in env {
            command.env(key, value);
        }
        // Its own group, so that ending it ends the ssh or https helper too:
        // left alone, that one goes on uploading beside the next attempt.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command
            .args(args)
            .stdin(input)
            .stdout(Stdio::from(output_file))
            .stderr(Stdio::from(error_file))
            .spawn()
            .map_err(|e| io(format!("could not start git: {e}")))?;
        let result = wait(&mut child, &errors);
        let finished = match result {
            Err(error) => {
                for path in [&input_path, &output, &errors] {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
            Ok(ok) => {
                let stdout = read_prefix(&output, cap);
                let overflow = stdout.len() > cap;
                Finished {
                    ok,
                    overflow,
                    stdout: stdout[..cap.min(stdout.len())].to_vec(),
                    stderr: decode(read_tail(&errors, MAX_CAPTURE)),
                }
            }
        };
        for path in [input_path, output, errors] {
            let _ = std::fs::remove_file(path);
        }
        Ok(finished)
    }

    /// Where a command's input and output live while it runs, and a name
    /// no other command in this process is using.
    fn scratch(&self) -> (PathBuf, String) {
        let id = format!(
            "{}-{}",
            std::process::id(),
            SCRATCH_IDS.fetch_add(1, Ordering::Relaxed)
        );
        (self.dir.join("jasper-scratch"), id)
    }
}

/// The `git` to run: the one on the app's `PATH`, else the usual places a
/// GUI process on macOS does not have on its `PATH`.
fn git_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let from_path = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("git"))
                .find(|candidate| candidate.is_file())
        });
        from_path
            .or_else(|| {
                [
                    "/opt/homebrew/bin/git",
                    "/usr/local/bin/git",
                    "/usr/bin/git",
                ]
                .iter()
                .map(PathBuf::from)
                .find(|candidate| candidate.is_file())
            })
            .unwrap_or_else(|| PathBuf::from("git"))
    })
}

fn inherit_env() -> Vec<(OsString, OsString)> {
    INHERIT_ENV
        .iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value)))
        .collect()
}

/// Settings that hold on every command, whatever the repository's own
/// configuration says. They are what makes a bare clone safe to point at a
/// remote: nothing runs, and only the three vetted transports are spoken.
fn base_args(dir: &Path) -> Vec<String> {
    let hooks = dir.join("no-hooks");
    [
        format!("core.hooksPath={}", hooks.display()),
        "protocol.allow=never".to_owned(),
        "protocol.https.allow=always".to_owned(),
        "protocol.ssh.allow=always".to_owned(),
        "protocol.file.allow=always".to_owned(),
        "http.followRedirects=initial".to_owned(),
        "core.precomposeunicode=false".to_owned(),
        "core.ignorecase=false".to_owned(),
        "push.followTags=false".to_owned(),
    ]
    .into_iter()
    .collect()
}

fn create_new(path: &Path) -> Result<std::fs::File, StoreError> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(io)
}

/// Wait for a command, giving up after `timeout`. Returns whether it exited
/// successfully.
fn wait(child: &mut Child, timeout: Duration) -> Result<bool, StoreError> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            // Hung: a network stall or a prompt that should not exist.
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io("git did not finish in time"));
            }
            Err(e) => return Err(io(e)),
        }
    }
}

/// Wait for a push or a fetch for as long as its messages keep coming. Returns
/// whether it exited successfully.
fn wait_for_transfer(
    child: &mut Child,
    patience: &Patience,
    messages: &Path,
    stop: Option<&AtomicBool>,
) -> Result<bool, StoreError> {
    let started = Instant::now();
    let (mut printed, mut moved) = (0, started);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(io(e)),
        }
        let size = std::fs::metadata(messages).map_or(0, |meta| meta.len());
        if size != printed {
            (printed, moved) = (size, Instant::now());
        }
        let stopped = stop.is_some_and(|stop| stop.load(Ordering::SeqCst))
            && started.elapsed() >= patience.stall;
        if stopped || moved.elapsed() >= patience.stall || started.elapsed() >= patience.total {
            kill_group(child);
            return Err(io(if stopped { CLOSED } else { TOO_SLOW }));
        }
    }
}

/// End a command and everything it started.
fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        const SIGKILL: i32 = 9;
        if let Some(pid) = i32::try_from(child.id()).ok().filter(|pid| *pid > 1) {
            // SAFETY: a plain system call. The child leads a group of its own
            // and has not been waited for, so its id is not anyone else's.
            unsafe { kill(-pid, SIGKILL) };
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// What git printed, without the counting: `Writing objects:  40% (403/1000)`
/// says nothing about an error, and [`classify`] would take the number for
/// one. Also cuts out the summaries git prints between them.
fn without_progress(stderr: &str) -> String {
    let kept: Vec<&str> = stderr
        .split(['\r', '\n'])
        .filter(|line| !line.trim().is_empty() && !is_progress(line))
        .collect();
    kept.join("\n")
}

fn is_progress(line: &str) -> bool {
    let line = line.strip_prefix("remote:").unwrap_or(line).trim();
    if line.starts_with("Delta compression using")
        || (line.starts_with("Total ") && line.contains("(delta "))
    {
        return true;
    }
    // `Two words: number`, then nothing, `% (done/all)` or `, done.`.
    let Some((title, rest)) = line.split_once(": ") else {
        return false;
    };
    let rest = rest.trim_start();
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    title.contains(' ')
        && !title.ends_with("error")
        && title.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
        && after.len() < rest.len()
        && (after.is_empty() || after.starts_with(['%', ',']))
}

/// The last `cap` bytes of a file: a command that fails says why at the end.
fn read_tail(path: &Path, cap: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Ok(mut file) = std::fs::File::open(path) {
        let size = file.metadata().map_or(0, |meta| meta.len());
        let _ = file.seek(SeekFrom::Start(size.saturating_sub(cap as u64)));
        let _ = file.take(cap as u64).read_to_end(&mut bytes);
    }
    bytes
}

/// At most the first `cap + 1` bytes of a file, so a caller can tell
/// "exactly `cap`" from "more than `cap`". A file that cannot be read
/// yields nothing; the command's exit status says whether that matters.
fn read_prefix(path: &Path, cap: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Ok(mut file) = std::fs::File::open(path) {
        let _ = Read::by_ref(&mut file)
            .take(cap.saturating_add(1) as u64)
            .read_to_end(&mut bytes);
    }
    bytes
}

fn decode(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What a failed command means for the sync.
fn classify(stderr: &str) -> StoreError {
    let lower = stderr.to_ascii_lowercase();
    const CREDENTIALS: &[&str] = &[
        "authentication failed",
        "invalid username or password",
        "could not read username",
        "permission denied",
        "access denied",
        "401",
        "403",
    ];
    if CREDENTIALS.iter().any(|hint| lower.contains(hint)) {
        return StoreError::Unauthorized;
    }
    const MISSING: &[&str] = &[
        "does not appear to be a git repository",
        "repository not found",
        "not found",
    ];
    if MISSING.iter().any(|hint| lower.contains(hint)) {
        return StoreError::NotFound;
    }
    let message = stderr.trim();
    if message.is_empty() {
        io("git failed without a message")
    } else {
        io(message.chars().take(600).collect::<String>())
    }
}

/// One line of `ls-tree --long -z` output.
pub(crate) struct Entry {
    pub path: String,
    pub is_blob: bool,
    pub sha: String,
    pub size: Option<u64>,
}

/// Parse `ls-tree -z` output. Each record is
/// `mode SP kind SP sha SP size TAB path`, ended by a NUL, so any path is
/// carried as it is.
pub(crate) fn parse_entries(out: &[u8]) -> impl Iterator<Item = Entry> + '_ {
    out.split(|b| *b == 0)
        .filter(|record| !record.is_empty())
        .map(|record| {
            let (head, path) = match record.iter().position(|b| *b == b'\t') {
                Some(at) => (&record[..at], &record[at + 1..]),
                None => (record, &record[..0]),
            };
            let mut fields = head.split(|b| *b == b' ').filter(|f| !f.is_empty());
            let text = |f: &[u8]| String::from_utf8_lossy(f).into_owned();
            let (is_blob, sha, size) = match (fields.nth(1), fields.next(), fields.next()) {
                (Some(kind), Some(sha), Some(size)) => (
                    kind == b"blob",
                    text(sha),
                    std::str::from_utf8(size).ok().and_then(|s| s.parse().ok()),
                ),
                _ => (false, String::new(), None),
            };
            Entry {
                path: String::from_utf8_lossy(path).into_owned(),
                is_blob,
                sha,
                size,
            }
        })
}

#[path = "git_tree.rs"]
mod tree;

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
