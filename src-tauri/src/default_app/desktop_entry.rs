//! Finding Jasper's own installed `.desktop` file (Linux). Its name follows
//! the bundle's product name, which has changed before, so it is recognized by
//! what it runs and not by what it is called. Free of `cfg(linux)` so the
//! tests also run on macOS.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(super) const MARKDOWN_MIME: &str = "text/markdown";

/// The `applications` folders, the one that wins first (XDG base directories).
pub(super) fn application_dirs(
    data_home: Option<OsString>,
    data_dirs: Option<OsString>,
    home: Option<OsString>,
) -> Vec<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty());
    let user = set(data_home)
        .map(PathBuf::from)
        .or_else(|| set(home).map(|h| PathBuf::from(h).join(".local/share")));
    let system = set(data_dirs).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    user.into_iter()
        .chain(std::env::split_paths(&system))
        // The spec says to ignore relative entries.
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("applications"))
        .collect()
}

/// The program an `Exec=` line starts.
fn exec_program(exec: &str) -> Option<&str> {
    let exec = exec.trim_start();
    match exec.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => exec.split_whitespace().next(),
    }
    .filter(|program| !program.is_empty())
}

/// Whether this entry starts one of `programs` and says it opens Markdown. A
/// bare name in `Exec=` is looked up on the PATH, so it is compared by name.
fn is_ours(entry: &str, programs: &[PathBuf]) -> bool {
    let (mut exec, mut mime, mut hidden) = (None, "", false);
    let main_group = entry
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['));
    for line in main_group {
        match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("Exec", value)) => exec = exec_program(value),
            Some(("MimeType", value)) => mime = value,
            Some(("Hidden", value)) => hidden = value == "true",
            _ => {}
        }
    }
    let Some(program) = exec.map(Path::new) else {
        return false;
    };
    !hidden
        && mime.split(';').any(|m| m.trim() == MARKDOWN_MIME)
        && programs.iter().any(|ours| {
            if program.is_absolute() {
                program == ours || program.canonicalize().is_ok_and(|p| p == *ours)
            } else {
                Some(program.as_os_str()) == ours.file_name()
            }
        })
}

/// The file name (desktop file id) of the entry that starts Jasper.
pub(super) fn find(dirs: &[PathBuf], programs: &[PathBuf]) -> Option<String> {
    dirs.iter().find_map(|dir| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.ends_with(".desktop"))
            .collect();
        names.sort();
        names.into_iter().find(|name| {
            std::fs::read_to_string(dir.join(name)).is_ok_and(|text| is_ours(&text, programs))
        })
    })
}
