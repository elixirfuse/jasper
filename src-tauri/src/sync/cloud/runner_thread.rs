//! The loop of the sync thread: what it waits for, the cycle it runs and
//! what it publishes afterwards. See [`super::runner`] for the thread's
//! place in a session and for what commands say to it.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::super::engine::{self, Outcome};
use super::super::git::{GitRemote, GitStore};
use super::super::history::{self, Retention};
use super::super::remote::{self, RemoteCache};
use super::super::state::{self, Approval, RemoteConfig, SyncSettings, SyncState, APPROVAL_MS};
use super::super::store::ObjectStore;
use super::super::vault_io::SessionIo;
use super::super::webdav::WebDavStore;
use crate::session::emit_to_session;

use super::{
    Context, Message, SyncDevice, SyncStatus, BACKOFF_BASE, BACKOFF_MAX, EVENT_STATUS, MAX_DELETED,
    SAVE_EVERY, SETTLE, SWEEP_BUDGET, SWEEP_EVERY_MS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Poll,
    Change,
    Forced,
}

fn unix_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
    )
    .unwrap_or(u64::MAX)
}

/// A counter so two calls in the same microsecond still jitter apart.
static BACKOFFS: AtomicU64 = AtomicU64::new(0);

/// Longer with every failure in a row, with a little jitter so devices that
/// failed together do not retry together.
fn backoff(failures: u32) -> Duration {
    let steps = failures.saturating_sub(1).min(6);
    let base = BACKOFF_BASE.as_millis() * (1 << steps);
    let capped = base.min(BACKOFF_MAX.as_millis()) as u64;
    let calls = BACKOFFS.fetch_add(1, Ordering::Relaxed);
    // 0..499. The clock alone is not enough: some systems move it in whole
    // microseconds, and `nanos % 500` is then always zero.
    let jitter = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_micros() as u64)
        ^ calls.wrapping_mul(0x9E37_79B9))
        % 500;
    Duration::from_millis(capped * (1000 + jitter) / 1000)
}

/// Open the store and publish it: version history reads the remote through it.
fn open_store(ctx: &Context, settings: &SyncSettings) -> Result<Arc<dyn ObjectStore>, String> {
    let store: Arc<dyn ObjectStore> = match &settings.remote {
        RemoteConfig::Git { url, branch, .. } => Arc::new(
            GitStore::open(
                &ctx.dir.join("repo"),
                &GitRemote {
                    url: url.clone(),
                    branch: branch.clone(),
                },
                &settings.device_id,
            )
            .map_err(|e| e.to_string())?
            .until(Arc::clone(&ctx.stop)),
        ),
        RemoteConfig::WebDav { url, username, .. } => {
            let password = (ctx.secret)()?.unwrap_or_default();
            Arc::new(WebDavStore::open(url, username, &password).map_err(|e| e.to_string())?)
        }
    };
    *ctx.shared.store.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&store));
    Ok(store)
}

/// What the thread needs before its first cycle: the settings and the
/// state. `None` when sync was never set up for this vault.
fn load(dir: &Path) -> Result<Option<(SyncSettings, SyncState)>, String> {
    let Some(settings) = state::load_config(dir).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let state = state::load_state(dir).map_err(|e| e.to_string())?;
    Ok(Some((settings, state)))
}

/// Copy what the UI shows out of the thread's own state.
fn share(ctx: &Context, settings: &SyncSettings, state: &SyncState, cache: &RemoteCache) {
    let shared = &ctx.shared;
    *shared.settings.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings.clone());
    *shared.log.lock().unwrap_or_else(|e| e.into_inner()) = state.log.iter().cloned().collect();
    shared
        .last_sync_ms
        .store(state.last_sync_ms, Ordering::SeqCst);
    shared.paused.store(settings.paused, Ordering::SeqCst);
    // The picture the last cycle saw, from what it kept: no remote access.
    let view = remote::replay(cache, &settings.device_id);
    *shared.devices.lock().unwrap_or_else(|e| e.into_inner()) = view
        .devices
        .iter()
        .map(|(id, index)| SyncDevice {
            id: id.clone(),
            name: index.device.clone(),
            label: index.label.clone(),
            app: index.app.clone(),
        })
        .collect();
    *shared.deleted.lock().unwrap_or_else(|e| e.into_inner()) =
        history::deleted(&view, None, MAX_DELETED).0;
}

