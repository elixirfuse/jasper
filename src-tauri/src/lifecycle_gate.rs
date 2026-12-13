//! The vault lifecycle gate.
//!
//! Opening, closing and switching a vault used to be plain commands on the
//! main thread, and that thread was their lock: two of them never overlapped
//! in any window, and a window's `Destroyed` handler always ran to the end
//! before the next one started. They now run on the blocking pool (a switch
//! can wait out the 60 s mutation watchdog four times over), so both
//! guarantees are made explicit here.
//!
//! - [`LifecycleGate::run`] makes its body THE lifecycle operation in flight.
//!   The "a vault is open in at most one window" check, the teardown of the
//!   previous vault, the warm-up of the next one and the identity publish all
//!   happen inside one `run`, so no other window can publish in between.
//! - A destroyed window's session is queued with [`LifecycleGate::queue_retire`]
//!   and torn down by whichever `run` comes next, before its body. The main
//!   thread therefore never waits for a teardown unless the app is exiting,
//!   and a vault whose window just closed is already released when another
//!   window asks to open it.
//!
//! Rule for every body: nothing in it may wait for the main thread. On exit
//! the main thread waits on this gate, so a blocking window getter
//! (`is_resizable`, `current_monitor`, ...) called under it deadlocks the app.

use std::sync::{Arc, Mutex};

use crate::session::VaultSession;

/// A destroyed window's session and whether its vault keeps its registry
/// `open` flag (the app is quitting, so the next launch reopens it).
type Retiring = (Arc<VaultSession>, bool);

#[derive(Default)]
pub(crate) struct LifecycleGate {
    /// Held for the whole of one lifecycle operation. `std`, not tokio: FIFO
    /// order is not needed, and the main thread takes it on exit.
    lock: Mutex<()>,
    retiring: Mutex<Vec<Retiring>>,
}

impl LifecycleGate {
    /// Queue a destroyed window's session for teardown. Never blocks.
    pub(crate) fn queue_retire(&self, session: Arc<VaultSession>, keep_open: bool) {
        self.retiring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((session, keep_open));
    }

    /// Run `body` as the one lifecycle operation in flight. Every session
    /// queued so far is torn down first, through `retire`, in queue order.
    ///
    /// Poison-tolerant: a panic in one body must not end vault switching for
    /// the rest of the session.
    pub(crate) fn run<T>(
        &self,
        retire: impl Fn(&VaultSession, bool),
        body: impl FnOnce() -> T,
    ) -> T {
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        // Taken out under the short lock so `queue_retire` never waits on a
        // teardown in progress.
        let queued = std::mem::take(&mut *self.retiring.lock().unwrap_or_else(|e| e.into_inner()));
        for (session, keep_open) in queued {
            retire(&session, keep_open);
        }
        body()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    fn session(label: &str, vault: &str) -> Arc<VaultSession> {
        let s = Arc::new(VaultSession::new(label, Default::default()));
        s.publish_identity(crate::VaultIdentity {
            root: PathBuf::from(format!("/v/{vault}")),
            token: format!("tok-{vault}"),
            id: vault.to_owned(),
            case_insensitive: false,
        });
        s
    }

    #[test]
    fn queued_retirement_runs_before_the_next_body() {
        // A window closed while another asks for its vault: the body (the
        // "is it open elsewhere" check) must see the vault already released.
        let gate = LifecycleGate::default();
        let closed = session("vault-1", "v");
        gate.queue_retire(Arc::clone(&closed), false);
        let released = gate.run(|s, _| s.clear_identity(), || closed.vault_root().is_none());
        assert!(released, "the body ran before the queued teardown");
    }

    #[test]
    fn one_run_applies_every_queued_retirement() {
        // Quit: the exit path's single run must retire windows whose own
        // background drain never got to start.
        let gate = LifecycleGate::default();
        gate.queue_retire(session("main", "a"), true);
        gate.queue_retire(session("vault-1", "b"), false);
        let seen = Mutex::new(Vec::new());
        let record = |s: &VaultSession, keep: bool| {
            seen.lock().unwrap().push((s.label.clone(), keep));
        };
        gate.run(record, || ());
        assert_eq!(
            *seen.lock().unwrap(),
            [("main".to_owned(), true), ("vault-1".to_owned(), false)]
        );
        gate.run(record, || ());
        assert_eq!(seen.lock().unwrap().len(), 2, "a session was retired twice");
    }

    #[test]
    fn bodies_never_overlap() {
        let gate = LifecycleGate::default();
        let inside = AtomicUsize::new(0);
        let overlapped = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    gate.run(
                        |_, _| {},
                        || {
                            if inside.fetch_add(1, Ordering::SeqCst) != 0 {
                                overlapped.store(true, Ordering::SeqCst);
                            }
                            std::thread::sleep(Duration::from_millis(30));
                            inside.fetch_sub(1, Ordering::SeqCst);
                        },
                    )
                });
            }
        });
        assert!(
            !overlapped.load(Ordering::SeqCst),
            "two lifecycle bodies ran at once"
        );
    }
}
