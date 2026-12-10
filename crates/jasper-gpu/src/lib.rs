//! Native Rust GPU frontend core and optional GPUI shell for Jasper.
//!
//! Designed around three core pillars:
//! - **Speed**: chunked line index (O(N/64) offset lookup), linear-time Markdown parsing,
//!   GPUI `list()` virtualization (only visible blocks are laid out), and direct GPU rendering.
//! - **Visibility**: WCAG-verified contrast palettes, deterministic typography, and frame telemetry.
//! - **Security**: `#![forbid(unsafe_code)]`, zero HTML/DOM/eval, strict link/path/BiDi validation.

#![forbid(unsafe_code)]

pub mod appearance;
pub mod buffer;
pub mod links;
pub mod markdown;
pub mod security;
pub mod telemetry;
pub mod theme;

#[cfg(feature = "gpui")]
pub mod gpui_app;

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use buffer::{EditDelta, Revision, TextBuffer};
use markdown::{parse_document, DocumentIr};
use security::SecurityError;
use telemetry::{FrameSample, FrameTelemetry};
use theme::{ContrastMode, ThemeId, ThemePalette, TypographyMetrics};

/// Source of process-unique session ids. Every new session's buffer starts at
/// `Revision(0)`, so a revision alone cannot tell two opened notes apart.
static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// Combined headless session state shared between unit tests and the GPUI window.
#[derive(Debug, Clone)]
pub struct DocumentSession {
    id: u64,
    pub path: String,
    pub buffer: TextBuffer,
    ir: DocumentIr,
    ir_revision: Option<Revision>,
    pub theme_id: ThemeId,
    pub contrast: ContrastMode,
    pub typography: TypographyMetrics,
    pub telemetry: FrameTelemetry,
}

impl DocumentSession {
    pub fn open(path: impl Into<String>, markdown: &str) -> Result<Self, SecurityError> {
        let rel = path.into();
        security::validate_vault_rel_path(&rel)?;
        let buffer = TextBuffer::from_str_checked(markdown)?;
        let mut session = Self {
            id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            path: rel,
            buffer,
            ir: DocumentIr::default(),
            ir_revision: None,
            theme_id: ThemeId::JasperDark,
            contrast: ContrastMode::Standard,
            typography: TypographyMetrics::default(),
            telemetry: FrameTelemetry::new(),
        };
        session.ensure_ir();
        Ok(session)
    }

    /// Render-cache key: changes when either the document or its content changes.
    pub fn cache_key(&self) -> (u64, Revision) {
        (self.id, self.buffer.revision())
    }

    pub fn palette(&self) -> ThemePalette {
        ThemePalette::for_theme(self.theme_id, self.contrast)
    }

    pub fn apply_edit(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<EditDelta, SecurityError> {
        self.buffer.apply_edit(range, replacement)
    }

    /// Re-parses the Markdown IR only when `buffer.revision()` has advanced.
    pub fn ensure_ir(&mut self) -> (&DocumentIr, u64) {
        let rev = self.buffer.revision();
        if self.ir_revision == Some(rev) {
            return (&self.ir, 0);
        }
        let started = Instant::now();
        self.ir = parse_document(&self.buffer);
        self.ir_revision = Some(rev);
        let parse_us = started.elapsed().as_micros() as u64;
        (&self.ir, parse_us)
    }

    pub fn ir(&self) -> &DocumentIr {
        &self.ir
    }

    pub fn record_frame(&mut self, sample: FrameSample) {
        self.telemetry.record(sample);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_caches_ir_until_buffer_revision_changes() {
        let mut session = DocumentSession::open("Notes/Home.md", "# Home\nHello").unwrap();
        let (_, first_parse_us) = session.ensure_ir();
        assert!(first_parse_us < 50_000);
        let (_, cached_parse_us) = session.ensure_ir();
        assert_eq!(cached_parse_us, 0);

        session.apply_edit(7..12, "Jasper").unwrap();
        let (ir, _) = session.ensure_ir();
        assert_eq!(ir.blocks.len(), 2);
    }

    #[test]
    fn cache_key_distinguishes_sessions_and_edits() {
        let mut a = DocumentSession::open("A.md", "# Same").unwrap();
        let b = DocumentSession::open("B.md", "# Same").unwrap();
        assert_eq!(a.buffer.revision(), b.buffer.revision());
        assert_ne!(a.cache_key(), b.cache_key());

        let before = a.cache_key();
        a.apply_edit(2..6, "Edited").unwrap();
        assert_ne!(a.cache_key(), before);
    }
}
