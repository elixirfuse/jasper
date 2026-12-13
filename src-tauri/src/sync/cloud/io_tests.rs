use super::in_cloud_folder;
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
