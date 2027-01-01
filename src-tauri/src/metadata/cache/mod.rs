mod draft;
mod index;
mod query;
mod scanned;
pub(crate) mod types;

#[cfg(test)]
mod tests;

pub(crate) use scanned::scan_files;
pub use types::{BacklinkHit, FileMeta, FileMetadata, LinkRef, MetadataCache};
