//! Format registry: the importers this engine ships, their identities,
//! and dispatch.
//!
//! Each format lives in its own module under [`formats`] and implements
//! [`FormatImporter`]. The desktop app (and the FFI layer) enumerate
//! [`FormatId::all`], let the user pick sources, then run
//! [`importer_for(id).import(...)`]. [`detect_format`] offers a best-effort
//! guess from the picked source tree (mirroring the reference importer's
//! auto-detection heuristics).

pub mod airtable_api;
pub mod apple_journal;
pub mod apple_notes;
pub mod base;
pub mod bear;
pub mod csv;
pub mod evernote_enex;
pub mod html;
pub mod keep_json;
pub mod logseq;
pub mod markdown_folder;
pub mod notion;
pub mod notion_api;
pub mod onenote;
pub mod onenote_file;
pub mod roam_json;
pub mod samsung_notes;
pub mod textbundle;
pub mod tomboy;

use crate::context::ImportContext;
use crate::error::Result;
use crate::model::SourceRoot;
use crate::options::ImportOptions;
use crate::vault::VaultWriter;

/// Every import format this engine supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormatId {
    /// Airtable (API import).
    AirtableApi,
    /// Apple Journal export.
    AppleJournal,
    /// Apple Notes (local database).
    AppleNotes,
    /// Bear (`bear2bk` backup).
    Bear,
    /// CSV files rendered to notes.
    Csv,
    /// Evernote ENEX export.
    EvernoteEnex,
    /// HTML files or a zip of HTML files.
    Html,
    /// Google Keep takeout.
    KeepJson,
    /// Logseq graph folder.
    Logseq,
    /// A folder of existing markdown files.
    MarkdownFolder,
    /// Notion HTML/zip export.
    Notion,
    /// Notion (API import).
    NotionApi,
    /// OneNote (local .onepkg2/.one export or backup folder).
    OneNoteFile,
    /// OneNote (Microsoft Graph API).
    OneNote,
    /// Roam Research JSON export.
    RoamJson,
    /// Samsung Notes backup.
    SamsungNotes,
    /// TextBundle / TextPack bundles.
    Textbundle,
    /// Tomboy Notes (`.note` XML).
    Tomboy,
}

impl FormatId {
    /// Every format, in stable display order.
    pub fn all() -> &'static [FormatId] {
        &[
            FormatId::AirtableApi,
            FormatId::AppleJournal,
            FormatId::AppleNotes,
            FormatId::Bear,
            FormatId::Csv,
            FormatId::EvernoteEnex,
            FormatId::Html,
            FormatId::KeepJson,
            FormatId::Logseq,
            FormatId::MarkdownFolder,
            FormatId::Notion,
            FormatId::NotionApi,
            FormatId::OneNoteFile,
            FormatId::OneNote,
            FormatId::RoamJson,
            FormatId::SamsungNotes,
            FormatId::Textbundle,
            FormatId::Tomboy,
        ]
    }

    /// Stable machine identifier (FFI-safe, never localized).
    pub fn id(&self) -> &'static str {
        match self {
            FormatId::AirtableApi => "airtable-api",
            FormatId::AppleJournal => "apple-journal",
            FormatId::AppleNotes => "apple-notes",
            FormatId::Bear => "bear",
            FormatId::Csv => "csv",
            FormatId::EvernoteEnex => "evernote-enex",
            FormatId::Html => "html",
            FormatId::KeepJson => "keep-json",
            FormatId::Logseq => "logseq",
            FormatId::MarkdownFolder => "markdown",
            FormatId::Notion => "notion",
            FormatId::NotionApi => "notion-api",
            FormatId::OneNoteFile => "onenote-file",
            FormatId::OneNote => "onenote",
            FormatId::RoamJson => "roam-json",
            FormatId::SamsungNotes => "samsung-notes",
            FormatId::Textbundle => "textbundle",
            FormatId::Tomboy => "tomboy",
        }
    }

    /// Human-facing name (English; hosts localize by `id`).
    pub fn label(&self) -> &'static str {
        match self {
            FormatId::AirtableApi => "Airtable",
            FormatId::AppleJournal => "Apple Journal",
            FormatId::AppleNotes => "Apple Notes",
            FormatId::Bear => "Bear",
            FormatId::Csv => "CSV",
            FormatId::EvernoteEnex => "Evernote",
            FormatId::Html => "HTML files",
            FormatId::KeepJson => "Google Keep",
            FormatId::Logseq => "Logseq",
            FormatId::MarkdownFolder => "Markdown folder",
            FormatId::Notion => "Notion",
            FormatId::NotionApi => "Notion API",
            FormatId::OneNoteFile => "OneNote (local export)",
            FormatId::OneNote => "OneNote",
            FormatId::RoamJson => "Roam Research",
            FormatId::SamsungNotes => "Samsung Notes",
            FormatId::Textbundle => "TextBundle",
            FormatId::Tomboy => "Tomboy Notes",
        }
    }
}

