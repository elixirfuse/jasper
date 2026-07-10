//! REST handshake client for the encrypted sync engine (EH-0009, TODO.md
//! §15, first vertical slice — continued).
//!
//! Scope: request/response shapes and orchestration for the account ->
//! subscription -> vault handshake documented in
//! `reference/feature-map/cards/EH-0027-sub-card-sync-account-setup-sync-setup-ipc-rest-vault-auth.md`
//! (deep-link auth token capture, sign-in, subscription entitlement check,
//! vault list, vault access). This module documents *protocol shape*
//! reverse-engineered from Obsidian Sync's REST surface as a clean-room
//! design reference — it is not a live integration with Obsidian's own
//! service. This project has no sync server of its own yet, so
//! [`BASE_URL`] below is a clearly-marked placeholder, matching the pattern
//! used for the EH-0010 updater endpoint.
//!
//! ## Why there is no network I/O yet
//! Sending a real HTTPS request needs an HTTP+TLS client crate. Per this
//! card's per-card dependency allowlist, only `aes-gcm`, `hkdf`, `scrypt`,
//! and `tokio-tungstenite` are pre-approved — none of those is a general
//! HTTP client, and `tokio-tungstenite`'s own HTTP step is the
//! WebSocket-upgrade handshake only, not usable for arbitrary REST POSTs.
//! So this module defines the wire protocol (request building + response
//! parsing) behind the [`SyncHttpTransport`] trait; wiring a concrete
//! transport (e.g. `reqwest`/`ureq` plus a TLS backend) is a follow-on bite
//! that needs its own dependency sign-off. Every function here is
//! unit-tested against a mock transport, never a live server — no live
//! REST verification is claimed by these tests.

use crate::protocol::percent_decode_path;
use crate::sync::crypto::{self, SyncCryptoError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Placeholder REST base URL. No Jasper sync server exists yet — swap for a
/// real, provisioned endpoint (with its own sign-off) once one exists.
/// Never point this at a third party's production service.
pub const BASE_URL: &str = "https://sync.jasper.invalid";

/// One outbound REST request. Every endpoint in this protocol is a JSON
/// `POST` carrying the session token as a body field (no `Authorization`
/// header), mirroring the surface observed in EH-0027.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncRequest {
    pub url: String,
    pub body: Value,
}

/// Pluggable HTTP transport seam. A concrete implementation (added in a
/// follow-on bite once an HTTP+TLS crate is approved) performs the actual
/// network call and returns the raw response body; this module only builds
/// requests and parses responses.
pub trait SyncHttpTransport {
    fn send(&self, request: &SyncRequest) -> Result<String, SyncRestError>;
}

/// Errors from the REST handshake client. Never echoes tokens/passphrases.
#[derive(Debug, thiserror::Error)]
pub enum SyncRestError {
    #[error("transport error: {0}")]
    Transport(String),
    #[error("response was not valid JSON: {0}")]
    InvalidJson(String),
    #[error("response missing expected field `{0}`")]
    MissingField(&'static str),
    #[error("server reported an error: {0}")]
    ServerError(String),
    #[error("crypto error deriving vault-access keyhash: {0}")]
    Crypto(#[from] SyncCryptoError),
}

/// Account session, mirroring Obsidian's `Hw` object (EH-0027): the fields
/// persisted after a successful sign-in or deep-link token exchange. Stored
/// in [`crate::config::GlobalConfig::sync_account`] — a *session* token
/// (server-revocable), never the user's sync passphrase or a derived key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountSession {
    pub token: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub license: String,
}

/// One vault entry from `/vault/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultListing {
    pub id: String,
    pub name: String,
    pub keyhash: String,
    pub salt: String,
    pub host: String,
    pub encryption_version: u32,
}

fn endpoint(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

/// Extracts `v.error` as a [`SyncRestError::ServerError`] when present —
/// every endpoint below reports failures this way rather than a non-2xx
/// status (matching the observed protocol), so callers must check for it
/// even though the transport layer itself didn't raise an error.
fn reject_server_error(v: &Value) -> Result<(), SyncRestError> {
    if let Some(err) = v.get("error").and_then(Value::as_str) {
        return Err(SyncRestError::ServerError(err.to_string()));
    }
    Ok(())
}

fn parse_json(body: &str) -> Result<Value, SyncRestError> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| SyncRestError::InvalidJson(e.to_string()))?;
    reject_server_error(&v)?;
    Ok(v)
}

