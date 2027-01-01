//! Full-text vault search with structured operators.
//!
//! Query syntax (all combinable in one query string):
//!   `path:Folder`     — file's vault-relative path contains "Folder"
//!   `file:name`       — file basename contains "name"
//!   `tag:#foo`        — file has the tag "foo" or a nested "foo/x", in its text or
//!                       frontmatter (# optional)
//!   `line:42`         — match only line 42
//!   `section:Heading` — match only lines under that heading
//!   `[key]`           — frontmatter YAML key exists (any truthy value)
//!   `[key:value]`     — frontmatter key equals value (string comparison)
//!   bare terms        — case-insensitive substrings, each anywhere in the note or
//!                       its file name (with `line:`/`section:`, in those lines)
//!   `/regex/`         — case-insensitive match on any one line (`bases::regex_lite` subset)

mod engine;
mod exclude;
mod mentions;
mod query;
mod rank;
mod scan;

pub use engine::{search_vault, SearchHit, SearchResults};
pub use exclude::{excluded_patterns, is_excluded};
pub use mentions::unlinked_mentions;
pub use query::{parse_query, ParsedQuery, PropertyPredicate};
