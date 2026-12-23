//! Whole-run regressions: per-base failure isolation, output layout across
//! bases, case-insensitive record paths, and empty records.

use super::*;
use crate::error::LogOutcome;

/// Like `run_import`, but hands back the run log.
fn run_import_logged(
    router: Arc<Router>,
    vault: &MemoryVaultWriter,
) -> (crate::error::Result<()>, ImportContext) {
    let _guard = IMPORT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    set_default_transport(router);
    let ctx = ImportContext::new();
    let result = AirtableApiImporter.import(
        &ctx,
        &crate::model::SourceRoot::new(vec![]),
        &airtable_options("tok"),
        vault,
    );
    (result, ctx)
}

/// One-table schema: table `name` with a single primary `Name` field.
fn one_table(table_id: &str, name: &str) -> Json {
    json!({ "tables": [ {
        "id": table_id, "name": name, "primaryFieldId": "f1",
        "fields": [ { "id": "f1", "name": "Name", "type": "singleLineText" } ],
        "views": [] } ] })
}

fn records(items: &[(&str, Json)]) -> Json {
    let records: Vec<Json> = items
        .iter()
        .map(|(id, fields)| {
            json!({ "id": id, "createdTime": "2024-03-01T10:00:00.000Z", "fields": fields })
        })
        .collect();
    json!({ "records": records })
}

#[test]
fn a_failing_base_does_not_abort_the_others() {
    // `appBad` has no schema route (404); upstream reports it and moves on.
    let router = Router::new(|req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(json!({ "bases": [
                { "id": "appBad", "name": "Bad" },
                { "id": "appGood", "name": "Good" }
            ] })));
        }
        if url.contains("/meta/bases/appGood/tables") {
            return Some(ok_json(one_table("tblG", "T")));
        }
        if url.contains("/v0/appGood/tblG") {
            return Some(ok_json(records(&[("rec1", json!({ "Name": "Kept" }))])));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let (result, ctx) = run_import_logged(router, &vault);
    result.expect("a single failing base is not fatal");
    assert!(vault.exists("Airtable/Good/T/Kept.md"));
    assert!(
        ctx.log()
            .iter()
            .any(|e| e.outcome == LogOutcome::Failed && e.name.contains("Bad")),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn same_named_tables_in_two_bases_do_not_collide() {
    let router = Router::new(|req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(json!({ "bases": [
                { "id": "appA", "name": "Home" },
                { "id": "appB", "name": "Work" }
            ] })));
        }
        if url.contains("/meta/bases/appA/tables") {
            return Some(ok_json(one_table("tblA", "Tasks")));
        }
        if url.contains("/meta/bases/appB/tables") {
            return Some(ok_json(one_table("tblB", "Tasks")));
        }
        if url.contains("/v0/appA/tblA") {
            return Some(ok_json(records(&[("recA", json!({ "Name": "Dishes" }))])));
        }
        if url.contains("/v0/appB/tblB") {
            return Some(ok_json(records(&[("recB", json!({ "Name": "Report" }))])));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("import succeeds");
    assert!(vault.exists("Airtable/Home/Tasks/Dishes.md"));
    assert!(vault.exists("Airtable/Work/Tasks/Report.md"));
    assert!(vault.exists("Airtable/Home/Tasks/Tasks.base"));
    assert!(vault.exists("Airtable/Work/Tasks/Tasks.base"));
}

#[test]
fn each_base_file_selects_its_own_table_by_full_path() {
    // Two bases with a `Tasks` table each write two `Tasks.base` files. A
    // filter of `link("Tasks.base")` resolves by basename, so it cannot tell
    // them apart; the filter must name the exact path the records link to.
    let router = Router::new(|req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(json!({ "bases": [
                { "id": "appA", "name": "Home" },
                { "id": "appB", "name": "Work" }
            ] })));
        }
        if url.contains("/meta/bases/appA/tables") {
            return Some(ok_json(one_table("tblA", "Tasks")));
        }
        if url.contains("/meta/bases/appB/tables") {
            return Some(ok_json(one_table("tblB", "Tasks")));
        }
        if url.contains("/v0/appA/tblA") {
            return Some(ok_json(records(&[("recA", json!({ "Name": "Dishes" }))])));
        }
        if url.contains("/v0/appB/tblB") {
            return Some(ok_json(records(&[("recB", json!({ "Name": "Report" }))])));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("import succeeds");
    for (base, note) in [("Home", "Dishes"), ("Work", "Report")] {
        let target = format!("Airtable/{base}/Tasks/Tasks.base");
        let base_file = String::from_utf8(vault.read_file(&target).unwrap()).unwrap();
        assert!(
            base_file.contains(&format!("link(\"{target}\")")),
            "{base_file}"
        );
        let record = String::from_utf8(
            vault
                .read_file(&format!("Airtable/{base}/Tasks/{note}.md"))
                .unwrap(),
        )
        .unwrap();
        assert!(record.contains(&format!("[[{target}]]")), "{record}");
    }
}

#[test]
fn a_table_name_that_needs_sanitizing_still_matches_its_records() {
    // The filter used the raw table name while the file and the records'
    // link used the sanitized one, so the view matched nothing.
    let router = single_base_router(
        one_table("tbl1", "Q1: Plans"),
        records(&[("rec1", json!({ "Name": "Launch" }))]),
    );
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("import succeeds");
    let table = crate::util::sanitize_file_name("Q1: Plans", "Airtable/Base");
    assert_ne!(table, "Q1: Plans", "the name must need sanitizing");
    let base_path = format!("Airtable/Base/{table}/{table}.base");
    let base_file = String::from_utf8(vault.read_file(&base_path).unwrap()).unwrap();
    assert!(
        base_file.contains(&format!("link(\"{base_path}\")")),
        "{base_file}"
    );
    assert!(!base_file.contains("Q1: Plans.base"), "{base_file}");
}

fn single_base_router(table: Json, rows: Json) -> Arc<Router> {
    Router::new(move |req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(
                json!({ "bases": [ { "id": "appC", "name": "Base" } ] }),
            ));
        }
        if url.contains("/meta/bases/appC/tables") {
            return Some(ok_json(table.clone()));
        }
        if url.contains("/v0/appC/tbl1") {
            return Some(ok_json(rows.clone()));
        }
        None
    })
}

