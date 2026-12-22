//! Pop-out windows (`floating-*`): which window each belongs to, which vault
//! it was opened from, and how far a requested close has got.
//!
//! A pop-out has no vault of its own: it works through its owner's session.
//! Two rules keep its text out of the wrong place:
//!
//! * It is bound to the owner's session TOKEN, not just to the owner. Once the
//!   owner shows another vault, the pop-out has no session at all, so a save
//!   fails and the text stays in its editor. A save carries only a relative
//!   path, so without this it replaced the new vault's note of the same name.
//! * The owner asks its pop-outs to close, and waits for them, while its own
//!   session is still alive (`commands::popout::close_popouts`).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Label prefix of every pop-out window (`capabilities/default.json`).
pub(crate) const LABEL_PREFIX: &str = "floating-";

/// Most pop-outs one window may have. `workspace.json` is synced, untrusted
/// input and every entry in it opens a window when the vault does.
pub(crate) const MAX_PER_WINDOW: usize = 16;

/// How long a pop-out may stay silent after being asked to close.
const REPLY_WITHIN: Duration = Duration::from_secs(5);
/// How long its saves may take: above the 60 s mutation watchdog.
const SAVE_WITHIN: Duration = Duration::from_secs(90);

pub(crate) fn is_popout(label: &str) -> bool {
    label.starts_with(LABEL_PREFIX)
}

/// What a pop-out shows and where, as `workspace.json` stores it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PopoutState {
    pub tree: serde_json::Value,
    /// `None` while the window is minimized or maximized: its size then says
    /// nothing about where it should reopen.
    pub bounds: Option<Bounds>,
    pub maximized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a pop-out reports while it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseReply {
    /// Writing its text; the window goes away next unless something fails.
    Saving,
    /// Something could not be saved and the user is being asked.
    Asking,
    /// The user kept the text: the window stays.
    Kept,
}

#[derive(Debug, Clone, Copy)]
enum Close {
    Idle,
    Asked(Instant),
    Replied(CloseReply, Instant),
}

/// Where a requested close stands.
#[derive(Debug, PartialEq)]
pub(crate) enum CloseStep {
    Wait,
    /// The window is gone. Its last state, if it ever reported one.
    Gone(Option<PopoutState>),
    Kept,
    /// It does not answer (hung or crashed page).
    Stuck,
}

struct Popout {
    owner: String,
    /// The owner's session token when the pop-out was opened.
    token: Option<String>,
    close: Close,
    state: Option<PopoutState>,
}

/// A pop-out that is gone.
pub(crate) struct Removed {
    pub owner: String,
    /// Its owner asked for it, so its place in the layout is kept.
    pub by_owner: bool,
}

#[derive(Default)]
struct Inner {
    live: HashMap<String, Popout>,
    /// Closed on the owner's request, last state not collected yet.
    finished: HashMap<String, Option<PopoutState>>,
}

#[derive(Default)]
pub(crate) struct Popouts(Mutex<Inner>);

impl Popouts {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn add(&self, label: &str, owner: String, token: Option<String>) {
        self.lock().live.insert(
            label.to_owned(),
            Popout {
                owner,
                token,
                close: Close::Idle,
                state: None,
            },
        );
    }

    pub(crate) fn owner(&self, label: &str) -> Option<String> {
        self.lock().live.get(label).map(|p| p.owner.clone())
    }

    /// Owner and the session token this pop-out may work with.
    pub(crate) fn binding(&self, label: &str) -> Option<(String, Option<String>)> {
        self.lock()
            .live
            .get(label)
            .map(|p| (p.owner.clone(), p.token.clone()))
    }

    /// Every pop-out of `owner`, also one left over from an earlier vault.
    pub(crate) fn of_owner(&self, owner: &str) -> Vec<String> {
        self.matching(|p| p.owner == owner)
    }

    /// The pop-outs of `owner` that show the vault behind `token`.
    pub(crate) fn showing(&self, owner: &str, token: Option<&str>) -> Vec<String> {
        self.matching(|p| p.owner == owner && token.is_some() && p.token.as_deref() == token)
    }

    fn matching(&self, f: impl Fn(&Popout) -> bool) -> Vec<String> {
        let mut out: Vec<String> = self
            .lock()
            .live
            .iter()
            .filter(|(_, p)| f(p))
            .map(|(l, _)| l.clone())
            .collect();
        out.sort();
        out
    }

    /// Remember what `label` shows. Bounds it cannot tell now are kept from
    /// its previous report. Returns the merged state, `None` when unknown.
    pub(crate) fn report(&self, label: &str, mut state: PopoutState) -> Option<PopoutState> {
        let mut inner = self.lock();
        let p = inner.live.get_mut(label)?;
        if state.bounds.is_none() {
            state.bounds = p.state.as_ref().and_then(|s| s.bounds);
        }
        p.state = Some(state.clone());
        Some(state)
    }