/// One importable format: identity plus the conversion entry point.
pub trait FormatImporter: Send + Sync {
    /// Which format this importer handles.
    fn id(&self) -> FormatId;

    /// File extensions the format uses for file-chooser filtering.
    /// Empty for folder/network pickers.
    fn extensions(&self) -> &'static [&'static str];

    /// Default vault-relative output folder name, appended under the user's
    /// chosen output location.
    fn default_output_folder(&self) -> &'static str;

    /// Short English description (hosts localize by format id).
    fn description(&self) -> &'static str;

    /// Run the import. Implementations report progress/failures through
    /// `ctx`, read the picked source tree from `source`, honor `opts`,
    /// and write notes through `vault`. Return `Err` only for fatal
    /// failures (unreadable source, missing configuration); per-item
    /// failures go to the log instead.
    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()>;
}

/// Logs what the source walk could not read before running the real
/// importer. The walk happens in the host, before any [`ImportContext`]
/// exists, and every host runs an import through [`importer_for`].
struct ReportingImporter(Box<dyn FormatImporter>);

impl FormatImporter for ReportingImporter {
    fn id(&self) -> FormatId {
        self.0.id()
    }

    fn extensions(&self) -> &'static [&'static str] {
        self.0.extensions()
    }

    fn default_output_folder(&self) -> &'static str {
        self.0.default_output_folder()
    }

    fn description(&self) -> &'static str {
        self.0.description()
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        for folder in source.too_deep_folders() {
            ctx.report_skipped(
                &folder.fullpath,
                Some(format!(
                    "nested more than {} folders deep; its contents were not read",
                    crate::model::MAX_DISK_FOLDER_DEPTH
                )),
            );
        }
        self.0.import(ctx, source, opts, vault)
    }
}

/// Construct the importer for a format id.
pub fn importer_for(id: FormatId) -> Box<dyn FormatImporter> {
    Box::new(ReportingImporter(bare_importer_for(id)))
}

fn bare_importer_for(id: FormatId) -> Box<dyn FormatImporter> {
    match id {
        FormatId::AirtableApi => Box::new(airtable_api::AirtableApiImporter),
        FormatId::AppleJournal => Box::new(apple_journal::AppleJournalImporter),
        FormatId::AppleNotes => Box::new(apple_notes::AppleNotesImporter),
        FormatId::Bear => Box::new(bear::BearImporter),
        FormatId::Csv => Box::new(csv::CsvImporter),
        FormatId::EvernoteEnex => Box::new(evernote_enex::EvernoteEnexImporter),
        FormatId::Html => Box::new(html::HtmlImporter),
        FormatId::KeepJson => Box::new(keep_json::KeepJsonImporter),
        FormatId::Logseq => Box::new(logseq::LogseqImporter),
        FormatId::MarkdownFolder => Box::new(markdown_folder::MarkdownFolderImporter),
        FormatId::Notion => Box::new(notion::NotionImporter),
        FormatId::NotionApi => Box::new(notion_api::NotionApiImporter),
        FormatId::OneNoteFile => Box::new(onenote_file::OneNoteFileImporter),
        FormatId::OneNote => Box::new(onenote::OneNoteImporter),
        FormatId::RoamJson => Box::new(roam_json::RoamJsonImporter),
        FormatId::SamsungNotes => Box::new(samsung_notes::SamsungNotesImporter),
        FormatId::Textbundle => Box::new(textbundle::TextbundleImporter),
        FormatId::Tomboy => Box::new(tomboy::TomboyImporter),
    }
}

