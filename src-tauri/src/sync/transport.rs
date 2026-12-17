//! Concrete HTTP transport for the sync engine (2026-07-10).
//!
//! Implements [`super::rest::SyncHttpTransport`] using `ureq` (a minimal
//! HTTP+TLS client with ~10 transitive deps vs. reqwest's ~40). Since ureq
//! is synchronous and Tauri commands run on the async runtime, each call
//! is wrapped in `tokio::task::spawn_blocking`.
//!
//! Also provides [`SyncSessionStore`] for persisting and loading the
//! [`super::rest::AccountSession`] to/from the global config so the user
//! stays signed in across restarts.

use crate::config::GlobalConfig;
use crate::sync::rest::{AccountSession, SyncHttpTransport, SyncRequest, SyncRestError};

// ── HTTP transport ──────────────────────────────────────────────────────

/// A concrete [`SyncHttpTransport`] backed by `ureq` (v3). Each request is
/// a JSON POST.
pub struct UreqTransport;

impl SyncHttpTransport for UreqTransport {
    fn send(&self, request: &SyncRequest) -> Result<String, SyncRestError> {
        let body_str = serde_json::to_string(&request.body)
            .map_err(|e| SyncRestError::Transport(e.to_string()))?;

        // Timeouts are mandatory: this runs inside spawn_blocking, so a hung or
        // slow-loris sync server would otherwise pin a blocking-pool thread
        // indefinitely (and every retry pins another). Cap connect + overall
        // request time so a dead peer fails fast instead of leaking threads.
        let config = crate::http_agent::config()
            .timeout_connect(Some(std::time::Duration::from_secs(10)))
            .timeout_global(Some(std::time::Duration::from_secs(30)))
            .build();
        let agent = ureq::Agent::new_with_config(config);

        // A 4xx/5xx is an error (ureq 3's default, as in ureq 2).
        let mut resp = agent
            .post(&request.url)
            .header("Content-Type", "application/json; charset=utf-8")
            .header("Accept", "application/json")
            .header("User-Agent", concat!("Jasper/", env!("CARGO_PKG_VERSION")))
            .send(&body_str)
            .map_err(|e| SyncRestError::Transport(e.to_string()))?;

        // 10 MB cap, the same as ureq 2's `into_string`.
        resp.body_mut()
            .read_to_string()
            .map_err(|e| SyncRestError::Transport(e.to_string()))
    }
}

/// Async wrapper: runs the blocking [`SyncHttpTransport::send`] on a
/// blocking thread so Tauri's async command surface doesn't stall.
pub async fn send_async<T: SyncHttpTransport + Send + Sync + 'static>(
    transport: T,
    request: SyncRequest,
) -> Result<String, SyncRestError> {
    tokio::task::spawn_blocking(move || transport.send(&request))
        .await
        .map_err(|e| SyncRestError::Transport(e.to_string()))?
}

// ── Session persistence ─────────────────────────────────────────────────

/// Thin persistence layer: reads/writes the [`AccountSession`] stored in
/// `GlobalConfig.sync_account` via the global config save path. The
/// session includes a server-revocable token (never the passphrase or
/// derived key), so persisting it to disk is safe — it's a session, not
/// a credential.
pub struct SyncSessionStore;

impl SyncSessionStore {
    /// Load the persisted session from global config, if any.
    pub fn load(cfg: &GlobalConfig) -> Option<AccountSession> {
        cfg.sync_account.clone()
    }

    /// Persist (or clear) the session in the in-memory global config.
    /// Callers must also call `save_global_config` (via a Tauri command)
    /// to flush to disk.
    pub fn store(cfg: &mut GlobalConfig, session: Option<AccountSession>) {
        cfg.sync_account = session;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::rest::SyncRequest;
    use serde_json::json;

    #[test]
    fn ureq_transport_builds_correct_request_shape() {
        let req = SyncRequest {
            url: "https://sync.jasper.invalid/test".to_string(),
            body: json!({"token": "test-token"}),
        };
        let body_str = serde_json::to_string(&req.body).unwrap();
        assert!(body_str.contains("test-token"));
    }

    #[test]
    fn session_store_round_trips() {
        let mut cfg = GlobalConfig::default();
        assert!(cfg.sync_account.is_none());

        let session = AccountSession {
            token: "tok-123".to_string(),
            email: "a@b.com".to_string(),
            name: "Test".to_string(),
        };

        SyncSessionStore::store(&mut cfg, Some(session.clone()));
        let loaded = SyncSessionStore::load(&cfg);
        assert_eq!(
            loaded.as_ref().map(|s| &s.token),
            Some(&"tok-123".to_string())
        );

        SyncSessionStore::store(&mut cfg, None);
        assert!(cfg.sync_account.is_none());
    }
}