fn require_str(v: &Value, field: &'static str) -> Result<String, SyncRestError> {
    v.get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(SyncRestError::MissingField(field))
}

fn parse_account_session(body: &str) -> Result<AccountSession, SyncRestError> {
    let v = parse_json(body)?;
    Ok(AccountSession {
        token: require_str(&v, "token")?,
        email: v
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        name: v
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        license: v
            .get("license")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

// ── /user/signin ────────────────────────────────────────────────────────

/// Builds the sign-in request. `mfa` is `None` unless the account has a
/// second factor enabled.
pub fn build_signin_request(email: &str, password: &str, mfa: Option<&str>) -> SyncRequest {
    SyncRequest {
        url: endpoint("/user/signin"),
        body: json!({ "email": email, "password": password, "mfa": mfa }),
    }
}

/// Signs in with email + password, returning the resulting [`AccountSession`].
pub fn sign_in<T: SyncHttpTransport>(
    transport: &T,
    email: &str,
    password: &str,
    mfa: Option<&str>,
) -> Result<AccountSession, SyncRestError> {
    let req = build_signin_request(email, password, mfa);
    let body = transport
        .send(&req)
        .map_err(|e| SyncRestError::Transport(e.to_string()))?;
    parse_account_session(&body)
}

// ── deep-link auth token capture (EH-0027 mobile/deep-link path) ────────

/// Parses a `jasper://sync-setup?token=...` deep link and extracts the
/// short-lived token, if present. Pure/offline — no network I/O; the
/// extracted token is exchanged for a long-lived session via
/// [`exchange_deep_link_token`].
///
/// **Security note (2026-07-09):** This deep-link path has no `state`
/// parameter or origin binding. An attacker who can cause the user to open
/// `jasper://sync-setup?token=attacker-controlled` can initiate a
/// session-fixation attack: the app will exchange the attacker's token for
/// a long-lived session that the attacker also holds, then the user's
/// subsequent sync operations (vault list, access, push) will be routed
/// through the attacker's account. This is *accepted risk* for a local-first
/// desktop app (the deep-link handler only fires on the local machine, and
/// the real threat is a local attacker who already has code execution), but
/// a future OAuth / PKCE flow that binds a `state` nonce to the initiating
/// request should replace this bare-token capture before the sync transport
/// goes live.
pub fn parse_sync_setup_deep_link(url: &str) -> Option<String> {
    let rest = url.strip_prefix("jasper://sync-setup")?;
    let query = rest.strip_prefix('?')?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let key = parts.next()?;
        if key == "token" {
            let raw = parts.next().unwrap_or("");
            return Some(percent_decode_path(raw));
        }
    }
    None
}

/// Builds the `/user/authtoken` request that exchanges a short-lived
/// deep-link token for a long-lived session token.
pub fn build_authtoken_request(short_lived_token: &str) -> SyncRequest {
    SyncRequest {
        url: endpoint("/user/authtoken"),
        body: json!({ "token": short_lived_token }),
    }
}

/// Exchanges a short-lived deep-link token for a long-lived [`AccountSession`].
pub fn exchange_deep_link_token<T: SyncHttpTransport>(
    transport: &T,
    short_lived_token: &str,
) -> Result<AccountSession, SyncRestError> {
    let req = build_authtoken_request(short_lived_token);
    let body = transport
        .send(&req)
        .map_err(|e| SyncRestError::Transport(e.to_string()))?;
    parse_account_session(&body)
}

// ── /subscription/list ───────────────────────────────────────────────────

/// Builds the `/subscription/list` entitlement-check request.
pub fn build_subscription_list_request(session_token: &str) -> SyncRequest {
    SyncRequest {
        url: endpoint("/subscription/list"),
        body: json!({ "token": session_token }),
    }
}

/// Returns `true` if the account has at least one active sync entitlement.
pub fn has_active_subscription<T: SyncHttpTransport>(
    transport: &T,
    session_token: &str,
) -> Result<bool, SyncRestError> {
    let req = build_subscription_list_request(session_token);
    let body = transport
        .send(&req)
        .map_err(|e| SyncRestError::Transport(e.to_string()))?;
    let v = parse_json(&body)?;
    let active = v
        .get("subscriptions")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .any(|s| s.get("active").and_then(Value::as_bool).unwrap_or(false))
        })
        .unwrap_or(false);
    Ok(active)
}

// ── /vault/list ───────────────────────────────────────────────────────────

