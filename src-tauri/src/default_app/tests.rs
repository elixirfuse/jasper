use super::desktop_entry::find;
use super::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[test]
fn kinds_are_exactly_the_openable_extensions() {
    let ours: BTreeSet<_> = KINDS.iter().flat_map(|k| k.extensions).collect();
    let openable: BTreeSet<_> = crate::external_open::OPENABLE_EXTENSIONS.iter().collect();
    assert_eq!(ours, openable);
}

#[test]
fn linux_offers_markdown_only() {
    let ids = |os| kinds_for(os).iter().map(|k| k.id).collect::<Vec<_>>();
    assert_eq!(ids("linux"), ["markdown"]);
    assert_eq!(ids("macos"), ["markdown", "canvas", "base"]);
    assert_eq!(ids("windows"), ["markdown", "canvas", "base"]);
}

#[test]
fn a_kind_is_default_only_when_every_extension_is() {
    let with = |md, markdown| {
        kind_status(&KINDS[0], |ext| if ext == "md" { md } else { markdown }).is_default
    };
    assert_eq!(with(Some(true), Some(true)), Some(true));
    assert_eq!(with(Some(true), Some(false)), Some(false));
    assert_eq!(with(None, Some(false)), Some(false));
    assert_eq!(with(Some(true), None), None);
}

#[test]
fn status_has_the_shape_the_settings_row_reads() {
    let status = DefaultAppStatus {
        method: Method::SystemSettings,
        kinds: vec![kind_status(&KINDS[1], |_| None)],
    };
    assert_eq!(
        serde_json::to_value(status).unwrap(),
        serde_json::json!({
            "method": "system_settings",
            "kinds": [{ "id": "canvas", "is_default": null }],
        })
    );
}

/// A `cargo test` binary is no installed app, on any platform but Windows.
#[cfg(not(windows))]
#[test]
fn a_bare_binary_changes_nothing() {
    let status = make_default().unwrap();
    assert_eq!(status.method, Method::NotInstalled);
}

fn entry(dir: &Path, name: &str, exec: &str, mime: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let text = format!("[Desktop Entry]\nType=Application\nExec={exec}\nMimeType={mime}\n");
    std::fs::write(dir.join(name), text).unwrap();
}

const MIMES: &str = "text/markdown;application/json;x-scheme-handler/jasper";

#[test]
fn finds_the_desktop_file_whatever_its_name() {
    let tmp = tempfile::tempdir().unwrap();
    let apps = tmp.path().join("applications");
    let exe = [PathBuf::from("/usr/bin/jasper")];
    entry(&apps, "code.desktop", "/usr/bin/code %F", "text/markdown");
    // What the deep-link plugin writes: same program, no Markdown.
    entry(
        &apps,
        "a-handler.desktop",
        "jasper %u",
        "x-scheme-handler/jasper",
    );
    assert_eq!(find(std::slice::from_ref(&apps), &exe), None);

    entry(&apps, "Jasper.desktop", "jasper", MIMES);
    let dirs = [tmp.path().join("missing"), apps];
    assert_eq!(find(&dirs, &exe).as_deref(), Some("Jasper.desktop"));
}

// `/opt/...` is not an absolute path on Windows.
#[cfg(unix)]
#[test]
fn desktop_file_exec_forms() {
    let tmp = tempfile::tempdir().unwrap();
    let ours = [PathBuf::from("/opt/My Apps/Jasper.AppImage")];
    let found = |text: &str| {
        std::fs::write(tmp.path().join("x.desktop"), text).unwrap();
        find(&[tmp.path().to_path_buf()], &ours).is_some()
    };
    let md = "MimeType=text/markdown;";
    assert!(found(&format!(
        "[Desktop Entry]\nExec=\"/opt/My Apps/Jasper.AppImage\" %U\n{md}"
    )));
    assert!(!found(&format!(
        "[Desktop Entry]\nExec=/opt/other/Jasper.AppImage\n{md}"
    )));
    assert!(!found(&format!(
        "[Desktop Entry]\nHidden=true\nExec=Jasper.AppImage\n{md}"
    )));
    // Another group's Exec is not the program the entry starts.
    assert!(!found(&format!(
        "[Desktop Entry]\nExec=code\n{md}\n[Desktop Action new]\nExec=Jasper.AppImage"
    )));
    assert!(!found("not a desktop file"));
}

#[cfg(unix)]
#[test]
fn the_users_folder_wins_and_defaults_apply() {
    use super::desktop_entry::application_dirs;
    let os = |s: &str| Some(s.into());
    assert_eq!(
        application_dirs(None, None, os("/home/a")),
        [
            PathBuf::from("/home/a/.local/share/applications"),
            "/usr/local/share/applications".into(),
            "/usr/share/applications".into(),
        ]
    );
    assert_eq!(
        application_dirs(os("/data"), os("/x:relative:/y"), os("/home/a")),
        [
            PathBuf::from("/data/applications"),
            "/x/applications".into(),
            "/y/applications".into(),
        ]
    );
}
