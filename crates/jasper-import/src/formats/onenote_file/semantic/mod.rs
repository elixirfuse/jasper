//! The semantic layer (port of the reference `semantic/` directory):
//! resolves the OneStore object graph into pages, page content, and the
//! typed readers over them.

// Binary-format parity layer: constants and structures mirror the
// reference format documentation wholesale; not every entry has a wired
// reader yet, and the unwired ones are kept for completeness.
#![allow(dead_code)]

pub(crate) mod content;
pub(crate) mod ink;
pub(crate) mod map;
pub(crate) mod object_space;
pub(crate) mod properties;
pub(crate) mod schema;