#[test]
fn titles_differing_only_by_case_get_distinct_paths() {
    // `Apple.md` and `apple.md` are one file on a case-insensitive disk.
    let router = single_base_router(
        one_table("tbl1", "T"),
        records(&[
            ("rec1", json!({ "Name": "Apple" })),
            ("rec2", json!({ "Name": "apple" })),
        ]),
    );
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("import succeeds");
    let notes: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(path, _)| path.to_lowercase())
        .filter(|path| path.ends_with(".md"))
        .collect();
    let unique: HashSet<&String> = notes.iter().collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(unique.len(), 2, "case-insensitive collision: {notes:?}");
}

#[test]
fn empty_records_become_no_note() {
    let router = single_base_router(
        one_table("tbl1", "T"),
        records(&[
            ("rec1", json!({ "Name": "Real" })),
            ("rec2", json!({})),
            ("rec3", json!({ "Name": "   " })),
        ]),
    );
    let vault = MemoryVaultWriter::new();
    let (result, ctx) = run_import_logged(router, &vault);
    result.expect("import succeeds");
    assert!(vault.exists("Airtable/Base/T/Real.md"));
    let notes = vault
        .snapshot()
        .into_iter()
        .filter(|(path, _)| path.ends_with(".md"))
        .count();
    assert_eq!(notes, 1, "empty rows produce no notes");
    let skipped = ctx
        .log()
        .iter()
        .filter(|e| e.outcome == LogOutcome::Skipped)
        .count();
    assert_eq!(skipped, 2, "{:?}", ctx.log());
}

/// One base, one table `T`, one record `rec1` named `name`.
fn one_record(name: &'static str) -> Arc<Router> {
    Router::new(move |req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(
                json!({ "bases": [ { "id": "app1", "name": "B" } ] }),
            ));
        }
        if url.contains("/meta/bases/app1/tables") {
            return Some(ok_json(one_table("tbl1", "T")));
        }
        if url.contains("/v0/app1/tbl1") {
            return Some(ok_json(records(&[("rec1", json!({ "Name": name }))])));
        }
        None
    })
}

fn with_duplicates(mode: crate::options::DuplicateHandling) -> ImportOptions {
    let mut opts = airtable_options("tok");
    opts.duplicates = mode;
    opts
}

