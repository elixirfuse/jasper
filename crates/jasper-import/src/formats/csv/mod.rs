//! CSV files rendered to one note per row.
//!
//! Each picked `.csv` file is parsed (separator auto-detected; quoted
//! commas, multi-line fields, and doubled quotes honored), and every data
//! row becomes one note in the vault: the title comes from the title
//! template (default: the first column), an optional location template
//! places the note in subfolders, and the note content is the row rendered
//! into frontmatter — every column a property — with the destination
//! vault's list-property normalization applied. After the last row (when
//! not cancelled) a `.base` table view is written next to the import
//! folder so the imported rows are browsable.
//!
//! Format options (under the `csv` key of [`ImportOptions::format_options`]):
//! - `hasHeaderRow` (bool, default true): whether the first record names
//!   the columns; when false the columns are named `Column 1`, `Column 2`...
//! - `locationTemplate` (string, default empty): per-row subfolder
//!   template, e.g. `groups/{{Category | lower}}`.

#[cfg(feature = "csv")]
mod convert;
#[cfg(all(test, feature = "csv"))]
mod hostile_tests;
#[cfg(feature = "csv")]
mod parse;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::{FormatId, FormatImporter};
use crate::model::SourceRoot;
use crate::options::ImportOptions;
use crate::vault::VaultWriter;

/// Importer for CSV.
pub struct CsvImporter;

impl FormatImporter for CsvImporter {
    fn id(&self) -> FormatId {
        FormatId::Csv
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["csv"]
    }

    fn default_output_folder(&self) -> &'static str {
        "CSV import"
    }

    fn description(&self) -> &'static str {
        "CSV files rendered to one note per row."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        #[cfg(feature = "csv")]
        {
            engine::run(ctx, source, opts, vault)
        }

        #[cfg(not(feature = "csv"))]
        {
            let _ = (ctx, source, opts, vault);
            Err(crate::error::ImportError::Unsupported(
                "compiled without csv support".to_string(),
            ))
        }
    }
}

#[cfg(feature = "csv")]
mod engine {
    use super::{convert, parse};
    use crate::context::ImportContext;
    use crate::error::{ImportError, Result};
    use crate::formats::base::{ImporterBase, NoteWrite};
    use crate::formats::FormatId;
    use crate::model::{SourceFile, SourceRoot};
    use crate::options::{DuplicateHandling, ImportOptions};
    use crate::template::{merge_variables, render_template, source_variable_expression};
    use crate::time::FileTimes;
    use crate::vault::{base_name, parent_of, VaultWriter};
    use crate::yaml::{self, Yaml};
    use serde_json::{Map, Value as Json};

    /// Import every picked `.csv` file, one note per data row.
    pub fn run(
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let files: Vec<&SourceFile> = source
            .files()
            .into_iter()
            .filter(|file| file.extension == "csv")
            .collect();
        if files.is_empty() {
            return Err(ImportError::invalid_data(
                "no CSV file in the picked source",
            ));
        }

        let base = ImporterBase::new(FormatId::Csv, opts);
        let csv_options = opts.options_for("csv");
        let has_header_row = ImportOptions::bool_option(&csv_options, "hasHeaderRow", true);
        let location_template =
            ImportOptions::string_option(&csv_options, "locationTemplate").unwrap_or_default();

        for file in files {
            if ctx.should_stop() {
                return Ok(());
            }
            ctx.status(format!("Parsing {}...", file.name));
            let text = match file.read_text() {
                Ok(text) => text,
                Err(err) => {
                    ctx.report_failed_err(&file.name, err);
                    continue;
                }
            };
            let parsed = parse::parse_csv(&text, has_header_row);
            if parsed.is_empty() {
                ctx.report_skipped(&file.name, Some("the file has no data".to_string()));
                continue;
            }
            if parsed.dropped_rows > 0 {
                ctx.report_skipped(
                    &file.name,
                    Some(format!(
                        "{} rows left out: too many empty cells for the file size",
                        parsed.dropped_rows
                    )),
                );
            }
            import_rows(ctx, &base, vault, file, &parsed, opts, &location_template)?;
        }
        Ok(())
    }

