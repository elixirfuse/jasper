//! The background thread that keeps one open vault in sync. It wakes when
//! the vault changes, when the poll says another device may have changed the
//! remote, or when the user asks; it runs one cycle and tells the vault's
//! windows what happened.
//!
//! The thread owns the settings, the state and the store. Commands talk to it
//! through a few messages and read a snapshot it publishes after every cycle
//! ([`SyncStatus`]). Nothing else runs a cycle, so a vault never has two at
//! once. A vault's files never wait on the network: the thread only ever
//! hands writes to the session's mutation queue.
//!
//! [`runner_thread`] is the loop itself; this file is what a session holds
//! and what commands say to it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::engine;
use super::store::ObjectStore;
use crate::session::VaultSession;
use status::Shared;
pub use status::{SyncDevice, SyncStatus};
use thread::run;

/// Sent to the vault's windows whenever what they can see about sync changed.
pub const EVENT_STATUS: &str = "vault://sync-status";

/// How long after the last change a cycle looks at the vault. The engine
/// leaves a file that was just written alone for five seconds; waiting that
/// long here makes one cycle instead of two, and none at all while someone is
/// still saving.
const SETTLE: Duration = Duration::from_millis(engine::FLUX_WINDOW_MS + 500);
/// After a failure: five seconds, doubling to five minutes.
const BACKOFF_BASE: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
/// Paths looked at by one pass of the retention cleanup, and how often a
/// completed pass starts again.
const SWEEP_BUDGET: usize = 200;
const SWEEP_EVERY_MS: u64 = 60 * 60 * 1000;
const MAX_DELETED: usize = 2000;
/// How long the engine's own writes are remembered, to tell them from the
/// user's changes when the watcher reports them. Usually it does within a
/// second, and that ends it.
const OWN_WINDOW: Duration = Duration::from_secs(60);
/// The on-disk state is refreshed at least this often, so "last synced" is
/// not far behind after a restart.
const SAVE_EVERY: Duration = Duration::from_secs(600);

/// Reads the remote's password from the OS credential store. Rust-side only.
pub type Secret = Arc<dyn Fn() -> Result<Option<String>, String> + Send + Sync>;

/// What the commands and the watcher can say to the thread.
#[derive(Debug)]
enum Message {
    Changed,
    Now,
    Pause(bool),
    /// Resume, taking this one guard as approved for the next ten minutes.
    Approve(String),
    Stop,
}

/// The thread's end of the queue.
struct Inbox {
    messages: Receiver<Message>,
    /// Set while a [`Message::Changed`] waits in the queue.
    change_queued: Arc<AtomicBool>,
}

impl Inbox {
    fn recv_timeout(&self, timeout: Duration) -> Result<Message, RecvTimeoutError> {
        let message = self.messages.recv_timeout(timeout)?;
        // Cleared before the thread acts on it, so that a change made from
        // here on is news again.
        if matches!(message, Message::Changed) {
            self.change_queued.store(false, Ordering::SeqCst);
        }
        Ok(message)
    }
}

struct Context {
    receiver: Inbox,
    stop: Arc<AtomicBool>,
    /// Paths the engine wrote, with when.
    own: Arc<Mutex<Vec<(String, Instant)>>>,
    shared: Arc<Shared>,
    session: Arc<VaultSession>,
    app: AppHandle,
    /// `<app config>/sync/<vault id>`: this vault's settings, state and clone.
    dir: PathBuf,
    /// The session token the thread was started under. When the window
    /// moves to another vault it changes, and the thread leaves.
    token: String,
    secret: Secret,
}

impl Context {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
            || self.session.session_token().as_deref() != Some(self.token.as_str())
    }
}

/// Per-session sync state: the running thread, when sync is set up.
#[derive(Default)]
pub struct SyncSlots {
    running: Mutex<Option<Running>>,
    /// Threads told to stop that may still be finishing a cycle or saving
    /// their state. The next thread waits for them before it reads anything,
    /// so a vault never has two cycles at once; a command about to delete or
    /// replace the sync files waits for them too ([`Self::stop_and_wait`]).
    retired: Mutex<Vec<JoinHandle<()>>>,
}

struct Running {
    sender: SyncSender<Message>,
    change_queued: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    own: Arc<Mutex<Vec<(String, Instant)>>>,
    shared: Arc<Shared>,
    dir: PathBuf,
    thread: JoinHandle<()>,
}

/// What a sync thread is started with, apart from the vault it works on.
struct Parts {
    receiver: Inbox,
    stop: Arc<AtomicBool>,
    own: Arc<Mutex<Vec<(String, Instant)>>>,
    shared: Arc<Shared>,
}

impl SyncSlots {
    /// Start the thread for the vault open in `session`. Nothing runs for a
    /// vault sync was never set up for, or for a temporary one.
    pub fn start(&self, session: &Arc<VaultSession>, app: &AppHandle, secret: Secret) {
        self.stop();
        if session.active_vault_is_temporary() || session.session_token().is_none() {
            return;
        }
        let Some(dir) = sync_dir(app, session) else {
            return;
        };
        let (session, app, token) = (
            Arc::clone(session),
            app.clone(),
            session.session_token().unwrap_or_default(),
        );
        let thread_dir = dir.clone();
        self.launch(dir, move |parts| {
            run(Context {
                receiver: parts.receiver,
                stop: parts.stop,
                own: parts.own,
                shared: parts.shared,
                session,
                app,
                dir: thread_dir,
                token,
                secret,
            })
        });
    }

