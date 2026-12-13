//! Encrypted sync engine (EH-0009, TODO.md §15): client-side E2E crypto
//! pipeline plus the account/vault REST handshake client. The WebSocket op
//! protocol and 3-way merge are explicit follow-on bites, not implemented
//! here — see the EH-0009 card for the full slice plan.

/// Passphrase key derivation (scrypt -> HKDF) and AES-256-GCM note-chunk
/// encrypt/decrypt.
pub mod crypto;
/// Account sign-in / deep-link token capture / subscription & vault REST
/// handshake client (request building + response parsing behind a
/// pluggable transport — no live network I/O yet, see module docs).
pub mod rest;
/// Concrete HTTP transport (ureq) + session-token persistence (2026-07-10).
pub mod transport;
/// WebSocket op protocol (pull/push/delta framing) + delta reconciliation
/// utilities (2026-07-10).
pub mod ws;

/// Cloud-provider sync (private git, WebDAV): the engine, remote layout and
/// version history described in `docs/SYNC.md`. Unlike `rest`/`ws`/`transport`
/// above, it needs no Jasper-operated server.
pub mod cloud;