    pub(crate) fn ask_to_close(&self, label: &str, now: Instant) {
        if let Some(p) = self.lock().live.get_mut(label) {
            p.close = Close::Asked(now);
        }
    }

    pub(crate) fn reply(&self, label: &str, reply: CloseReply, now: Instant) {
        if let Some(p) = self.lock().live.get_mut(label) {
            // A close the user started themself is nobody's request.
            if !matches!(p.close, Close::Idle) {
                p.close = Close::Replied(reply, now);
            }
        }
    }

    /// One look at a requested close. `Kept` and `Stuck` end the request.
    pub(crate) fn close_step(&self, label: &str, now: Instant) -> CloseStep {
        let mut inner = self.lock();
        let Some(p) = inner.live.get_mut(label) else {
            return CloseStep::Gone(inner.finished.remove(label).flatten());
        };
        let step = match p.close {
            Close::Idle | Close::Replied(CloseReply::Kept, _) => CloseStep::Kept,
            // A question on screen has no time limit.
            Close::Replied(CloseReply::Asking, _) => CloseStep::Wait,
            Close::Asked(at) if now.duration_since(at) < REPLY_WITHIN => CloseStep::Wait,
            Close::Replied(CloseReply::Saving, at) if now.duration_since(at) < SAVE_WITHIN => {
                CloseStep::Wait
            }
            Close::Asked(_) | Close::Replied(CloseReply::Saving, _) => CloseStep::Stuck,
        };
        if step != CloseStep::Wait {
            p.close = Close::Idle;
        }
        step
    }

    /// The window is gone.
    pub(crate) fn remove(&self, label: &str) -> Option<Removed> {
        let mut inner = self.lock();
        let p = inner.live.remove(label)?;
        let by_owner = !matches!(p.close, Close::Idle);
        if by_owner {
            inner.finished.insert(label.to_owned(), p.state);
        }
        Some(Removed {
            owner: p.owner,
            by_owner,
        })
    }

    /// The owner is gone: nothing may resolve through it any more.
    pub(crate) fn drop_owner(&self, owner: &str) {
        self.lock().live.retain(|_, p| p.owner != owner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str, bounds: Option<Bounds>) -> PopoutState {
        PopoutState {
            tree: serde_json::json!({ "kind": "leaf", "id": name }),
            bounds,
            maximized: bounds.is_none(),
        }
    }

    fn one() -> (Popouts, Instant) {
        let p = Popouts::default();
        p.add("floating-0", "main".into(), Some("tok".into()));
        (p, Instant::now())
    }

    #[test]
    fn a_requested_close_ends_with_the_last_state() {
        let (p, now) = one();
        p.ask_to_close("floating-0", now);
        assert_eq!(p.close_step("floating-0", now), CloseStep::Wait);
        p.reply("floating-0", CloseReply::Saving, now);
        let last = state("a", None);
        p.report("floating-0", last.clone());
        assert_eq!(p.close_step("floating-0", now), CloseStep::Wait);
        assert!(p.remove("floating-0").unwrap().by_owner);
        assert_eq!(p.close_step("floating-0", now), CloseStep::Gone(Some(last)));
        assert!(p.lock().finished.is_empty());
    }

    #[test]
    fn keeping_the_text_ends_the_request() {
        let (p, now) = one();
        p.ask_to_close("floating-0", now);
        p.reply("floating-0", CloseReply::Asking, now);
        let hours = now + Duration::from_secs(7200);
        assert_eq!(p.close_step("floating-0", hours), CloseStep::Wait);
        p.reply("floating-0", CloseReply::Kept, hours);
        assert_eq!(p.close_step("floating-0", hours), CloseStep::Kept);
        // The user closing it later is not the owner's doing.
        p.reply("floating-0", CloseReply::Saving, hours);
        assert!(!p.remove("floating-0").unwrap().by_owner);
    }

    #[test]
    fn a_silent_or_hung_popout_is_reported_stuck() {
        let (p, now) = one();
        p.ask_to_close("floating-0", now);
        assert_eq!(
            p.close_step("floating-0", now + REPLY_WITHIN),
            CloseStep::Stuck
        );
        p.ask_to_close("floating-0", now);
        p.reply("floating-0", CloseReply::Saving, now);
        assert_eq!(
            p.close_step("floating-0", now + REPLY_WITHIN),
            CloseStep::Wait
        );
        assert_eq!(
            p.close_step("floating-0", now + SAVE_WITHIN),
            CloseStep::Stuck
        );
    }

    #[test]
    fn a_maximized_popout_keeps_the_size_it_had() {
        let (p, _) = one();
        let b = Bounds {
            x: 1.0,
            y: 2.0,
            width: 640.0,
            height: 480.0,
        };
        p.report("floating-0", state("a", Some(b)));
        let merged = p.report("floating-0", state("a", None)).unwrap();
        assert_eq!((merged.bounds, merged.maximized), (Some(b), true));
        assert!(p.report("floating-9", state("a", None)).is_none());
    }
}