/// Builds the `/vault/list` request. `supported_encryption_version: 3`
/// matches the value observed in EH-0027.
pub fn build_vault_list_request(session_token: &str) -> SyncRequest {
    SyncRequest {
        url: endpoint("/vault/list"),
        body: json!({ "token": session_token, "supported_encryption_version": 3 }),
    }
}

/// Lists vaults the account owns or has been shared.
pub fn vault_list<T: SyncHttpTransport>(
    transport: &T,
    session_token: &str,
) -> Result<Vec<VaultListing>, SyncRestError> {
    let req = build_vault_list_request(session_token);
    let body = transport
        .send(&req)
        .map_err(|e| SyncRestError::Transport(e.to_string()))?;
    let v = parse_json(&body)?;
    let vaults = v
        .get("vaults")
        .and_then(Value::as_array)
        .ok_or(SyncRestError::MissingField("vaults"))?;
    vaults
        .iter()
        .map(|entry| {
            Ok(VaultListing {
                id: require_str(entry, "id")?,
                name: require_str(entry, "name")?,
                keyhash: require_str(entry, "keyhash")?,
                salt: require_str(entry, "salt")?,
                host: require_str(entry, "host")?,
                encryption_version: entry
                    .get("encryption_version")
                    .and_then(Value::as_u64)
                    .unwrap_or(3) as u32,
            })
        })
        .collect()
}

// ── /vault/access ─────────────────────────────────────────────────────────

/// Builds the `/vault/access` request that lets the server verify (without
/// ever learning the passphrase) that the caller holds the right key before
/// the WebSocket connect step (EH-0027 step 4). `raw_key` is the caller's
/// scrypt-derived key for this vault, e.g. from
/// [`crate::sync::crypto::derive_raw_key`].
pub fn build_vault_access_request(
    session_token: &str,
    vault_id: &str,
    host: &str,
    raw_key: &[u8; 32],
    encryption_version: u32,
) -> Result<SyncRequest, SyncRestError> {
    let key_hash = crypto::derive_key_hash(raw_key)?;
    Ok(SyncRequest {
        url: endpoint("/vault/access"),
        body: json!({
            "token": session_token,
            "vault_uid": vault_id,
            "keyhash": hex_encode(&key_hash),
            "host": host,
            "encryption_version": encryption_version,
        }),
    })
}

