use serde::{Deserialize, Serialize};

/// Errors from the WebSocket sync protocol.
#[derive(Debug, thiserror::Error)]
pub enum SyncWsError {
    #[error("websocket connect failed: {0}")]
    Connect(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("serialization error: {0}")]
    Serialize(String),
    #[error("server error: {0}")]
    Server(String),
    #[error("connection closed unexpectedly")]
    Closed,
}

/// One sync item: a file or deletion tracked by the sync engine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SyncItem {
    /// Vault-relative path (e.g. `"notes/Foo.md"`).
    pub path: String,
    /// Encrypted content blob (wire format from `encrypt_chunk`), or `null`
    /// for a tombstone (file was deleted).
    pub content: Option<String>,
    /// Monotonic version number assigned by the server when this change
    /// was accepted. Clients track their highest-seen version to request
    /// delta pulls.
    pub version: u64,
    /// If true, the file was deleted at this version.
    #[serde(default)]
    pub deleted: bool,
}

/// One message sent from the client to the server over the WebSocket.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "op")]
pub(crate) enum ClientMessage {
    #[serde(rename = "pull")]
    Pull {
        vault_id: String,
        since_version: u64,
    },
    #[serde(rename = "push")]
    Push {
        vault_id: String,
        items: Vec<SyncItem>,
    },
    #[serde(rename = "ack")]
    Ack { versions: Vec<u64> },
}

/// One message received from the server over the WebSocket.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op")]
pub enum ServerMessage {
    #[serde(rename = "changes")]
    Changes {
        items: Vec<SyncItem>,
        version: u64,
        #[serde(default)]
        more: bool,
    },
    #[serde(rename = "ack")]
    Ack { versions: Vec<u64>, version: u64 },
    #[serde(rename = "error")]
    Error { message: String },
}
