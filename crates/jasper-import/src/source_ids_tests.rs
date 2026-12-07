use super::*;
use crate::time::FileTimes;
use crate::vault::MemoryVaultWriter;

#[test]
fn hostile_ids_are_refused() {
    assert_eq!(valid_source_id("  abc-123 "), Some("abc-123"));
    assert_eq!(valid_source_id(""), None);
    assert_eq!(valid_source_id("   "), None);
    // A newline would end the frontmatter line and inject a property.
    assert_eq!(valid_source_id("x\nevil: 1"), None);
    assert_eq!(valid_source_id("x\r---"), None);
    assert_eq!(valid_source_id("x\u{2028}y"), None);
    assert_eq!(valid_source_id("x\u{0}y"), None);
    assert_eq!(
        valid_source_id(&"a".repeat(MAX_SOURCE_ID_BYTES)).map(str::len),
        Some(256)
    );
    assert_eq!(valid_source_id(&"a".repeat(MAX_SOURCE_ID_BYTES + 1)), None);
}

#[test]
fn stamped_ids_read_back_as_the_same_string() {
    for id in [
        "123", "true", "null", "a: b", "#x", "'q'", "\"d\"", "[x]", "- y", "é/ü",
    ] {
        let note = stamp("body", "x-id", id);
        assert_eq!(recorded_id(&note, "x-id").as_deref(), Some(id), "{note:?}");
        assert!(note.ends_with("body"), "{note:?}");
    }
}

#[test]
fn stamping_goes_first_and_keeps_existing_frontmatter() {
    let note = stamp("---\ntags: [a]\n---\nbody", "x-id", "abc");
    assert_eq!(note, "---\nx-id: abc\ntags: [a]\n---\nbody");
    // Already stamped by the importer: unchanged.
    assert_eq!(stamp(&note, "x-id", "other"), note);
    // A key that merely starts with the property name is another key.
    let longer = stamp("---\nx-id-old: 1\n---\n", "x-id", "abc");
    assert_eq!(recorded_id(&longer, "x-id").as_deref(), Some("abc"));
}

#[test]
fn a_horizontal_rule_is_not_frontmatter() {
    let note = stamp("---\nnot closed", "x-id", "abc");
    assert_eq!(note, "---\nx-id: abc\n---\n---\nnot closed");
}

#[test]
fn recorded_ids_must_be_valid_strings() {
    assert_eq!(recorded_id("---\nx-id: 42\n---\n", "x-id"), None);
    assert_eq!(recorded_id("---\nx-id: [a]\n---\n", "x-id"), None);
    let long = format!("---\nx-id: {}\n---\n", "a".repeat(300));
    assert_eq!(recorded_id(&long, "x-id"), None);
    assert_eq!(recorded_id("no frontmatter", "x-id"), None);
}

fn note(vault: &MemoryVaultWriter, path: &str, content: &str) {
    vault
        .write_file(path, content.as_bytes(), FileTimes::default())
        .unwrap();
}

#[test]
fn the_index_finds_notes_anywhere_but_dot_folders() {
    let vault = MemoryVaultWriter::new();
    note(&vault, "A.md", "---\nx-id: a\n---\n");
    note(&vault, "Deep/Er/B.md", "---\nx-id: b\n---\n");
    note(&vault, ".trash/C.md", "---\nx-id: c\n---\n");
    note(&vault, "D.txt", "---\nx-id: d\n---\n");
    let index = SourceIdIndex::scan(&vault, "x-id");
    assert_eq!(index.get("a"), Some("A.md"));
    assert_eq!(index.get("b"), Some("Deep/Er/B.md"));
    assert_eq!(index.get("c"), None);
    assert_eq!(index.get("d"), None);
}

#[test]
fn a_duplicated_id_matches_nothing() {
    let vault = MemoryVaultWriter::new();
    note(&vault, "A.md", "---\nx-id: same\n---\n");
    note(&vault, "A copy.md", "---\nx-id: same\n---\n");
    assert_eq!(SourceIdIndex::scan(&vault, "x-id").get("same"), None);
}

#[test]
fn oversized_files_are_skipped_unread() {
    struct Huge(MemoryVaultWriter);
    impl VaultWriter for Huge {
        fn exists(&self, p: &str) -> bool {
            self.0.exists(p)
        }
        fn is_folder(&self, p: &str) -> bool {
            self.0.is_folder(p)
        }
        fn create_folder(&self, p: &str) -> crate::error::Result<()> {
            self.0.create_folder(p)
        }
        fn write_file(&self, p: &str, b: &[u8], t: FileTimes) -> crate::error::Result<()> {
            self.0.write_file(p, b, t)
        }
        fn read_file(&self, _: &str) -> crate::error::Result<Vec<u8>> {
            panic!("an oversized file must not be read");
        }
        fn remove_file(&self, p: &str) -> crate::error::Result<()> {
            self.0.remove_file(p)
        }
        fn list_dir(&self, p: &str) -> Vec<String> {
            self.0.list_dir(p)
        }
        fn file_size(&self, _: &str) -> Option<u64> {
            Some(MAX_TEXT_FILE_SIZE + 1)
        }
    }
    let vault = Huge(MemoryVaultWriter::new());
    note(&vault.0, "A.md", "---\nx-id: a\n---\n");
    assert_eq!(SourceIdIndex::scan(&vault, "x-id").get("a"), None);
}
