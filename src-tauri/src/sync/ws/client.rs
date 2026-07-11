use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use super::types::{ClientMessage, ServerMessage, SyncItem, SyncWsError};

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