    /// Stop what runs, then run `body` on a new thread once every earlier
    /// thread has left. The wait is the new thread's, never the caller's: an
    /// earlier cycle may be in the middle of a network request.
    fn launch(&self, dir: PathBuf, body: impl FnOnce(Parts) + Send + 'static) {
        self.stop();
        let earlier = self.take_retired();
        let (sender, messages) = std::sync::mpsc::sync_channel(32);
        let change_queued = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let own = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(Shared::default());
        let parts = Parts {
            receiver: Inbox {
                messages,
                change_queued: Arc::clone(&change_queued),
            },
            stop: Arc::clone(&stop),
            own: Arc::clone(&own),
            shared: Arc::clone(&shared),
        };
        let thread = std::thread::Builder::new()
            .name("jasper-sync".to_owned())
            .spawn(move || {
                // The earlier thread saves its state as it leaves, and its
                // store works in the same folder: reading either before it
                // is done would start this thread from a stale picture.
                for thread in earlier {
                    let _ = thread.join();
                }
                body(parts)
            })
            .ok();
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = thread.map(|thread| Running {
            sender,
            change_queued,
            stop,
            own,
            shared,
            dir,
            thread,
        });
    }

    /// Stop the thread. A cycle already running ends at its next step and the
    /// thread then saves its state and leaves, on its own time: the caller
    /// does not wait. Whoever touches the sync files next must
    /// ([`Self::stop_and_wait`]); the next [`Self::start`] does by itself.
    pub fn stop(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(running) = running {
            running.stop.store(true, Ordering::SeqCst);
            let _ = running.sender.try_send(Message::Stop);
            self.retired
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(running.thread);
        }
    }

    /// Stop the thread and wait until it has left. For a command that is
    /// about to delete or replace the settings, the state or the clone: the
    /// thread saves its state on the way out, and would otherwise write the
    /// old one back over whatever the command did. Never call it on the main
    /// thread: the wait can last as long as one network request.
    pub fn stop_and_wait(&self) {
        self.stop();
        for thread in self.take_retired() {
            let _ = thread.join();
        }
    }

    fn take_retired(&self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut *self.retired.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Files changed on disk. The engine's own writes come back through the
    /// watcher as well; they are not news.
    pub fn changed(&self, paths: &[impl AsRef<str>]) {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = running.as_ref() else {
            return;
        };
        let now = Instant::now();
        let mut own = running.own.lock().unwrap_or_else(|e| e.into_inner());
        own.retain(|(_, at)| now.duration_since(*at) < OWN_WINDOW);
        // The watcher reports everything, `.jasper/workspace.json` on every
        // tab switch included. Only a path that can sync is worth a cycle.
        let paths = || paths.iter().map(AsRef::as_ref);
        let news = paths()
            .any(|path| super::keys::is_syncable(path) && !own.iter().any(|(rel, _)| rel == path));
        // A write answers for one report. The next one is the user, who may
        // well edit a note the moment it arrives.
        let reported: HashSet<&str> = paths().collect();
        own.retain(|(rel, _)| !reported.contains(rel.as_str()));
        // One waiting notice says it all. A cycle can take minutes, and the
        // thread reads nothing meanwhile: a notice for every save would fill
        // the queue, and a pause sent then would be lost.
        if news && !running.change_queued.swap(true, Ordering::SeqCst) {
            let sent = running.sender.try_send(Message::Changed);
            if sent.is_err() {
                running.change_queued.store(false, Ordering::SeqCst);
            }
        }
    }

    /// Look at the vault and the remote now, whatever the timers say.
    pub fn now(&self) {
        self.say(Message::Now);
    }

    pub fn pause(&self, paused: bool) {
        self.say(Message::Pause(paused));
    }

    /// Resume, and approve one safety guard for the next ten minutes.
    pub fn approve(&self, guard: &str) {
        self.say(Message::Approve(guard.to_owned()));
    }

    fn say(&self, message: Message) {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(running) = running.as_ref() {
            let _ = running.sender.try_send(message);
        }
    }

    pub fn status(&self) -> SyncStatus {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        running.as_ref().map_or_else(
            || SyncStatus {
                phase: "off",
                ..SyncStatus::default()
            },
            |r| r.shared.status(),
        )
    }

    /// The thread's store, once it has opened one. For reading history.
    pub fn store(&self) -> Option<Arc<dyn ObjectStore>> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let running = running.as_ref()?;
        let store = running
            .shared
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        store
    }

    /// Every device the remote held at the last cycle.
    pub fn devices(&self) -> Vec<String> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        running
            .as_ref()
            .map(|r| {
                r.shared
                    .devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .map(|d| d.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn dir(&self) -> Option<PathBuf> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|r| r.dir.clone())
    }
}

/// `<app config>/sync/<vault id>`, for a vault whose id is safe as a folder name.
pub fn sync_dir(app: &AppHandle, session: &VaultSession) -> Option<PathBuf> {
    let id = session.active_vault_id()?;
    if !crate::recovery::valid_vault_id(&id) {
        return None;
    }
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("sync").join(id))
}

#[path = "runner_status.rs"]
mod status;
#[path = "runner_thread.rs"]
mod thread;

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