#[test]
fn a_renamed_record_updates_its_earlier_note() {
    use crate::options::DuplicateHandling;
    let vault = MemoryVaultWriter::new();
    let opts = with_duplicates(DuplicateHandling::Update);
    run_import(one_record("Old"), &opts, &vault).expect("first import");
    let old = String::from_utf8(vault.read_file("Airtable/B/T/Old.md").unwrap()).unwrap();
    assert!(old.starts_with("---\nairtable-id: rec1\n"), "{old}");

    // The user moves the note; the record is renamed in Airtable.
    vault
        .write_file("Moved.md", old.as_bytes(), Default::default())
        .unwrap();
    vault.remove_file("Airtable/B/T/Old.md").unwrap();
    run_import(one_record("New"), &opts, &vault).expect("second import");
    assert!(!vault.exists("Airtable/B/T/New.md"));
    assert!(!vault.exists("Airtable/B/T/Old.md"));
    // The title lives in the file name, so the moved note keeps its name
    // and its body is unchanged.
    let moved = String::from_utf8(vault.read_file("Moved.md").unwrap()).unwrap();
    assert_eq!(moved, old);

    // Skip leaves it alone and writes no copy.
    let opts = with_duplicates(DuplicateHandling::Skip);
    run_import(one_record("Newer"), &opts, &vault).expect("third import");
    assert!(!vault.exists("Airtable/B/T/Newer.md"));
    let kept = String::from_utf8(vault.read_file("Moved.md").unwrap()).unwrap();
    assert_eq!(kept, moved);
}

#[test]
fn a_note_recording_another_record_is_not_overwritten() {
    use crate::options::DuplicateHandling;
    let vault = MemoryVaultWriter::new();
    let other = "---\nairtable-id: recOther\n---\nmine\n";
    vault
        .write_file("Airtable/B/T/Old.md", other.as_bytes(), Default::default())
        .unwrap();
    let opts = with_duplicates(DuplicateHandling::Update);
    run_import(one_record("Old"), &opts, &vault).expect("import");
    let kept = String::from_utf8(vault.read_file("Airtable/B/T/Old.md").unwrap()).unwrap();
    assert_eq!(kept, other);
    let copy = String::from_utf8(vault.read_file("Airtable/B/T/Old 1.md").unwrap()).unwrap();
    assert!(copy.starts_with("---\nairtable-id: rec1\n"), "{copy}");
}

#[test]
fn skip_mode_keeps_an_edited_table_view() {
    use crate::options::DuplicateHandling;
    let vault = MemoryVaultWriter::new();
    let opts = with_duplicates(DuplicateHandling::Skip);
    run_import(one_record("Old"), &opts, &vault).expect("first import");
    vault
        .write_file("Airtable/B/T/T.base", b"my view", Default::default())
        .unwrap();
    run_import(one_record("Old"), &opts, &vault).expect("second import");
    assert_eq!(vault.read_file("Airtable/B/T/T.base").unwrap(), b"my view");
    assert!(!vault.exists("Airtable/B/T/T 1.base"));
}

#[test]
fn copy_mode_writes_a_fresh_table_view_that_its_records_link_to() {
    use crate::options::DuplicateHandling;
    let vault = MemoryVaultWriter::new();
    let opts = with_duplicates(DuplicateHandling::CreateCopy);
    run_import(one_record("Old"), &opts, &vault).expect("first import");
    vault
        .write_file("Airtable/B/T/T.base", b"my view", Default::default())
        .unwrap();
    run_import(one_record("Old"), &opts, &vault).expect("second import");
    assert_eq!(vault.read_file("Airtable/B/T/T.base").unwrap(), b"my view");

    // The view selects records by the path they link to, so the copy's
    // records and the copy's filter must both name the new file.
    let view = String::from_utf8(vault.read_file("Airtable/B/T/T 1.base").unwrap()).unwrap();
    assert!(view.contains("link(\"Airtable/B/T/T 1.base\")"), "{view}");
    let note = String::from_utf8(vault.read_file("Airtable/B/T/Old 1.md").unwrap()).unwrap();
    assert!(note.contains("[[Airtable/B/T/T 1.base]]"), "{note}");
}

/// A base with one table `tbl1` built from `(id, name, type, options)`
/// fields, `primary` naming the primary one.
fn table_of(primary: &str, fields: &[(&str, &str, &str, Json)]) -> Json {
    let fields: Vec<Json> = fields
        .iter()
        .map(|(id, name, kind, options)| {
            json!({ "id": id, "name": name, "type": kind, "options": options })
        })
        .collect();
    json!({ "tables": [ {
        "id": "tbl1", "name": "T", "primaryFieldId": primary, "fields": fields,
        "views": [ { "id": "viw1", "name": "Grid", "type": "grid" } ] } ] })
}