/// Best-effort format detection from a picked source tree. Returns `None`
/// when nothing matches confidently. Detection looks at extension
/// distributions and marker files (see each format module's `detect`
/// helper for the specifics).
pub fn detect_format(source: &SourceRoot) -> Option<FormatId> {
    let files = source.files();
    let count = |pred: &dyn Fn(&crate::model::SourceFile) -> bool| -> usize {
        files.iter().filter(|f| pred(f)).count()
    };

    // Marker-based detection first. An Obsidian vault is Markdown whatever
    // else it holds: its settings JSON and attachments must not decide.
    let is_md = |f: &crate::model::SourceFile| matches!(f.extension.as_str(), "md" | "markdown");
    let picked = source.folders();
    if picked
        .iter()
        .any(|f| child_folder(f, ".obsidian").is_some())
        && files.iter().any(|f| is_md(f))
    {
        return Some(FormatId::MarkdownFolder);
    }
    if picked.len() == 1 && is_logseq_graph(picked[0]) {
        return Some(FormatId::Logseq);
    }
    if picked.iter().any(|f| is_textbundle_folder(f)) {
        return Some(FormatId::Textbundle);
    }
    if files
        .iter()
        .any(|f| f.basename == "source" && f.extension == "json")
    {
        // TextBundle manifest.
        return Some(FormatId::Textbundle);
    }
    if files.iter().any(|f| {
        f.name.eq_ignore_ascii_case("keep.json")
            || (f.extension == "json" && f.basename.starts_with("keep."))
    }) {
        return Some(FormatId::KeepJson);
    }
    if !files.iter().any(|f| is_md(f)) && holds_keep_notes(&files) {
        return Some(FormatId::KeepJson);
    }
    if files
        .iter()
        .any(|f| f.basename == "note" && f.extension == "json")
        && files.iter().any(|f| f.name == "AllPhotos")
    {
        return Some(FormatId::AppleJournal);
    }
    if files
        .iter()
        .any(|f| f.name == "Content.json" && f.extension == "json")
    {
        return Some(FormatId::SamsungNotes);
    }

    // Extension-distribution detection.
    let (jsons, htmls, enex, csvs, md, textbundle, tomboy, bear, onenote_file, sdocx, sqlite, zips) = (
        count(&|f| f.extension == "json"),
        count(&|f| matches!(f.extension.as_str(), "html" | "htm")),
        count(&|f| f.extension == "enex"),
        count(&|f| f.extension == "csv"),
        count(&is_md),
        count(&|f| matches!(f.extension.as_str(), "textbundle" | "textpack")),
        count(&|f| f.extension == "note"),
        count(&|f| f.extension == "bear2bk"),
        count(&|f| matches!(f.extension.as_str(), "one" | "onepkg" | "onepkg2")),
        count(&|f| f.extension == "sdocx"),
        count(&|f| matches!(f.extension.as_str(), "sqlite" | "store")),
        count(&|f| f.extension == "zip"),
    );

    if enex > 0 {
        return Some(FormatId::EvernoteEnex);
    }
    if bear > 0 {
        return Some(FormatId::Bear);
    }
    if onenote_file > 0 {
        return Some(FormatId::OneNoteFile);
    }
    if sdocx > 0 {
        return Some(FormatId::SamsungNotes);
    }
    if sqlite > 0 {
        return Some(FormatId::AppleNotes);
    }
    if textbundle > 0 {
        return Some(FormatId::Textbundle);
    }
    if csvs > md && jsons == 0 {
        return Some(FormatId::Csv);
    }
    if tomboy > 0 {
        return Some(FormatId::Tomboy);
    }

    // Stream central-directory entry names for `.zip` containers (no full read).
    if zips > 0 {
        for file in files.iter().filter(|f| f.extension == "zip") {
            let entries = crate::zipio::ZipSource::peek_entry_names(file, 128);
            if let Some(detected) = classify_zip_entries(&entries) {
                return Some(detected);
            }
        }
    }

    if htmls > md && htmls >= jsons {
        return Some(FormatId::Html);
    }
    if md > 0 {
        return Some(FormatId::MarkdownFolder);
    }
    if jsons > 0 && htmls == 0 {
        return Some(FormatId::RoamJson);
    }
    None
}

