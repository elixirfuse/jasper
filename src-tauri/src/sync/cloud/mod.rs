//! Cloud-provider sync: Obsidian-style vault sync and version history over
//! storage the user already owns (a private git repository, a WebDAV share).
//!
//! There is no Jasper sync server. Obsidian's server arbitrates every change
//! (it assigns ids, pushes to connected devices, keeps every version); here
//! that role is replaced by a write-ownership rule: every object on the
//! remote is either immutable ([`object`] version objects, deletion-log
//! entries) or written by exactly one device ([`tables`]). Nothing needs a
//! lock, a compare-and-swap or a coordinator, so one [`engine`] runs
//! unchanged over every [`store`] backend.
//!
//! Trust boundary: everything read from a remote is untrusted input. It is
//! size-capped, validated and hash-checked before it can influence the vault,
//! and a remote can only ever name paths that pass [`keys::is_syncable`], so
//! it can never plant a `.jasper/` plugin, theme or settings file.

pub mod actions;
pub mod cycle;
pub mod engine;
pub mod git;
pub mod history;
pub mod io;
pub mod keys;
pub mod lineage;
pub mod merge;
pub mod object;
pub mod plan;
pub mod remote;
pub mod runner;
pub mod state;
pub mod store;
pub mod tables;
pub mod ulid;
pub mod vault_io;
pub mod webdav;
mod webdav_xml;

#[cfg(test)]
pub mod dav_server;
#[cfg(test)]
pub mod harness;
#[cfg(test)]
pub mod mem;
