use super::{in_cloud_folder, is_listed};
use std::path::Path;

#[test]
fn a_vault_in_a_folder_another_program_syncs_is_recognised() {
    let in_ = |path: &str| in_cloud_folder(Path::new(path));
    assert!(in_("/Users/me/Dropbox/Notes"));
    assert!(in_("/Users/me/Dropbox (Work)/Notes"));
    assert!(in_(
        "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/Notes"
    ));
    // Built with `join`, so the folders split on every platform.
    let one_drive = Path::new("/Users/me")
        .join("OneDrive - Contoso")
        .join("Notes");
    assert!(in_cloud_folder(&one_drive));
    // Whole folders only, wherever they are in the path.
    assert!(!in_("/Users/me/Notes"));
    assert!(!in_("/Users/me/Documents/OneDriveNotes/Notes"));
    assert!(!in_("/Users/me/DropboxNotes"));
    assert!(!in_("/Users/me/Library/CloudStorage/Notes"));
    assert!(!in_cloud_folder(Path::new("")));
}

#[test]
fn a_file_is_listed_under_its_exact_name_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Notes/sub.md")).unwrap();
    std::fs::write(root.join("Notes/A.md"), "x").unwrap();
    let listed = |rel: &str| is_listed(root, rel).unwrap();
    assert!(listed("Notes/A.md"));
    // On a disk that ignores case these two open the same file.
    assert!(!listed("Notes/a.md"));
    assert!(!listed("notes/A.md"));
    // Gone, a folder, and below a file.
    assert!(!listed("Notes/b.md"));
    assert!(!listed("Gone/A.md"));
    assert!(!listed("Notes/sub.md"));
    assert!(!listed("Notes/A.md/b.md"));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("Notes/A.md"), root.join("Notes/link.md")).unwrap();
        std::os::unix::fs::symlink(root.join("Notes"), root.join("Linked")).unwrap();
        assert!(!listed("Notes/link.md"));
        assert!(!listed("Linked/A.md"));
    }
}