    /// One file's rows: resolve the output folder once, write a note per
    /// row, then (when not cancelled) the folder's `.base` table view.
    #[allow(clippy::too_many_arguments)]
    fn import_rows(
        ctx: &ImportContext,
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        file: &SourceFile,
        parsed: &parse::ParsedCsv,
        opts: &ImportOptions,
        location_template: &str,
    ) -> Result<()> {
        let folder = base.resolve_output_folder(vault, "CSV import")?;
        let headers = parsed.unique_headers();
        let title_template = match opts.title_template.as_deref() {
            Some(template) if !template.trim().is_empty() => template.to_string(),
            _ => {
                let first = headers.first().map(String::as_str).unwrap_or("");
                format!("{{{{{}}}}}", source_variable_expression(first))
            }
        };
        let note_template = opts
            .note_template
            .as_deref()
            .filter(|template| !template.trim().is_empty());
        let times = file.times();
        let total = parsed.rows.len() as u64;

        ctx.report_progress(0, total);
        for (index, row) in parsed.rows.iter().enumerate() {
            if ctx.should_stop() {
                return Ok(());
            }
            let result = import_row(
                ctx,
                base,
                vault,
                row,
                index + 1,
                &headers,
                &title_template,
                location_template,
                note_template,
                &folder,
                times,
            );
            if let Err(err) = result {
                ctx.report_failed_err(format!("Row {}", index + 1), err);
            }
            ctx.report_progress(index as u64 + 1, total);
        }

        if !ctx.is_cancelled() && !folder.is_empty() {
            create_base_file(ctx, base, vault, &folder, &headers);
        }
        Ok(())
    }

    /// Convert and write one row. Errors are per-row: the caller logs and
    /// keeps going.
    #[allow(clippy::too_many_arguments)]
    fn import_row(
        ctx: &ImportContext,
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        row: &Map<String, Json>,
        row_number: usize,
        headers: &[String],
        title_template: &str,
        location_template: &str,
        note_template: Option<&str>,
        folder: &str,
        times: FileTimes,
    ) -> Result<()> {
        let mut vars = Map::new();
        merge_variables(&mut vars, row);
        let title = render_template(title_template, &vars);
        let location = render_template(location_template, &vars);
        let title = title.trim();
        if title.is_empty() {
            ctx.report_skipped(
                format!("Row {row_number}"),
                Some("the rendered note title is empty".to_string()),
            );
            return Ok(());
        }

        ctx.status(format!("Creating note {title}..."));
        let target_folder = base.ensure_subfolder(vault, folder, location.trim())?;

        // Without a custom note template the note is the row's frontmatter
        // (every column a property, list normalization applied). With one,
        // the template renders the whole note from the row, exactly like a
        // body of empty text passed through the template machinery.
        let content = match note_template {
            Some(_) => String::new(),
            None => convert::convert_note_content(row, headers),
        };

        let outcome = base.write_note(
            ctx,
            vault,
            &target_folder,
            title,
            &content,
            NoteWrite {
                source_id: None,
                times,
                template_variables: Some(row.clone()),
            },
        )?;
        if outcome.written() {
            ctx.report_note_success(title);
        }
        Ok(())
    }

    /// Write the folder's `.base` table view into its parent, named after
    /// the folder: rows filter to the folder and every imported column is
    /// an order entry after `file.name`. Best-effort: a failure here never
    /// fails the import, but it is reported in the import log (it used to
    /// go to stderr, which a desktop host never shows).
    fn create_base_file(
        ctx: &ImportContext,
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        folder: &str,
        headers: &[String],
    ) {
        if let Err(err) = write_base_file(base, vault, folder, headers) {
            ctx.report_failed_err(format!("{folder}.base"), err);
        }
    }

