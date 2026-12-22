//! Stopping and waiting for one plugin process (see [`crate::plugin_exec`]).
//!
//! The rule here: never block while holding the child lock. The thread that
//! waits for the exit and the caller that kills the process share that lock,
//! so a `wait()` under it hung both whenever the program ignored SIGTERM. The
//! caller is the main thread for "stop" buttons and for closing a vault.

use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Time a process group gets between SIGTERM and SIGKILL.
#[cfg(unix)]
const TERM_GRACE: Duration = Duration::from_millis(120);
/// How long output may stay open after the program itself has exited.
pub const OUTPUT_GRACE: Duration = Duration::from_secs(2);
/// Give up on a process that survives SIGKILL (stuck in the kernel).
const KILL_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct ProcHandle {
    pub pid: u32,
    child: Arc<Mutex<Child>>,
    killed: Arc<AtomicBool>,
}

/// How a process ended. `code` is `None` when a signal ended it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub signal: Option<String>,
    pub timed_out: bool,
}

impl ProcHandle {
    pub fn new(child: Child) -> Self {
        Self {
            pid: child.id(),
            child: Arc::new(Mutex::new(child)),
            killed: Arc::default(),
        }
    }

    fn try_wait(&self) -> Option<ExitStatus> {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        child.try_wait().ok().flatten()
    }

    /// SIGKILL the whole group, or just the program where there is none.
    fn kill_hard(&self) {
        #[cfg(unix)]
        group::signal(self.pid, group::SIGKILL);
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        // `Child` ignores this once the exit was collected.
        let _ = child.kill();
    }

    fn group_alive(&self) -> bool {
        // Collect the exit first: an uncollected one still counts as alive.
        let running = self.try_wait().is_none();
        #[cfg(unix)]
        return running || group::signal(self.pid, 0);
        #[cfg(not(unix))]
        running
    }
}

#[cfg(unix)]
mod group {
    pub const SIGTERM: i32 = 15;
    pub const SIGKILL: i32 = 9;

    /// Signal process group `pid`; false when nothing received it.
    pub fn signal(pid: u32, sig: i32) -> bool {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        match i32::try_from(pid) {
            // SAFETY: plain syscall without pointers. 0 and 1 would address
            // our own group and every process, so they are refused.
            Ok(pid) if pid > 1 => unsafe { kill(-pid, sig) == 0 },
            _ => false,
        }
    }
}

/// Stop every process and what it started: SIGTERM to all, one shared grace
/// period, then SIGKILL to what is left. Bounded, whatever they do.
pub fn kill_trees(procs: &[ProcHandle]) {
    for p in procs {
        p.killed.store(true, Ordering::SeqCst);
    }
    #[cfg(unix)]
    {
        for p in procs {
            group::signal(p.pid, group::SIGTERM);
        }
        let start = Instant::now();
        while start.elapsed() < TERM_GRACE && procs.iter().any(ProcHandle::group_alive) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    for p in procs.iter().filter(|p| p.group_alive()) {
        p.kill_hard();
    }
}

/// Poll until the process ends, killing it once `timeout` is over.
pub fn wait_for_exit(proc: &ProcHandle, timeout: Duration) -> ExitInfo {
    let start = Instant::now();
    let mut timed_out = false;
    let mut killed_at = None;
    loop {
        if let Some(status) = proc.try_wait() {
            return ExitInfo {
                code: status.code(),
                signal: signal_name(&status),
                timed_out,
            };
        }
        if proc.killed.load(Ordering::SeqCst) {
            if killed_at.get_or_insert_with(Instant::now).elapsed() > KILL_WAIT {
                return ExitInfo {
                    timed_out,
                    ..ExitInfo::default()
                };
            }
        } else if start.elapsed() >= timeout {
            timed_out = true;
            kill_trees(std::slice::from_ref(proc));
            continue;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Wait for the output readers after the program exited. Something it left
/// running can hold the pipe open for ever, which kept the process slot taken
/// and the exit unreported: after `grace` the group is killed, and a reader
/// that still does not end (its writer left the group) is abandoned.
pub fn join_readers(proc: &ProcHandle, readers: &[JoinHandle<()>], grace: Duration) {
    let ended = |limit: Duration| {
        let start = Instant::now();
        loop {
            if readers.iter().all(JoinHandle::is_finished) {
                return true;
            }
            if start.elapsed() >= limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    if !ended(grace) {
        proc.kill_hard();
        ended(Duration::from_secs(1));
    }
}

fn signal_name(status: &ExitStatus) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        // The numbers that are the same on Linux and macOS.
        status.signal().map(|sig| {
            let name = match sig {
                1 => "SIGHUP",
                2 => "SIGINT",
                3 => "SIGQUIT",
                6 => "SIGABRT",
                8 => "SIGFPE",
                9 => "SIGKILL",
                11 => "SIGSEGV",
                13 => "SIGPIPE",
                14 => "SIGALRM",
                15 => "SIGTERM",
                n => return format!("SIG{n}"),
            };
            name.to_owned()
        })
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;

    fn sh(script: &str) -> (ProcHandle, std::process::ChildStdout) {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        crate::plugin_exec::configure_process_group(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let out = child.stdout.take().unwrap();
        (ProcHandle::new(child), out)
    }

    /// Run `f` on a thread; panic when it takes longer than `limit`.
    fn within<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(f()));
        rx.recv_timeout(limit).expect("hung")
    }

    fn wait_ready(out: &mut impl Read) {
        let mut b = [0u8; 1];
        out.read_exact(&mut b).unwrap();
    }

    #[test]
    fn killing_a_program_that_ignores_sigterm_does_not_hang() {
        let (proc, mut out) = sh("trap '' TERM; echo r; while :; do sleep 0.05; done");
        wait_ready(&mut out);
        let waiter = proc.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(wait_for_exit(&waiter, Duration::from_secs(60))));
        // As the "stop" command would, with the waiter seeing the flag first.
        proc.killed.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(60));
        within(Duration::from_secs(5), move || kill_trees(&[proc]));
        let exit = rx.recv_timeout(Duration::from_secs(5)).expect("no exit");
        assert_eq!(exit.code, None);
        assert_eq!(exit.signal.as_deref(), Some("SIGKILL"));
    }

    #[test]
    fn a_timeout_is_reported_as_one() {
        let (proc, _out) = sh("exec sleep 30");
        let exit = within(Duration::from_secs(5), move || {
            wait_for_exit(&proc, Duration::from_millis(100))
        });
        assert!(exit.timed_out);
        assert_eq!(exit.signal.as_deref(), Some("SIGTERM"));
    }

    #[test]
    fn a_leftover_child_holding_the_output_does_not_keep_the_slot() {
        let (proc, mut out) = sh("sleep 30 & exit 0");
        let reader = std::thread::spawn(move || {
            let _ = out.read_to_end(&mut Vec::new());
        });
        let exit = wait_for_exit(&proc, Duration::from_secs(10));
        assert_eq!(exit.code, Some(0));
        within(Duration::from_secs(5), move || {
            let readers = [reader];
            join_readers(&proc, &readers, Duration::from_millis(100));
            assert!(readers[0].is_finished(), "the leftover was not killed");
        });
    }
}
