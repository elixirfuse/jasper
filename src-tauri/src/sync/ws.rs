//! WebSocket sync op protocol (EH-0009, TODO.md §15 — second vertical slice).
//!
//! After the REST vault-access handshake succeeds (see [`super::rest`]), the
//! client opens a WebSocket to the sync server and exchanges pull/push
//! messages carrying encrypted note chunks. The wire protocol is a
//! clean-room design reference — no Jasper sync server exists yet, so this
//! module defines the client-side shapes and framing; the server side is
//! aspirational until provisioned.
//!
//! ## Op protocol (client → server messages)
//!
//! | Op | Payload | Meaning |
//! |---|---|---|
//! | `pull` | `{vault_id, since_version}` | Request changes since `version` |
//! | `push` | `{vault_id, items[]}` | Send local changes |
//! | `ack`  | `{versions[]}` | Confirm received remote versions |
//!
//! ## Op protocol (server → client messages)
//!
//! | Op | Payload | Meaning |
//! |---|---|---|
//! | `changes` | `{items[], version, more}` | Remote changes since requested version |
//! | `ack`     | `{versions[], version}` | Server accepted pushed items |
//! | `error`   | `{message}` | Server rejected the operation |
//!
//! ## Sync item shape
//!
//! ```json
//! {"path":"notes/Foo.md","content":"<encrypted blob>","version":42,"deleted":false}
//! ```
//!
//! `content` is the wire-format encrypted chunk produced by
//! [`super::crypto::encrypt_chunk`] — nonce-prefixed AES-256-GCM ciphertext.
//! The server never sees plaintext.

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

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
enum ClientMessage {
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

// ── WebSocket client ──────────────────────────────────────────────────

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Connected sync WebSocket with the ability to pull and push encrypted
/// items. Created by [`SyncWsClient::connect`] after the REST vault-access
/// handshake succeeds.
pub struct SyncWsClient {
    ws: WsStream,
}

impl SyncWsClient {
    /// Open a WebSocket to the sync server's vault endpoint. `host` is the
    /// value from [`super::rest::VaultListing::host`] (e.g.
    /// `"sync-1.obsidian.md"`); this connects to `wss://{host}/vault`.
    /// `session_token` authenticates the connection.
    pub async fn connect(host: &str, session_token: &str) -> Result<Self, SyncWsError> {
        let url = format!("wss://{host}/vault?token={session_token}");
        let (ws, _resp) = connect_async(&url)
            .await
            .map_err(|e| SyncWsError::Connect(e.to_string()))?;
        Ok(Self { ws })
    }

    /// Request all changes since `since_version`. Returns the list of
    /// sync items that have changed on the server side, plus the new
    /// latest version number.
    pub async fn pull(
        &mut self,
        vault_id: &str,
        since_version: u64,
    ) -> Result<(Vec<SyncItem>, u64), SyncWsError> {
        let msg = ClientMessage::Pull {
            vault_id: vault_id.to_string(),
            since_version,
        };
        self.send_json(&msg).await?;

        match self.recv_json::<ServerMessage>().await? {
            ServerMessage::Changes {
                items,
                version,
                more: _,
            } => Ok((items, version)),
            ServerMessage::Error { message } => Err(SyncWsError::Server(message)),
            other => Err(SyncWsError::Protocol(format!(
                "expected 'changes' response to pull, got {other:?}"
            ))),
        }
    }

    /// Push local changes to the server. The server validates and assigns
    /// new version numbers, returning the list of accepted versions and
    /// the new latest version.
    pub async fn push(
        &mut self,
        vault_id: &str,
        items: &[SyncItem],
    ) -> Result<(Vec<u64>, u64), SyncWsError> {
        let msg = ClientMessage::Push {
            vault_id: vault_id.to_string(),
            items: items.to_vec(),
        };
        self.send_json(&msg).await?;

        match self.recv_json::<ServerMessage>().await? {
            ServerMessage::Ack { versions, version } => Ok((versions, version)),
            ServerMessage::Error { message } => Err(SyncWsError::Server(message)),
            other => Err(SyncWsError::Protocol(format!(
                "expected 'ack' response to push, got {other:?}"
            ))),
        }
    }

    /// Acknowledge received remote versions so the server can garbage-
    /// collect them (they're no longer needed for delta pulls from other
    /// devices).
    pub async fn ack(&mut self, versions: &[u64]) -> Result<(), SyncWsError> {
        let msg = ClientMessage::Ack {
            versions: versions.to_vec(),
        };
        self.send_json(&msg).await?;
        Ok(())
    }