/// Import one record and return its note and the table's `.base` file.
fn note_and_base(table: Json, fields: Json, views: bool) -> (String, String) {
    let router = single_base_router(table, records(&[("rec1", fields)]));
    let vault = MemoryVaultWriter::new();
    let mut opts = airtable_options("tok");
    if let Some(Json::Object(map)) = opts.format_options.get_mut("airtable") {
        map.insert("views".into(), json!(views));
    }
    run_import(router, &opts, &vault).expect("import succeeds");
    let text = |path: &str| String::from_utf8(vault.read_file(path).expect(path)).unwrap();
    (
        text("Airtable/Base/T/One.md"),
        text("Airtable/Base/T/T.base"),
    )
}

/// The lines of a `.base` file's column order.
fn columns(base: &str) -> Vec<String> {
    let order = base.split("order:").nth(1).expect("order");
    order
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- "))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_field_named_views_keeps_its_value() {
    let table = || {
        table_of(
            "f1",
            &[
                ("f1", "Name", "singleLineText", Json::Null),
                ("f2", "Views", "number", Json::Null),
                ("f3", "Dbl", "formula", json!({ "formula": "{f2}*2" })),
            ],
        )
    };
    let row = json!({ "Name": "One", "Views": 120, "Dbl": 240 });
    let (note, base) = note_and_base(table(), row.clone(), false);
    assert!(note.contains("\nViews: 120\n"), "{note}");
    assert!(base.contains("Dbl: note[\"Views\"]*2"), "{base}");
    assert_eq!(columns(&base), ["file.name", "Views", "formula.Dbl"]);

    // With view membership on, that takes the name.
    let (note, base) = note_and_base(table(), row, true);
    assert!(note.contains("Views:\n  - Grid\n"), "{note}");
    assert!(note.contains("\nViews 1: 120\n"), "{note}");
    assert!(base.contains("Dbl: note[\"Views 1\"]*2"), "{base}");
    assert_eq!(columns(&base), ["file.name", "Views 1", "formula.Dbl"]);
}

#[test]
fn a_field_named_base_does_not_replace_the_table_link() {
    let table = table_of(
        "f1",
        &[
            ("f1", "Name", "singleLineText", Json::Null),
            ("f2", "base", "singleLineText", Json::Null),
        ],
    );
    let (note, base) = note_and_base(table, json!({ "Name": "One", "base": "HQ" }), false);
    assert!(note.contains("[[Airtable/Base/T/T.base]]"), "{note}");
    assert!(note.contains("base 1: HQ"), "{note}");
    assert_eq!(columns(&base), ["file.name", "base 1"]);
}

#[test]
fn the_primary_field_is_found_wherever_it_stands() {
    let table = table_of(
        "f2",
        &[
            ("f1", "Channel", "singleLineText", Json::Null),
            ("f2", "Title", "singleLineText", Json::Null),
        ],
    );
    let (_, base) = note_and_base(table, json!({ "Title": "One", "Channel": "c" }), false);
    assert_eq!(columns(&base), ["file.name", "Channel"]);
}

#[test]
fn a_formula_that_cannot_convert_keeps_its_value_in_the_note() {
    let number = json!({ "type": "number" });
    let table = table_of(
        "f1",
        &[
            ("f1", "Name", "singleLineText", Json::Null),
            ("f2", "Hits", "number", Json::Null),
            (
                "f3",
                "Rounded",
                "formula",
                json!({ "formula": "CEILING({f2}, 10)", "result": number }),
            ),
            (
                "f4",
                "Label",
                "formula",
                json!({ "formula": "{f1} & \"!\"", "result": { "type": "singleLineText" } }),
            ),
        ],
    );
    let row = json!({ "Name": "One", "Hits": 117, "Rounded": 120, "Label": "One!" });
    let (note, base) = note_and_base(table, row, false);
    assert!(note.contains("Rounded: 120"), "{note}");
    assert!(note.contains("Label: One!"), "{note}");
    assert!(!base.contains("UNSUPPORTED"), "{base}");
    assert!(!base.contains("formulas:"), "{base}");
    assert_eq!(columns(&base), ["file.name", "Hits", "Rounded", "Label"]);
}