fn publish(ctx: &Context, shown: &mut Option<SyncStatus>) {
    let status = ctx.shared.status();
    if shown.as_ref() != Some(&status) {
        *shown = Some(status.clone());
        let _ = emit_to_session(&ctx.app, &ctx.session.label, EVENT_STATUS, &status);
    }
}

/// One pass of the retention cleanup when one is due. Returns whether the
/// state moved.
fn sweep(
    store: &dyn ObjectStore,
    settings: &SyncSettings,
    state: &mut SyncState,
    now_ms: u64,
) -> bool {
    if settings.history_days == 0 {
        return false;
    }
    let due = state.gc_cursor.is_some()
        || state.last_gc_ms == 0
        || now_ms.saturating_sub(state.last_gc_ms) > SWEEP_EVERY_MS;
    if !due {
        return false;
    }
    let retention = Retention {
        now_ms,
        history_days: settings.history_days,
        budget: SWEEP_BUDGET,
    };
    // A pass that cannot read the remote simply starts again later.
    match history::sweep(store, &settings.device_id, state, &retention) {
        Ok(swept) => {
            state.gc_cursor = swept.cursor;
            if state.gc_cursor.is_none() {
                state.last_gc_ms = now_ms;
            }
        }
        Err(_) => {
            state.gc_cursor = None;
            state.last_gc_ms = now_ms;
        }
    }
    true
}

/// What of the state is compared to tell whether a cycle moved it.
type Mark = (Option<(u64, String, Option<String>)>, usize, bool);

fn mark(state: &SyncState) -> Mark {
    (
        state
            .log
            .back()
            .map(|last| (last.ts, last.code.clone(), last.detail.clone())),
        state.base.len(),
        state.approved.is_some(),
    )
}

