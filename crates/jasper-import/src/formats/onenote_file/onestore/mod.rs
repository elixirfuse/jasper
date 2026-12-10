//! MS-ONESTORE binary layer (port of the reference `onestore/` directory):
//! little-endian readers, file headers, transaction log, file-node lists,
//! property sets, and the object-graph iterator, all bounds-checked with
//! step budgets for untrusted input.

// Binary-format parity layer: constants and structures mirror the
// reference format documentation wholesale; not every entry has a wired
// reader yet, and the unwired ones are kept for completeness.
#![allow(dead_code)]

pub(crate) mod binary;
pub(crate) mod constants;
pub(crate) mod file_header;
pub(crate) mod file_node_list;
pub(crate) mod objects;
pub(crate) mod options;
pub(crate) mod property_set;
pub(crate) mod revision_store;
pub(crate) mod transaction_log;
