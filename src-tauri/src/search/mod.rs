//! Full-text vault search with structured operators.
//!
//! Query syntax (all combinable in one query string):
//!   `path:Folder`     — file's vault-relative path contains "Folder"
//!   `file:name`       — file basename contains "name"
//!   `tag:#foo`        — file contains the tag "foo" (# optional)
//!   `line:42`         — match only line 42
//!   `section:Heading` — match only lines under that heading
//!   `[key]`           — frontmatter YAML key exists (any truthy value)
//!   `[key:value]`     — frontmatter key equals value (string comparison)
//!   bare terms        — matched as case-insensitive substrings in content

mod engine;
mod query;

pub(crate) use engine::{collect_all_files, collect_md_files, extract_frontmatter};
pub use engine::{search_vault, SearchHit};
pub use query::{parse_query, ParsedQuery, PropertyPredicate};