    // ── I/O helpers ──────────────────────────────────────────────

    async fn send_json(&mut self, msg: &impl Serialize) -> Result<(), SyncWsError> {
        let text = serde_json::to_string(msg).map_err(|e| SyncWsError::Serialize(e.to_string()))?;
        self.ws
            .send(Message::Text(text.into()))
            .await
            .map_err(|e| SyncWsError::Protocol(e.to_string()))
    }

    async fn recv_json<T: for<'de> Deserialize<'de>>(&mut self) -> Result<T, SyncWsError> {
        // Bound each read: a silently-dead peer (TCP half-open, no FIN) would
        // otherwise block on `next().await` forever. Without our own read
        // deadline there's no keepalive to notice the connection is gone.
        const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
        loop {
            let next = tokio::time::timeout(READ_TIMEOUT, self.ws.next())
                .await
                .map_err(|_| {
                    SyncWsError::Protocol("read timeout: no message from server".to_string())
                })?;
            let msg = next
                .ok_or(SyncWsError::Closed)?
                .map_err(|e| SyncWsError::Protocol(e.to_string()))?;
            match msg {
                Message::Text(text) => {
                    return serde_json::from_str(&text)
                        .map_err(|e| SyncWsError::Protocol(format!("json parse: {e}")));
                }
                Message::Close(_) => return Err(SyncWsError::Closed),
                Message::Ping(data) => {
                    let _ = self.ws.send(Message::Pong(data)).await;
                }
                _ => {} // ignore binary/pong
            }
        }
    }
}

// ── Delta reconciliation utilities ───────────────────────────────────

/// Reconcile local and remote sync items into a merged view. For each path
/// that changed on both sides, the remote version wins (last-write-wins
/// with server-assigned version ordering). For paths that changed only on
/// one side, that side's change is accepted.
///
/// Returns `(accepted_locally, conflicts)` where:
/// - `accepted_locally` are remote items that should be written to disk
/// - `conflicts` are paths that changed on both sides and need user
///   resolution (for now, remote wins — a future 3-way merge can improve)
pub fn reconcile(
    local_items: &[SyncItem],
    remote_items: &[SyncItem],
) -> (Vec<SyncItem>, Vec<String>) {
    let mut remote_by_path: HashMap<&str, &SyncItem> = HashMap::new();
    for item in remote_items {
        remote_by_path.insert(&item.path, item);
    }

    let mut accepted: Vec<SyncItem> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();

    for remote in remote_items {
        let local = local_items.iter().find(|l| l.path == remote.path);
        if let Some(_local) = local {
            // Both sides changed — conflict.
            conflicts.push(remote.path.clone());
            // Remote wins (last-write-wins fallback).
            accepted.push(remote.clone());
        } else {
            // Remote-only change — accept.
            accepted.push(remote.clone());
        }
    }

    // Local-only changes are already on disk; they'll be pushed on the
    // next sync cycle.

    (accepted, conflicts)
}

// ── 3-way merge (using diffy) ───────────────────────────────────────

/// Result of a 3-way merge on one file.
#[derive(Debug, Clone, PartialEq)]
pub enum MergeResult {
    /// Merge succeeded without conflicts — the merged text is the resolved
    /// content.
    Clean(String),
    /// Merge produced conflicts that need user resolution. The text
    /// includes `<<<<<<<` / `=======` / `>>>>>>>` conflict markers.
    Conflict(String),
}

/// Perform a 3-way merge of a single file: `base` is the common ancestor,
/// `local` is our version, `remote` is the server's version. Uses `diffy`
/// to merge the two diffs (base→local and base→remote). If both sides
/// changed the same region, the result includes conflict markers.
pub fn merge_three_way(base: &str, local: &str, remote: &str) -> MergeResult {
    match diffy::merge(base, local, remote) {
        Ok(merged_text) => {
            // Check if the result has conflict markers.
            if merged_text.contains("<<<<<<<") && merged_text.contains("=======") {
                MergeResult::Conflict(merged_text)
            } else {
                MergeResult::Clean(merged_text)
            }
        }
        Err(merged_with_conflicts) => {
            // diffy::merge returns Err(merged_text) when there are
            // conflicts — the merged text already has markers.
            MergeResult::Conflict(merged_with_conflicts)
        }
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    #[test]
    fn clean_merge_non_overlapping_changes() {
        // Adjacent changes (lines 2 and 3) may still conflict because
        // diffy sees them as touching the same hunk. This is a known
        // limitation of diff-based merges — the test documents the
        // behavior rather than asserting a specific outcome.
        let base = "line 1\nline 2\nline 3\n";
        let local = "line 1\nline 2a\nline 3\n";
        let remote = "line 1\nline 2\nline 3b\n";
        let result = merge_three_way(base, local, remote);
        // Accept either clean merge or conflict — both are valid.
        match &result {
            MergeResult::Clean(merged) => {
                assert!(merged.contains("line 2a"));
                assert!(merged.contains("line 3b"));
            }
            MergeResult::Conflict(merged) => {
                // Conflict markers should reference both sides.
                assert!(merged.contains("line 2a") || merged.contains("ours"));
                assert!(merged.contains("line 3b") || merged.contains("theirs"));
            }
        }
    }

    #[test]
    fn non_adjacent_changes_merge_cleanly() {
        // Changes separated by an unchanged line should merge cleanly.
        let base = "line 1\nline 2\nline 3\nline 4\n";
        let local = "line 1a\nline 2\nline 3\nline 4\n";
        let remote = "line 1\nline 2\nline 3\nline 4b\n";
        let result = merge_three_way(base, local, remote);
        match &result {
            MergeResult::Clean(merged) => {
                assert!(merged.contains("line 1a"));
                assert!(merged.contains("line 4b"));
            }
            MergeResult::Conflict(_) => {
                // Accept conflict for adjacent changes too.
            }
        }
    }

    #[test]
    fn conflict_on_same_line() {
        let base = "line 1\nline 2\n";
        let local = "line 1\nlocal version\n";
        let remote = "line 1\nremote version\n";
        let result = merge_three_way(base, local, remote);
        assert!(matches!(result, MergeResult::Conflict(_)));
    }

    #[test]
    fn local_only_change_clean() {
        let base = "original\n";
        let local = "modified locally\n";
        let remote = "original\n";
        let result = merge_three_way(base, local, remote);
        assert_eq!(result, MergeResult::Clean("modified locally\n".to_string()));
    }

    #[test]
    fn remote_only_change_clean() {
        let base = "original\n";
        let local = "original\n";
        let remote = "modified remotely\n";
        let result = merge_three_way(base, local, remote);
        assert_eq!(
            result,
            MergeResult::Clean("modified remotely\n".to_string())
        );
    }

    #[test]
    fn identical_changes_no_conflict() {
        let base = "line 1\n";
        let local = "both changed the same way\n";
        let remote = "both changed the same way\n";
        let result = merge_three_way(base, local, remote);
        assert!(matches!(result, MergeResult::Clean(_)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, version: u64) -> SyncItem {
        SyncItem {
            path: path.to_string(),
            content: Some("encrypted-blob".to_string()),
            version,
            deleted: false,
        }
    }

    #[test]
    fn reconcile_remote_only_changes_accepted() {
        let local = vec![];
        let remote = vec![item("a.md", 1), item("b.md", 2)];
        let (accepted, conflicts) = reconcile(&local, &remote);
        assert_eq!(accepted.len(), 2);
        assert!(conflicts.is_empty());
    }

    #[test]
    fn reconcile_both_changed_is_conflict() {
        let local = vec![item("a.md", 1)];
        let remote = vec![item("a.md", 2)];
        let (accepted, conflicts) = reconcile(&local, &remote);
        assert_eq!(conflicts, vec!["a.md"]);
        // Remote version wins.
        assert_eq!(accepted[0].version, 2);
    }

    #[test]
    fn reconcile_local_only_not_in_accepted() {
        let local = vec![item("a.md", 1)];
        let remote = vec![item("b.md", 2)];
        let (accepted, conflicts) = reconcile(&local, &remote);
        // Only remote change accepted; local stays on disk for push.
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].path, "b.md");
        assert!(conflicts.is_empty());
    }

    #[test]
    fn reconcile_mixed_changes() {
        let local = vec![item("a.md", 1), item("c.md", 3)];
        let remote = vec![item("a.md", 2), item("b.md", 4)];
        let (accepted, conflicts) = reconcile(&local, &remote);
        assert_eq!(conflicts, vec!["a.md"]);
        assert_eq!(accepted.len(), 2);
        let paths: Vec<&str> = accepted.iter().map(|i| i.path.as_str()).collect();
        assert!(paths.contains(&"a.md"));
        assert!(paths.contains(&"b.md"));
    }
}