fn child_folder<'a>(
    folder: &'a crate::model::SourceFolder,
    name: &str,
) -> Option<&'a crate::model::SourceFolder> {
    let mut folders = folder.folders().into_iter();
    folders.find(|f| f.name.eq_ignore_ascii_case(name))
}

/// The layout the Logseq importer reads. It takes notes from `pages/` and
/// `journals/` only, so guessing Logseq for other Markdown imports nothing.
fn is_logseq_graph(root: &crate::model::SourceFolder) -> bool {
    let has_config = child_folder(root, "logseq")
        .is_some_and(|f| f.files().iter().any(|f| f.name == "config.edn"));
    has_config
        || (child_folder(root, "pages").is_some() && child_folder(root, "journals").is_some())
}

/// An unpacked bundle: `Name.textbundle`, or its two required files.
fn is_textbundle_folder(folder: &crate::model::SourceFolder) -> bool {
    if folder.name.to_ascii_lowercase().ends_with(".textbundle") {
        return true;
    }
    let holds = |names: &[&str]| {
        folder.children.iter().any(|entry| {
            entry
                .as_file()
                .is_some_and(|f| names.contains(&f.name.as_str()))
        })
    };
    holds(&["info.json"]) && holds(&["text.md", "text.markdown"])
}

/// Whether an unpacked Takeout `Keep` folder was picked. It holds one
/// `.json` and one `.html` per note and no marker file, so a few of the
/// `.json` files are read.
fn holds_keep_notes(files: &[&crate::model::SourceFile]) -> bool {
    const MAX_PROBES: usize = 8;
    files
        .iter()
        .filter(|f| f.extension == "json")
        .take(MAX_PROBES)
        .filter_map(|f| read_probe(f))
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .any(|note| note.get("userEditedTimestampUsec").is_some())
}

/// A small file's bytes; `None` for anything too large to be read just to
/// guess a format.
fn read_probe(file: &crate::model::SourceFile) -> Option<Vec<u8>> {
    use std::io::Read;
    const MAX_PROBE_BYTES: u64 = 256 * 1024;
    let bytes = match file.open_seekable() {
        Some(reader) => {
            let mut bytes = Vec::new();
            let mut limited = reader.ok()?.take(MAX_PROBE_BYTES + 1);
            limited.read_to_end(&mut bytes).ok()?;
            bytes
        }
        None => file.read_bytes().ok()?,
    };
    (bytes.len() as u64 <= MAX_PROBE_BYTES).then_some(bytes)
}

fn classify_zip_entries(entries: &[String]) -> Option<FormatId> {
    if entries.is_empty() {
        return None;
    }
    let has_info_json = entries
        .iter()
        .any(|e| e == "info.json" || e.ends_with("/info.json"));
    let has_text_md = entries.iter().any(|e| {
        e == "text.md"
            || e == "text.markdown"
            || e.ends_with("/text.md")
            || e.ends_with("/text.markdown")
    });
    if has_info_json && has_text_md {
        return Some(FormatId::Textbundle);
    }
    if entries
        .iter()
        .any(|e| e == "Content.json" || e.ends_with("/Content.json") || e.ends_with(".sdocx"))
    {
        return Some(FormatId::SamsungNotes);
    }
    if entries
        .iter()
        .any(|e| (e.starts_with("Keep/") || e.contains("/Keep/")) && e.ends_with(".json"))
    {
        return Some(FormatId::KeepJson);
    }
    if entries.iter().any(|e| {
        e == "database.sqlite" || e.ends_with("/database.sqlite") || e.contains(".textbundle/")
    }) {
        return Some(FormatId::Bear);
    }
    let has_notion_id_entry = entries.iter().any(|e| {
        let is_doc = e.ends_with(".html") || e.ends_with(".htm") || e.ends_with(".csv");
        let is_nested_export = e.starts_with("Export-") && e.ends_with(".zip");
        is_nested_export || (is_doc && has_notion_hex_suffix(e))
    });
    if has_notion_id_entry {
        return Some(FormatId::Notion);
    }
    if entries
        .iter()
        .any(|e| e.ends_with(".html") || e.ends_with(".htm"))
    {
        return Some(FormatId::Html);
    }
    if entries
        .iter()
        .any(|e| e.ends_with(".md") || e.ends_with(".markdown"))
    {
        return Some(FormatId::MarkdownFolder);
    }
    None
}

