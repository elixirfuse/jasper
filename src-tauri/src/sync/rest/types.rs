use crate::sync::crypto::SyncCryptoError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
