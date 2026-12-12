//! CLI request parsing, vault resolution, and dispatch (EH-0006).
//!
//! This module is the **pure, I/O-free** core of the CLI subsystem. The tokio
//! socket daemon that actually reads/writes sockets lives in [`crate::cli_server`];
//! both the daemon and the single-instance plugin callback funnel through
//! [`dispatch_request`] so the two entry paths can't drift.
//!
//! ## Request shape
//! A CLI invocation looks like one of:
//!   - `jasper file=Notes/Welcome.md`
//!   - `jasper search="multi word query"`
//!   - `jasper vault=myvault file=Inbox/Todo.md`
//!   - `jasper toggle-bold`              (a bare command id)
//!   - `jasper`                          (tty → interactive; no-tty → no-op)
//!
//! `parse_cli_args` tokenizes (handling quoted values) and returns a
//! [`CliRequest`]. `resolve_target_vault` then maps the optional `vault=` arg +
//! the connection's `cwd` to a concrete registered vault. `dispatch_request`
//! emits the matching `cli://...` event for the frontend to act on.

mod args;
mod dispatch;
/// Vault verbs (create/append/prepend/rename/move/property:set/base:views/files).
pub mod ops;
mod ops_insert;
pub mod ops_periodic;
mod resolution;

pub use args::{parse_cli_args, split_line, CliRequest, VaultArg};
pub use dispatch::{dispatch_request, CliEmitter, DispatchOutcome};
pub use resolution::{resolve_target_vault, resolve_vault_by_basename, resolve_vault_containing};
