use crate::protocol::percent_decode_path;
use crate::sync::crypto;
use serde_json::{json, Value};

use super::types::{AccountSession, SyncHttpTransport, SyncRequest, SyncRestError, VaultListing};
use super::BASE_URL;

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
            "keyhash": hex_encode(&key_hash[..]),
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
        let transport = MockTransport::new(r#"{"token":"tok123","email":"a@b.com","name":"A"}"#);
        let session = sign_in(&transport, "a@b.com", "hunter2", None).unwrap();
        assert_eq!(
            session,
            AccountSession {
                token: "tok123".into(),
                email: "a@b.com".into(),
                name: "A".into(),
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
        let transport = MockTransport::new(r#"{"token":"long-lived","email":"","name":""}"#);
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