pub(super) fn run(ctx: Context) {
    let (mut settings, mut state) = match load(&ctx.dir) {
        Ok(Some(loaded)) => loaded,
        // Sync was never set up for this vault: it is off, and nothing is
        // wrong. Most vaults are in this state.
        Ok(None) => {
            publish(&ctx, &mut None);
            return;
        }
        // The settings or the state exist and cannot be read. That is worth
        // showing: the panel offers to start over.
        Err(error) => {
            *ctx.shared
                .last_error
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(error);
            publish(&ctx, &mut None);
            return;
        }
    };
    let mut cache = RemoteCache::default();
    // Opened here and not at the first cycle: a paused vault never reaches
    // one, and its version history and restore still need the store.
    // Opening touches no network. A failure is reported by the loop, which
    // tries again before a cycle.
    let mut store = open_store(&ctx, &settings).ok();
    share(&ctx, &settings, &state, &cache);
    let mut shown = None;
    publish(&ctx, &mut shown);

    let mut next_poll = Instant::now();
    let mut next_change: Option<Instant> = None;
    let mut not_before: Option<Instant> = None;
    let mut failures = 0u32;
    let mut saved = Instant::now();
    loop {
        if ctx.stopped() {
            break;
        }
        let soonest = next_change.map_or(next_poll, |at| at.min(next_poll));
        let deadline = not_before.map_or(soonest, |at| at.max(soonest));
        let message = ctx
            .receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let now = Instant::now();
        let poll = Duration::from_secs(settings.poll_secs);
        let trigger = match message {
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            // A burst of edits is one cycle: the wait starts again at each one.
            Ok(Message::Changed) => {
                next_change = Some(now + SETTLE);
                continue;
            }
            Ok(Message::Now) => Trigger::Forced,
            Ok(Message::Pause(paused)) => {
                settings.paused = paused;
                if !paused {
                    settings.pause_reason = None;
                }
                let _ = state::save_config(&ctx.dir, &settings);
                // A resumed vault is looked at at once, not at the next poll.
                if !paused {
                    next_poll = now;
                }
                share(&ctx, &settings, &state, &cache);
                publish(&ctx, &mut shown);
                continue;
            }
            Ok(Message::Approve(guard)) => {
                state.approved = Some(Approval {
                    guard,
                    until_ms: unix_ms().saturating_add(APPROVAL_MS),
                });
                settings.paused = false;
                settings.pause_reason = None;
                let _ = state::save_config(&ctx.dir, &settings);
                let _ = state::save_state(&ctx.dir, &state);
                Trigger::Change
            }
            Err(RecvTimeoutError::Timeout) => {
                let by_poll = now >= next_poll;
                if by_poll {
                    next_poll = now + poll;
                }
                if next_change.is_some_and(|at| now >= at) {
                    next_change = None;
                }
                if not_before.is_some_and(|at| now >= at) {
                    not_before = None;
                }
                if by_poll {
                    Trigger::Poll
                } else {
                    Trigger::Change
                }
            }
        };
        if settings.paused || ctx.stopped() {
            continue;
        }

        if store.is_none() {
            match open_store(&ctx, &settings) {
                Ok(opened) => store = Some(opened),
                Err(message) => {
                    state.log(unix_ms(), "error", None, Some(message.clone()));
                    failures += 1;
                    not_before = Some(now + backoff(failures));
                    *ctx.shared
                        .last_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(message);
                    let _ = state::save_state(&ctx.dir, &state);
                    share(&ctx, &settings, &state, &cache);
                    publish(&ctx, &mut shown);
                    continue;
                }
            }
        }
        let Some(store) = store.clone() else {
            continue;
        };
        // No vault in the session any more: the thread has nothing to do.
        let Some(io) = SessionIo::new(
            Arc::clone(&ctx.session),
            ctx.app.clone(),
            Arc::clone(&ctx.own),
        )
        .map(|io| io.until(Arc::clone(&ctx.stop))) else {
            break;
        };

        let now_ms = unix_ms();
        let before = mark(&state);
        ctx.shared.busy.store(true, Ordering::SeqCst);
        publish(&ctx, &mut shown);
        let outcome = engine::run_cycle(
            &mut settings,
            &mut state,
            &io,
            store.as_ref(),
            &mut cache,
            now_ms,
            trigger == Trigger::Forced,
        );
        ctx.shared.busy.store(false, Ordering::SeqCst);
        let finished = Instant::now();

        let mut swept = false;
        let error = match &outcome {
            Outcome::Ran(report) => {
                failures = 0;
                not_before = None;
                state.last_sync_ms = now_ms;
                next_poll = finished + poll;
                // A file still being written or throttled: look again soon.
                if report.retry_soon && next_change.is_none() {
                    next_change = Some(finished + SETTLE);
                }
                swept = sweep(store.as_ref(), &settings, &mut state, now_ms);
                None
            }
            Outcome::Paused(_) => {
                failures = 0;
                not_before = None;
                let _ = state::save_config(&ctx.dir, &settings);
                next_poll = finished + poll;
                None
            }
            Outcome::Failed { message, .. } => {
                failures += 1;
                let wait = backoff(failures);
                not_before = Some(finished + wait);
                // A retry looks at everything, local changes included.
                next_poll = finished + wait;
                next_change = None;
                Some(message.clone())
            }
        };
        *ctx.shared
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = error;
        let changed = swept || report_touched(&outcome) || mark(&state) != before;
        if changed || saved.elapsed() >= SAVE_EVERY {
            saved = finished;
            let _ = state::save_state(&ctx.dir, &state);
        }
        // Closed or switched away while the cycle ran: this window now shows
        // another vault, which must not be told about this one's sync.
        if ctx.stopped() {
            break;
        }
        share(&ctx, &settings, &state, &cache);
        publish(&ctx, &mut shown);
    }
    // A cycle in flight when the vault closed may have moved the state.
    let _ = state::save_state(&ctx.dir, &state);
    *ctx.shared.store.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Whether a cycle changed any file, in the vault or on the remote, or what
/// this device remembers of one ([`mark`] sees only the number of entries).
fn report_touched(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Ran(report) if report.changes() + report.failed + report.agreed > 0)
}

#[cfg(test)]
#[path = "runner_thread_tests.rs"]
mod tests;
