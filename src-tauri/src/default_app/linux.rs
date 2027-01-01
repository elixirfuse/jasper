//! Linux: `xdg-mime`, for `text/markdown` only (see `kinds_for`).

use std::path::PathBuf;
use std::process::Command;

use super::desktop_entry::{application_dirs, find, MARKDOWN_MIME};
use super::Method;

fn desktop_file() -> Option<String> {
    let env = |name| std::env::var_os(name);
    let dirs = application_dirs(env("XDG_DATA_HOME"), env("XDG_DATA_DIRS"), env("HOME"));
    // An AppImage runs from a mount point; $APPIMAGE is the file the user has.
    let programs: Vec<PathBuf> = std::env::current_exe()
        .ok()
        .into_iter()
        .chain(env("APPIMAGE").map(PathBuf::from))
        .collect();
    find(&dirs, &programs)
}

fn xdg_mime(args: &[&str]) -> Result<String, String> {
    let out = Command::new("xdg-mime")
        .args(args)
        .output()
        .map_err(|e| format!("xdg-mime: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("xdg-mime: {} {}", out.status, why.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub(super) fn method() -> Method {
    match desktop_file() {
        Some(_) => Method::Direct,
        None => Method::NotInstalled,
    }
}

pub(super) fn is_default(_extension: &str) -> Option<bool> {
    let current = xdg_mime(&["query", "default", MARKDOWN_MIME]).ok()?;
    Some(desktop_file().is_some_and(|ours| ours == current))
}

pub(super) fn make_default(_extensions: &[&str]) -> Result<(), String> {
    let ours = desktop_file().ok_or("Jasper's .desktop file was not found")?;
    xdg_mime(&["default", &ours, MARKDOWN_MIME]).map(drop)
}