#[test]
fn a_server_error_on_one_table_costs_at_most_that_table() {
    // `failures` 503s on table two before it answers.
    let run = |failures: u32| {
        let left = Arc::new(Mutex::new(failures));
        let router = Router::new(move |req| {
            let url = req.url.as_str();
            if url.ends_with("/meta/bases") {
                return Some(ok_json(
                    json!({ "bases": [ { "id": "app1", "name": "B" } ] }),
                ));
            }
            if url.contains("/meta/bases/app1/tables") {
                let mut tables = Vec::new();
                for (id, name) in [("tblA", "One"), ("tblB", "Two"), ("tblC", "Three")] {
                    tables.push(one_table(id, name)["tables"][0].clone());
                }
                return Some(ok_json(json!({ "tables": tables })));
            }
            if url.contains("/v0/app1/tblB") {
                let mut left = left.lock().unwrap();
                if *left > 0 {
                    *left -= 1;
                    return Some(HttpResponse {
                        status: 503,
                        headers: Vec::new(),
                        body: b"unavailable".to_vec(),
                    });
                }
            }
            let table = url.split("/v0/app1/").nth(1)?.split('?').next()?;
            Some(ok_json(records(&[(table, json!({ "Name": "Kept" }))])))
        });
        let vault = MemoryVaultWriter::new();
        let (result, ctx) = run_import_logged(router, &vault);
        result.expect("not fatal");
        let exists =
            ["One", "Two", "Three"].map(|t| vault.exists(&format!("Airtable/B/{t}/Kept.md")));
        (exists, ctx)
    };
    let (exists, ctx) = run(1);
    assert_eq!(exists, [true; 3], "{:?}", ctx.log());
    assert_eq!(ctx.stats().failed, 0);

    let (exists, ctx) = run(u32::MAX);
    assert_eq!(exists, [true, false, true], "{:?}", ctx.log());
    assert_eq!(ctx.stats().failed, 1);
    assert!(ctx.log().iter().any(|e| e.name == "Table: B / Two"));
}

#[test]
fn an_update_with_an_unreadable_part_keeps_what_an_earlier_import_wrote() {
    use crate::options::DuplicateHandling;
    // `broken` is the part of the API that answers 404.
    let import = |vault: &MemoryVaultWriter, broken: &'static str| {
        let router = Router::new(move |req| {
            let url = req.url.as_str();
            if !broken.is_empty() && url.contains(broken) {
                return None;
            }
            if url.ends_with("/meta/bases") {
                return Some(ok_json(
                    json!({ "bases": [ { "id": "app1", "name": "B" } ] }),
                ));
            }
            if url.contains("/meta/bases/app1/tables") {
                let link = json!({ "linkedTableId": "tblB" });
                let lookup = json!({ "recordLinkFieldId": "f2", "fieldIdInLinkedTable": "f5" });
                return Some(ok_json(json!({ "tables": [
                    { "id": "tblA", "name": "One", "primaryFieldId": "f1",
                      "fields": [
                        { "id": "f1", "name": "Name", "type": "singleLineText" },
                        { "id": "f2", "name": "Two", "type": "multipleRecordLinks", "options": link },
                        { "id": "f3", "name": "Ages", "type": "multipleLookupValues", "options": lookup }
                      ],
                      "views": [ { "id": "viw1", "name": "Grid", "type": "grid" } ] },
                    { "id": "tblB", "name": "Two", "primaryFieldId": "f4",
                      "fields": [
                        { "id": "f4", "name": "Name", "type": "singleLineText" },
                        { "id": "f5", "name": "Age", "type": "number" }
                      ],
                      "views": [] }
                ] })));
            }
            if url.contains("/v0/app1/tblA") {
                return Some(ok_json(records(&[(
                    "recA",
                    json!({ "Name": "Linker", "Two": ["recB"], "Ages": [7] }),
                )])));
            }
            Some(ok_json(records(&[(
                "recB",
                json!({ "Name": "Target", "Age": 7 }),
            )])))
        });
        let mut opts = with_duplicates(DuplicateHandling::Update);
        if let Some(Json::Object(map)) = opts.format_options.get_mut("airtable") {
            map.insert("views".into(), json!(true));
        }
        run_import(router, &opts, vault).expect("not fatal");
    };

    let vault = MemoryVaultWriter::new();
    import(&vault, "");
    let first = vault.snapshot();
    let note = String::from_utf8(vault.read_file("Airtable/B/One/Linker.md").unwrap()).unwrap();
    assert!(note.contains("[[Airtable/B/Two/Target]]"), "{note}");
    assert!(note.contains("- Grid"), "{note}");
    for broken in ["/v0/app1/tblB", "view=viw1"] {
        import(&vault, broken);
        assert_eq!(vault.snapshot(), first, "{broken}");
    }

    // With nothing to lose, the note is written with the gap.
    let vault = MemoryVaultWriter::new();
    import(&vault, "/v0/app1/tblB");
    let note = String::from_utf8(vault.read_file("Airtable/B/One/Linker.md").unwrap()).unwrap();
    assert!(note.contains("Unknown record recB"), "{note}");
}
