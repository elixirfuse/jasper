use super::*;
use crate::search::parse_query;

fn vault(notes: &[(String, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in notes {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

#[test]
fn read_capped_text_skips_oversized_files() {
    let dir = tempfile::tempdir().unwrap();
    let small = dir.path().join("small.md");
    let large = dir.path().join("large.md");
    std::fs::write(&small, "hello").unwrap();
    std::fs::write(&large, "0123456789abcdef").unwrap();

    assert_eq!(read_capped_text(&small, 10).as_deref(), Some("hello"));
    assert_eq!(read_capped_text(&large, 10), None);
}

#[test]
fn the_best_notes_are_kept_and_the_rest_counted() {
    // The last notes of the walk are the best ones.
    let mut notes: Vec<_> = (0..2 * MAX_NOTES + 50)
        .map(|i| (format!("a{i:04}.md"), "word\n".to_owned()))
        .collect();
    notes.push(("z.md".into(), "# word\n".to_owned() + &"word\n".repeat(99)));
    let dir = vault(&notes);
    let found = search_vault(dir.path(), &parse_query("word"), &[], &|| false);
    assert_eq!(found.total, 2 * MAX_NOTES + 50 + 100);
    assert_eq!(found.hits[0].rel_path, "z.md");
    let of_z = found.hits.iter().filter(|h| h.rel_path == "z.md");
    assert_eq!(of_z.count(), super::super::scan::MAX_LINES);
    let mut paths: Vec<&str> = found.hits.iter().map(|h| h.rel_path.as_str()).collect();
    paths.dedup();
    assert_eq!(paths.len(), MAX_NOTES);
}

#[test]
fn every_number_of_workers_gives_the_same_answer() {
    let notes: Vec<_> = (0..700)
        .map(|i| {
            let text = ["red apple", "red\n\napple", "# red apple", "pear"][i % 4];
            (format!("n{}.md", i * 7919 % 700), text.repeat(1 + i % 3))
        })
        .collect();
    let dir = vault(&notes);
    let paths = collect_md_files(dir.path());
    let query = parse_query("red apple");
    let run = |workers| search_notes(dir.path(), &paths, &query, &[], &|| false, workers);
    let one = run(1);
    assert!(one.total > one.hits.len());
    for workers in [2, 3, 8] {
        assert_eq!(run(workers), one, "{workers}");
    }
}

#[test]
fn excluded_notes_are_not_counted() {
    let dir = vault(&[
        ("a.md".into(), "word".into()),
        ("b.md".into(), "word".into()),
    ]);
    let found = search_vault(dir.path(), &parse_query("word"), &["a.md".into()], &|| {
        false
    });
    assert_eq!((found.total, found.hits[0].rel_path.as_str()), (1, "b.md"));
}

#[test]
fn a_stopped_search_reads_no_more_notes() {
    let notes: Vec<_> = (0..300)
        .map(|i| (format!("{i}.md"), "word".to_owned()))
        .collect();
    let dir = vault(&notes);
    let asked = AtomicUsize::new(0);
    let stop = || asked.fetch_add(1, Ordering::SeqCst) >= 10;
    let found = search_vault(dir.path(), &parse_query("word"), &[], &stop);
    assert!(found.cancelled && found.hits.is_empty());
    // One question per thread after the answer turned, and the one at the end.
    assert!(asked.load(Ordering::SeqCst) <= 10 + MAX_WORKERS + 1);
}
