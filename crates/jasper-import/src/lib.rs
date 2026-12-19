//! # jasper-import
//!
//! Import engine for [jasper]: converts notes from third-party export
//! formats into plain markdown notes (with YAML frontmatter) in a jasper
//! vault.
//!
//! The crate is a portable core with no UI, no async runtime, and no
//! network stack of its own:
//!
//! - hosts walk a [`model::SourceRoot`] snapshot of the export
//!   ([`SourceFolder::from_disk`] for filesystems, in-memory files for zip
//!   containers and FFI hosts),
//! - importers ([`formats::FormatImporter`]) convert the source tree and
//!   write through a [`vault::VaultWriter`],
//! - progress and cancellation flow through [`context::ImportContext`],
//! - network-backed importers take a caller-supplied
//!   [`http::HttpTransport`], so desktop and mobile hosts inject their own
//!   HTTP stack.
//!
//! The same core is exposed over a C ABI by the `jasper-import-ffi` crate
//! for Swift and Android hosts.
//!
//! [jasper]: https://github.com/whit3rabbit/jasper

pub mod context;
pub mod encoding;
pub mod error;
pub mod formats;
pub mod html_to_md;
pub mod http;
pub mod markdown_output;
pub mod mime;
pub mod model;
pub mod options;
pub mod options_spec;
pub mod protobuf_lite;
pub(crate) mod scan;
pub mod source_ids;
pub mod template;
pub mod time;
pub mod util;
pub mod vault;
pub mod yaml;
pub mod zipio;

pub use context::{ImportContext, ImportHooks, ImportLogEntry, ImportStats};
pub use error::{ImportError, Result};
pub use formats::{detect_format, importer_for, FormatId, FormatImporter};
pub use http::{
    clear_default_transport as clear_default_http_transport,
    default_transport as default_http_transport,
    set_default_transport as set_default_http_transport, HttpRequest, HttpResponse, HttpTransport,
};
pub use model::{MemoryLoader, SourceEntry, SourceFile, SourceFolder, SourceLoader, SourceRoot};
pub use options::{DuplicateHandling, ImportOptions};
pub use options_spec::{
    spec_for, validate_format_options, FormatSpec, OptionKind, OptionSpec, PickKind, SharedSupport,
};
pub use time::FileTimes;
pub use vault::{
    base_name, normalize_vault_path, parent_of, validate_import_source, FsVaultWriter,
    MemoryVaultWriter, VaultWriter,
};

/// Version of the import engine.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
