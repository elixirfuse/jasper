//! Safety limits for malformed or hostile files (port of `options.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

/// Budgets bounding how much of a hostile file this reader will walk.
#[derive(Debug, Clone)]
pub struct ReaderOptions {
    pub max_file_node_list_fragments: u64,
    pub max_file_nodes: u64,
    pub max_transaction_log_fragments: u64,
    pub max_transaction_entries: u64,
    pub max_objects: u64,
    pub max_properties_per_object: u64,
    pub max_property_set_depth: u32,
    pub max_page_graph_nodes: usize,
    pub max_ink_path_values: u64,
    /// Handwriting points kept per section (16 bytes each while mapped).
    pub max_ink_points: usize,
    pub max_asset_bytes: u64,
    pub max_total_asset_bytes: u64,
    pub strict_header_validation: bool,
    pub validate_transaction_checksums: bool,
}

impl Default for ReaderOptions {
    fn default() -> Self {
        Self {
            max_file_node_list_fragments: 100_000,
            max_file_nodes: 2_000_000,
            max_transaction_log_fragments: 100_000,
            max_transaction_entries: 4_000_000,
            max_objects: 1_000_000,
            max_properties_per_object: 65_536,
            max_property_set_depth: 128,
            max_page_graph_nodes: 100_000,
            max_ink_path_values: 1_000_000,
            max_ink_points: 5_000_000,
            max_asset_bytes: 64 * 1024 * 1024,
            max_total_asset_bytes: 256 * 1024 * 1024,
            strict_header_validation: true,
            validate_transaction_checksums: true,
        }
    }
}

/// A non-fatal header observation.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub offset: Option<u64>,
}