    fn write_base_file(
        base: &ImporterBase,
        vault: &dyn VaultWriter,
        folder: &str,
        headers: &[String],
    ) -> Result<()> {
        let parent = parent_of(folder).unwrap_or_default();
        let folder_name = base_name(folder);
        let mut order = vec!["file.name".to_string()];
        // The names the notes were written with, or the view shows blanks.
        order.extend(
            convert::property_names(headers)
                .into_iter()
                .filter(|property| !property.is_empty()),
        );
        let escaped_folder = folder.replace('\\', "\\\\").replace('"', "\\\"");
        let contents = Yaml::Map(vec![
            (
                "filters".to_string(),
                Yaml::Str(format!("file.folder == \"{escaped_folder}\"")),
            ),
            (
                "views".to_string(),
                Yaml::List(vec![Yaml::Map(vec![
                    ("type".to_string(), Yaml::Str("table".to_string())),
                    ("name".to_string(), Yaml::Str("Table".to_string())),
                    (
                        "order".to_string(),
                        Yaml::List(order.into_iter().map(Yaml::Str).collect()),
                    ),
                ])]),
            ),
        ]);
        let text = format!("{}\n", yaml::emit_document(&contents));
        let mut path = if parent.is_empty() {
            format!("{folder_name}.base")
        } else {
            format!("{parent}/{folder_name}.base")
        };
        match base.duplicates() {
            DuplicateHandling::Skip if vault.exists(&path) => return Ok(()),
            // The user may have edited the earlier import's view.
            DuplicateHandling::CreateCopy => {
                path = base.unique_path(vault, &parent, &format!("{folder_name}.base"));
            }
            _ => {}
        }
        vault.write_file(&path, text.as_bytes(), FileTimes::default())
    }
}