/// Confirms vault access, returning `Ok(())` on success or a
/// [`SyncRestError::ServerError`] carrying the server's rejection reason
/// (e.g. wrong passphrase).
pub fn vault_access<T: SyncHttpTransport>(
    transport: &T,
    session_token: &str,
    vault_id: &str,
    host: &str,
    raw_key: &[u8; 32],
    encryption_version: u32,
) -> Result<(), SyncRestError> {
    let req =
        build_vault_access_request(session_token, vault_id, host, raw_key, encryption_version)?;
    let body = transport
        .send(&req)
        .map_err(|e| SyncRestError::Transport(e.to_string()))?;
    parse_json(&body)?;
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Mock transport recording every request it receives and returning a
    /// pre-scripted response body. Stands in for the not-yet-approved live
    /// HTTP+TLS transport — every test here exercises request building and
    /// response parsing, never a real network call.
    struct MockTransport {
        response: String,
        received: RefCell<Vec<SyncRequest>>,
    }

    impl MockTransport {
        fn new(response: &str) -> Self {
            Self {
                response: response.to_string(),
                received: RefCell::new(Vec::new()),
            }
        }
    }

    impl SyncHttpTransport for MockTransport {
        fn send(&self, request: &SyncRequest) -> Result<String, SyncRestError> {
            self.received.borrow_mut().push(request.clone());
            Ok(self.response.clone())
        }
    }

    #[test]
    fn signin_request_has_expected_shape() {
        let req = build_signin_request("a@b.com", "hunter2", None);
        assert_eq!(req.url, "https://sync.jasper.invalid/user/signin");
        assert_eq!(req.body["email"], "a@b.com");
        assert_eq!(req.body["password"], "hunter2");
        assert!(req.body["mfa"].is_null());
    }

    #[test]
    fn sign_in_parses_account_session() {
        let transport = MockTransport::new(
            r#"{"token":"tok123","email":"a@b.com","name":"A","license":"pro"}"#,
        );
        let session = sign_in(&transport, "a@b.com", "hunter2", None).unwrap();
        assert_eq!(
            session,
            AccountSession {
                token: "tok123".into(),
                email: "a@b.com".into(),
                name: "A".into(),
                license: "pro".into(),
            }
        );
        assert_eq!(transport.received.borrow().len(), 1);
    }

    #[test]
    fn sign_in_surfaces_server_error() {
        let transport = MockTransport::new(r#"{"error":"invalid credentials"}"#);
        let err = sign_in(&transport, "a@b.com", "wrong", None).unwrap_err();
        assert!(matches!(err, SyncRestError::ServerError(msg) if msg == "invalid credentials"));
    }

    #[test]
    fn sign_in_rejects_missing_token_field() {
        let transport = MockTransport::new(r#"{"email":"a@b.com"}"#);
        let err = sign_in(&transport, "a@b.com", "hunter2", None).unwrap_err();
        assert!(matches!(err, SyncRestError::MissingField("token")));
    }

    #[test]
    fn parse_sync_setup_deep_link_extracts_token() {
        let url = "jasper://sync-setup?token=abc123&next=/vaults";
        assert_eq!(parse_sync_setup_deep_link(url).as_deref(), Some("abc123"));
    }

    #[test]
    fn parse_sync_setup_deep_link_percent_decodes_token() {
        let url = "jasper://sync-setup?token=a%20b%2Fc";
        assert_eq!(parse_sync_setup_deep_link(url).as_deref(), Some("a b/c"));
    }

    #[test]
    fn parse_sync_setup_deep_link_rejects_wrong_scheme_or_missing_token() {
        assert_eq!(
            parse_sync_setup_deep_link("https://sync-setup?token=x"),
            None
        );
        assert_eq!(
            parse_sync_setup_deep_link("jasper://sync-setup?next=/x"),
            None
        );
        assert_eq!(parse_sync_setup_deep_link("jasper://sync-setup"), None);
    }

    #[test]
    fn exchange_deep_link_token_round_trips_through_authtoken_endpoint() {
        let transport =
            MockTransport::new(r#"{"token":"long-lived","email":"","name":"","license":""}"#);
        let session = exchange_deep_link_token(&transport, "short-lived").unwrap();
        assert_eq!(session.token, "long-lived");
        let sent = transport.received.borrow();
        assert_eq!(sent[0].url, "https://sync.jasper.invalid/user/authtoken");
        assert_eq!(sent[0].body["token"], "short-lived");
    }

    #[test]
    fn has_active_subscription_true_when_any_entry_active() {
        let transport =
            MockTransport::new(r#"{"subscriptions":[{"active":false},{"active":true}]}"#);
        assert!(has_active_subscription(&transport, "tok").unwrap());
    }

    #[test]
    fn has_active_subscription_false_when_none_active() {
        let transport = MockTransport::new(r#"{"subscriptions":[{"active":false}]}"#);
        assert!(!has_active_subscription(&transport, "tok").unwrap());
    }

    #[test]
    fn vault_list_parses_entries() {
        let transport = MockTransport::new(
            r#"{"vaults":[{"id":"v1","name":"Notes","keyhash":"hh","salt":"ss","host":"h1","encryption_version":3}]}"#,
        );
        let vaults = vault_list(&transport, "tok").unwrap();
        assert_eq!(vaults.len(), 1);
        assert_eq!(vaults[0].id, "v1");
        assert_eq!(vaults[0].encryption_version, 3);
    }

    #[test]
    fn vault_access_request_carries_hex_keyhash_not_raw_key() {
        let raw_key = [7u8; 32];
        let req = build_vault_access_request("tok", "v1", "host1", &raw_key, 3).unwrap();
        let keyhash = req.body["keyhash"].as_str().unwrap();
        assert_eq!(keyhash.len(), 64, "32-byte keyhash hex-encodes to 64 chars");
        assert!(keyhash.chars().all(|c| c.is_ascii_hexdigit()));
        // The raw key bytes themselves must never appear in the request body.
        let raw_hex = hex_encode(&raw_key);
        assert_ne!(
            keyhash, raw_hex,
            "keyhash must be HKDF-derived, not the raw key"
        );
    }

    #[test]
    fn vault_access_succeeds_on_ok_response() {
        let raw_key = [1u8; 32];
        let transport = MockTransport::new(r#"{"ok":true}"#);
        assert!(vault_access(&transport, "tok", "v1", "host1", &raw_key, 3).is_ok());
    }

    #[test]
    fn vault_access_surfaces_server_rejection() {
        let raw_key = [1u8; 32];
        let transport = MockTransport::new(r#"{"error":"wrong keyhash"}"#);
        let err = vault_access(&transport, "tok", "v1", "host1", &raw_key, 3).unwrap_err();
        assert!(matches!(err, SyncRestError::ServerError(msg) if msg == "wrong keyhash"));
    }
}