fn has_notion_hex_suffix(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file
        .strip_suffix(".html")
        .or_else(|| file.strip_suffix(".htm"))
        .or_else(|| file.strip_suffix(".csv"))
        .unwrap_or(file);
    let Some((prefix, hex)) = stem.rsplit_once(' ') else {
        return false;
    };
    !prefix.is_empty() && hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceFile;

    #[test]
    fn registry_is_complete() {
        for id in FormatId::all() {
            let importer = importer_for(*id);
            assert_eq!(importer.id(), *id);
            assert!(!id.id().is_empty());
            assert!(!id.label().is_empty());
        }
        assert_eq!(FormatId::all().len(), 18);
    }

    #[test]
    fn detects_by_marker_files() {
        let root = SourceRoot::new(vec![crate::model::SourceEntry::File(
            SourceFile::from_bytes("Example.textbundle/source.json", b"{}".to_vec()),
        )]);
        assert_eq!(detect_format(&root), Some(FormatId::Textbundle));
    }

    #[test]
    fn detects_by_extensions() {
        let root = SourceRoot::new(vec![crate::model::SourceEntry::File(
            SourceFile::from_bytes("notes.enex", b"<en-export/>".to_vec()),
        )]);
        assert_eq!(detect_format(&root), Some(FormatId::EvernoteEnex));
    }

    /// Detection of one picked folder holding `names`.
    fn detect_folder(names: &[&str]) -> Option<FormatId> {
        detect_folder_with("Picked", names, "{}")
    }

    /// Detection of one picked folder; every file holds `content`.
    fn detect_folder_with(picked: &str, names: &[&str], content: &str) -> Option<FormatId> {
        use crate::model::{SourceEntry, SourceFolder};
        fn folder(path: &str, names: &[&str], content: &str) -> SourceFolder {
            let mut entries = Vec::new();
            let mut seen = Vec::new();
            for name in names {
                match name.split_once('/') {
                    None => entries.push(SourceEntry::File(SourceFile::from_bytes(
                        format!("{path}/{name}"),
                        content.as_bytes().to_vec(),
                    ))),
                    Some((dir, _)) if !seen.contains(&dir) => {
                        seen.push(dir);
                        let inner = names.iter().filter_map(|n| {
                            n.split_once('/').filter(|(d, _)| *d == dir).map(|(_, r)| r)
                        });
                        let inner: Vec<&str> = inner.collect();
                        entries.push(SourceEntry::Folder(folder(
                            &format!("{path}/{dir}"),
                            &inner,
                            content,
                        )));
                    }
                    Some(_) => {}
                }
            }
            SourceFolder::new(path.rsplit('/').next().unwrap(), path, entries)
        }
        // Folder names ABOVE the pick must not count as markers.
        let root = folder(&format!("/home/pages/journals/{picked}"), names, content);
        detect_format(&SourceRoot::new(vec![SourceEntry::Folder(root)]))
    }

    #[test]
    fn markdown_with_other_files_is_a_markdown_folder() {
        for names in [
            &["Note.md", ".obsidian/app.json"][..],
            // Whatever else a vault holds, `.obsidian` settles it.
            &["a.md", ".obsidian/app.json", "x.csv", "y.html", "z.sqlite"],
            &["a.md", "b.md", "package.json"],
            &["a.md", "b.md", "table.csv"],
            &["a.md", "b.md", "page.html"],
            // One of the two folder names alone is not a Logseq graph.
            &["pages/a.md", "data.json"],
        ] {
            assert_eq!(
                detect_folder(names),
                Some(FormatId::MarkdownFolder),
                "{names:?}"
            );
        }
    }

    #[test]
    fn an_unpacked_keep_folder_is_detected_by_its_notes() {
        let note = r#"{"title":"n","userEditedTimestampUsec":1690864927360000}"#;
        for names in [&["n.json", "n.html"][..], &["n.json"]] {
            assert_eq!(
                detect_folder_with("Keep", names, note),
                Some(FormatId::KeepJson),
                "{names:?}"
            );
        }
        // Other JSON is still not taken for Keep.
        assert_eq!(detect_folder(&["graph.json"]), Some(FormatId::RoamJson));
        assert_eq!(
            detect_folder(&["a.html", "b.html", "data.json"]),
            Some(FormatId::Html)
        );
    }

    #[test]
    fn a_picked_textbundle_folder_is_detected() {
        for (picked, names) in [
            ("Foo.textbundle", &["info.json", "text.md"][..]),
            ("Foo.textbundle", &["text.txt"]),
            ("Foo", &["info.json", "text.markdown", "assets/a.png"]),
        ] {
            assert_eq!(
                detect_folder_with(picked, names, "{}"),
                Some(FormatId::Textbundle),
                "{picked} {names:?}"
            );
        }
        assert_eq!(
            detect_folder(&["text.md", "sub/info.json"]),
            Some(FormatId::MarkdownFolder)
        );
    }

    #[test]
    fn logseq_is_detected_by_its_layout() {
        for names in [
            &["pages/a.md", "logseq/config.edn"][..],
            &["pages/a.md", "journals/2026_01_01.md"],
        ] {
            assert_eq!(detect_folder(names), Some(FormatId::Logseq), "{names:?}");
        }
    }

    #[test]
    fn unknown_when_nothing_matches() {
        let root = SourceRoot::new(vec![crate::model::SourceEntry::File(
            SourceFile::from_bytes("mystery.bin", b"\x00\x01".to_vec()),
        )]);
        assert_eq!(detect_format(&root), None);
    }

    #[test]
    fn detects_bear_onenote_sdocx_and_sqlite() {
        for (name, expected) in [
            ("backup.bear2bk", FormatId::Bear),
            ("Section.onepkg2", FormatId::OneNoteFile),
            ("Notes.sdocx", FormatId::SamsungNotes),
            ("NoteStore.sqlite", FormatId::AppleNotes),
        ] {
            let root = SourceRoot::new(vec![crate::model::SourceEntry::File(
                SourceFile::from_bytes(name, Vec::new()),
            )]);
            assert_eq!(detect_format(&root), Some(expected), "{name}");
        }
    }

    #[cfg(feature = "zip")]
    #[test]
    fn detects_zip_containers_without_full_decompression() {
        let make_zip = |names: &[&str]| {
            let entries: Vec<(String, Vec<u8>)> = names
                .iter()
                .map(|n| ((*n).to_string(), Vec::new()))
                .collect();
            let bytes = crate::zipio::write_zip(&entries).unwrap();
            SourceRoot::new(vec![crate::model::SourceEntry::File(
                SourceFile::from_bytes("export.zip", bytes),
            )])
        };

        assert_eq!(
            detect_format(&make_zip(&[
                "Note.textbundle/info.json",
                "Note.textbundle/text.markdown"
            ])),
            Some(FormatId::Textbundle)
        );
        assert_eq!(
            detect_format(&make_zip(&["Takeout/Keep/Note1.json"])),
            Some(FormatId::KeepJson)
        );
        assert_eq!(
            detect_format(&make_zip(&["Home 0123456789abcdef0123456789abcdef.html"])),
            Some(FormatId::Notion)
        );
        assert_eq!(
            detect_format(&make_zip(&["database.sqlite", "info.json"])),
            Some(FormatId::Bear)
        );
    }
}