#[cfg(all(test, feature = "csv"))]
mod tests {
    use super::*;
    use crate::model::{SourceEntry, SourceFile};
    use crate::vault::MemoryVaultWriter;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/csv")
            .join(name)
    }

    fn import_csv(name: &str, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
        let bytes = std::fs::read(fixture(name)).expect("fixture readable");
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(name, bytes))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        CsvImporter
            .import(&ctx, &root, opts, &vault)
            .expect("import succeeds");
        (ctx, vault)
    }

    /// The importer's output must equal the recorded notes file-for-file.
    fn expect_notes(vault: &MemoryVaultWriter, fixture_dir: &str, titles: &[&str]) {
        for title in titles {
            let expected =
                std::fs::read(fixture(&format!("expected/{fixture_dir}/{title}.md"))).unwrap();
            let path = format!("CSV import/{title}.md");
            let actual = vault.read_file(&path).unwrap_or_else(|e| {
                panic!("note {path} missing: {e}");
            });
            assert_eq!(
                actual, expected,
                "note {path} differs from the recorded fixture"
            );
        }
    }

    #[test]
    fn converts_sample_fixture() {
        let (ctx, vault) = import_csv("sample.csv", &ImportOptions::default());
        expect_notes(
            &vault,
            "sample",
            &[
                "My First Note",
                "Second Note",
                "Note with, comma",
                "Planning Document",
                "Simple Note",
            ],
        );
        assert_eq!(ctx.stats().notes, 5);
        assert_eq!(ctx.stats().skipped, 0);
        assert_eq!(ctx.stats().failed, 0);
    }

    #[test]
    fn converts_semicolon_fixture_with_raw_quoting() {
        let (ctx, vault) = import_csv("semicolon.csv", &ImportOptions::default());
        expect_notes(&vault, "semicolon", &["Apple", "Bread", "Cheese"]);
        assert_eq!(ctx.stats().notes, 3);
    }

    #[test]
    fn converts_comprehensive_fixture() {
        let (ctx, vault) = import_csv("comprehensive-test.csv", &ImportOptions::default());
        expect_notes(
            &vault,
            "comprehensive-test",
            &[
                "Meeting Notes",
                "Project Plan",
                "Note with quotes",
                "Simple Note",
                "Unicode Test",
                "Empty Fields Test",
                "Numbers Test",
                "Boolean Test",
                "Multi-line Content",
                "Special Chars",
            ],
        );
        assert_eq!(ctx.stats().notes, 10);
        assert_eq!(ctx.stats().failed, 0);
        // The raw-quote path for a file with empty list properties.
        let raw =
            String::from_utf8(vault.read_file("CSV import/Empty Fields Test.md").unwrap()).unwrap();
        assert!(raw.contains("Title: \"Empty Fields Test\""));
        assert!(raw.contains("Category: \n"));
    }

    #[test]
    fn writes_a_base_table_next_to_the_import_folder() {
        let (_ctx, vault) = import_csv("sample.csv", &ImportOptions::default());
        let base = String::from_utf8(vault.read_file("CSV import.base").unwrap()).unwrap();
        assert!(base.contains("filters: file.folder == \"CSV import\""));
        assert!(base.contains("type: table"));
        assert!(base.contains("name: Table"));
        assert!(base.contains("  - file.name"));
        // Every sanitized column is an order entry, in CSV order.
        let name_index = base.find("- file.name").unwrap();
        let title_index = base.find("- Title").unwrap();
        let tags_index = base.find("- Tags").unwrap();
        assert!(name_index < title_index && title_index < tags_index);
    }

    #[test]
    fn columns_of_any_script_reach_the_notes_and_the_table_view() {
        let text = "Имя,Город у,Größe,Price ($),Price (€),\nAnn,Paris,5,1,2,x\nBob,Rome,6,3,4,\n";
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "people.csv",
            text.as_bytes().to_vec(),
        ))]);
        let vault = MemoryVaultWriter::new();
        CsvImporter
            .import(
                &ImportContext::new(),
                &root,
                &ImportOptions::default(),
                &vault,
            )
            .expect("import succeeds");
        let note = String::from_utf8(vault.read_file("CSV import/Ann.md").unwrap()).unwrap();
        assert_eq!(
            note,
            "---\nИмя: \"Ann\"\nГород у: \"Paris\"\nGröße: 5\nPrice: 1\nPrice 2: 2\n\
             Column 6: \"x\"\n---\n\n"
        );
        let base = String::from_utf8(vault.read_file("CSV import.base").unwrap()).unwrap();
        let (map, order) = base.split_once("order:\n").unwrap();
        assert!(map.contains("type: table"), "{base}");
        let order: Vec<&str> = order
            .lines()
            .map(|line| line.trim().trim_start_matches("- "))
            .collect();
        assert_eq!(
            order,
            [
                "file.name",
                "Имя",
                "Город у",
                "Größe",
                "Price",
                "Price 2",
                "Column 6"
            ]
        );
    }

    #[test]
    fn a_copy_mode_reimport_keeps_an_edited_table_view() {
        let bytes = std::fs::read(fixture("sample.csv")).expect("fixture readable");
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "sample.csv",
            bytes,
        ))]);
        let vault = MemoryVaultWriter::new();
        let import = || {
            CsvImporter
                .import(
                    &ImportContext::new(),
                    &root,
                    &ImportOptions::default(),
                    &vault,
                )
                .expect("import succeeds")
        };
        import();
        vault
            .write_file("CSV import.base", b"my view", Default::default())
            .unwrap();
        import();
        assert_eq!(vault.read_file("CSV import.base").unwrap(), b"my view");
        assert!(vault.exists("CSV import 1.base"));
    }

    #[test]
    fn empty_rendered_title_skips_the_row() {
        let opts = ImportOptions {
            title_template: Some("{{source[\"Missing\"]}}".into()),
            ..Default::default()
        };
        let (ctx, vault) = import_csv("sample.csv", &opts);
        assert_eq!(ctx.stats().notes, 0);
        assert_eq!(ctx.stats().skipped, 5);
        // Every row was skipped, so only the table view lands.
        assert_eq!(vault.file_count(), 1);
        assert!(vault.exists("CSV import.base"));
    }

    #[test]
    fn a_custom_location_template_places_notes_in_subfolders() {
        let mut csv_options = serde_json::Map::new();
        csv_options.insert(
            "locationTemplate".into(),
            serde_json::json!("groups/{{Category | lower}}"),
        );
        let opts = ImportOptions {
            title_template: Some("{{Name | upper}}".into()),
            format_options: {
                let mut root = serde_json::Map::new();
                root.insert("csv".into(), serde_json::Value::Object(csv_options));
                root
            },
            ..Default::default()
        };
        let bytes = b"Name,Category\nAlpha,Work\n".to_vec();
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "sample.csv",
            bytes,
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        CsvImporter
            .import(&ctx, &root, &opts, &vault)
            .expect("import succeeds");
        assert!(vault.exists("CSV import/groups/work/ALPHA.md"));
    }

    #[test]
    fn without_a_header_row_columns_are_named() {
        let mut csv_options = serde_json::Map::new();
        csv_options.insert("hasHeaderRow".into(), serde_json::json!(false));
        let opts = ImportOptions {
            format_options: {
                let mut root = serde_json::Map::new();
                root.insert("csv".into(), serde_json::Value::Object(csv_options));
                root
            },
            ..Default::default()
        };
        let bytes = b"x,y\n1,2\n".to_vec();
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "small.csv",
            bytes,
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        CsvImporter
            .import(&ctx, &root, &opts, &vault)
            .expect("import succeeds");
        // Title template defaults to the first column, so both rows land.
        assert_eq!(ctx.stats().notes, 2);
        assert!(vault.exists("CSV import/x.md"));
        assert!(vault.exists("CSV import/1.md"));
        let note = String::from_utf8(vault.read_file("CSV import/x.md").unwrap()).unwrap();
        assert!(note.contains("Column 1: \"x\""));
    }

    #[test]
    fn a_custom_note_template_renders_the_whole_note() {
        let opts = ImportOptions {
            note_template: Some("{{source[\"Name\"]}} ({{Category}})".into()),
            ..Default::default()
        };
        let bytes = b"Name,Category\nAlpha,Work\n".to_vec();
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "small.csv",
            bytes,
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        CsvImporter
            .import(&ctx, &root, &opts, &vault)
            .expect("import succeeds");
        let note = String::from_utf8(vault.read_file("CSV import/Alpha.md").unwrap()).unwrap();
        assert_eq!(note, "Alpha (Work)");
    }

    #[test]
    fn cancellation_stops_between_rows() {
        let bytes = std::fs::read(fixture("sample.csv")).unwrap();
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "sample.csv",
            bytes,
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        ctx.cancel();
        CsvImporter
            .import(&ctx, &root, &ImportOptions::default(), &vault)
            .expect("cancelled import still succeeds");
        assert_eq!(ctx.stats().notes, 0);
        assert_eq!(vault.file_count(), 0);
    }

    #[test]
    fn no_csv_file_is_a_fatal_configuration_error() {
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "notes.md",
            b"# hello".to_vec(),
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let err = CsvImporter
            .import(&ctx, &root, &ImportOptions::default(), &vault)
            .expect_err("no csv source is an error");
        assert!(err.to_string().contains("no CSV file"));
    }

    #[test]
    fn progress_and_status_are_reported() {
        let (ctx, _vault) = import_csv("sample.csv", &ImportOptions::default());
        let stats = ctx.stats();
        assert_eq!(stats.progress_total, 5);
        assert_eq!(stats.progress_current, 5);
        assert!(ctx.current_status().contains("Creating note"));
    }
}
