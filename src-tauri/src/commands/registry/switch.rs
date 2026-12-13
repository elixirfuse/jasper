//! The one order in which a window switches to a vault.
//!
//! `open_vault`, `set_vault` and `create_vault` each used to spell the tail of
//! an open out by hand. It is security-relevant (the identity carries the
//! `jasper-vault://` session token and the root every command resolves paths
//! against), so it lives here once, with no `AppHandle`, where it is tested.

use std::path::Path;

use crate::session::VaultSession;
use crate::{AppState, VaultError, VaultIdentity};

/// The vault a switch is about to take, for the one-vault-one-window check.
pub(crate) enum Claim<'a> {
    /// Registry id (`open_vault`).
    Id(&'a str),
    /// Canonical root (`set_vault`, which may not have an id yet).
    Root(&'a Path),
}

#[derive(Debug)]
pub(crate) enum SwitchError {
    /// Another window (this label) has the vault open. Nothing was touched.
    HeldBy(String),
    /// The warm-up failed after the previous vault was torn down.
    Failed(VaultError),
}

impl From<SwitchError> for VaultError {
    fn from(e: SwitchError) -> Self {
        match e {
            SwitchError::HeldBy(_) => VaultError::AlreadyExists,
            SwitchError::Failed(e) => e,
        }
    }
}

/// Label of another window whose session already has the claimed vault. A
/// second session on one folder would run a second watcher and mutation
/// worker against it.
fn held_elsewhere(
    app_state: &AppState,
    session: &VaultSession,
    claim: &Claim<'_>,
) -> Option<String> {
    app_state
        .all_sessions()
        .into_iter()
        .find(|s| {
            s.label != session.label
                && match claim {
                    Claim::Id(id) => s.active_vault_id().as_deref() == Some(*id),
                    Claim::Root(root) => s.vault_root().as_deref() == Some(*root),
                }
        })
        .map(|s| s.label.clone())
}

/// Switch `session` to another vault. The caller MUST hold the lifecycle gate
/// (`AppState::lifecycle`), which is what makes the claim check atomic with
/// the publish: no other window can open the same vault in between.
///
/// Order: claim check, `teardown` of the current vault (which clears the
/// identity), `warm`, publish. The identity only exists once `warm` returns,
/// so it cannot be published before the session's data is warm, and nothing
/// can be read under the new token while the old vault's state is still
/// loaded.
pub(crate) fn switch_to<T>(
    app_state: &AppState,
    session: &VaultSession,
    claim: Option<Claim<'_>>,
    teardown: impl FnOnce(),
    warm: impl FnOnce() -> Result<(VaultIdentity, T), VaultError>,
) -> Result<T, SwitchError> {
    if let Some(label) = claim
        .as_ref()
        .and_then(|c| held_elsewhere(app_state, session, c))
    {
        return Err(SwitchError::HeldBy(label));
    }
    teardown();
    let (identity, out) = warm().map_err(SwitchError::Failed)?;
    session.publish_identity(identity);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    fn identity(id: &str) -> VaultIdentity {
        VaultIdentity {
            root: PathBuf::from(format!("/v/{id}")),
            token: format!("tok-{id}"),
            id: id.to_owned(),
            case_insensitive: false,
        }
    }

    #[test]
    fn two_windows_opening_one_vault_exactly_one_wins() {
        // Both windows ask for vault "v" at once, off the main thread. Without
        // the gate both pass the check while the other is still warming up,
        // and the folder ends up with two watchers and two mutation workers.
        let state = AppState::default();
        let open = |label: &str| {
            let session = state.session(label);
            state.lifecycle.run(
                |_, _| {},
                || {
                    switch_to(
                        &state,
                        &session,
                        Some(Claim::Id("v")),
                        || {},
                        || {
                            std::thread::sleep(Duration::from_millis(150));
                            Ok((identity("v"), ()))
                        },
                    )
                },
            )
        };
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| open("main"));
            let b = scope.spawn(|| open("vault-1"));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(
            a.is_ok() != b.is_ok(),
            "expected exactly one window to get the vault: {a:?} / {b:?}"
        );
        let holders = state
            .all_sessions()
            .iter()
            .filter(|s| s.active_vault_id().as_deref() == Some("v"))
            .count();
        assert_eq!(holders, 1);
    }

    #[test]
    fn refused_switch_leaves_the_current_vault_untouched() {
        let state = AppState::default();
        state.session("vault-1").publish_identity(identity("b"));
        let main = state.session("main");
        main.publish_identity(identity("a"));
        let torn_down = AtomicBool::new(false);
        let res = switch_to(
            &state,
            &main,
            Some(Claim::Root(Path::new("/v/b"))),
            || torn_down.store(true, Ordering::SeqCst),
            || Ok((identity("b"), ())),
        );
        assert!(matches!(res, Err(SwitchError::HeldBy(l)) if l == "vault-1"));
        assert!(!torn_down.load(Ordering::SeqCst));
        assert_eq!(main.active_vault_id().as_deref(), Some("a"));
    }

    #[test]
    fn identity_is_absent_during_warm_and_present_after() {
        let state = AppState::default();
        let main = state.session("main");
        main.publish_identity(identity("a"));
        switch_to(
            &state,
            &main,
            Some(Claim::Id("b")),
            || main.clear_identity(),
            || {
                // No token may resolve while the next vault's state loads.
                assert!(main.session_token().is_none());
                Ok((identity("b"), ()))
            },
        )
        .unwrap();
        assert_eq!(main.session_token().as_deref(), Some("tok-b"));
    }

    #[test]
    fn failed_warm_leaves_no_vault_open() {
        let state = AppState::default();
        let main = state.session("main");
        main.publish_identity(identity("a"));
        let res: Result<(), _> = switch_to(
            &state,
            &main,
            None,
            || main.clear_identity(),
            || Err(VaultError::NotFound),
        );
        assert!(matches!(
            res,
            Err(SwitchError::Failed(VaultError::NotFound))
        ));
        assert!(main.vault_root().is_none());
    }
}
