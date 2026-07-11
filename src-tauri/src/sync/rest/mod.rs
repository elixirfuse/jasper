//! REST handshake client for the encrypted sync engine (EH-0009, TODO.md
//! §15, first vertical slice — continued).

/// Client endpoint implementations for signing up, signing in, and syncing vaults.
pub mod endpoints;
/// Data types and structures representing REST request/response bodies for the sync protocol.
pub mod types;

pub use endpoints::*;
pub use types::*;

/// Placeholder REST base URL. No Jasper sync server exists yet — swap for a
/// real, provisioned endpoint (with its own sign-off) once one exists.
/// Never point this at a third party's production service.
pub const BASE_URL: &str = "https://sync.jasper.invalid";
