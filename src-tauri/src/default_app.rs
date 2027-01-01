//! Making Jasper the app the system opens notes with (Settings > General).
//!
//! The list of types is fixed here and the app is always the running one, so
//! a caller can only ever ask for "Jasper, for Jasper's own types": plugins
//! share the webview IPC and must not be able to name a type or a program.
//! Glue: `commands/default_app.rs`.

use std::sync::Mutex;

use serde::Serialize;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod desktop_entry;
#[cfg(target_os = "linux")]
#[path = "default_app/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "default_app/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "default_app/windows.rs"]
mod platform;

/// A file type as the user sees it. `id` is also the key of its label in the UI.
#[derive(Debug, PartialEq, Eq)]
pub struct FileKind {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
}

/// Together these are exactly `external_open::OPENABLE_EXTENSIONS` (tested).
const KINDS: &[FileKind] = &[
    FileKind {
        id: "markdown",
        extensions: &["md", "markdown"],
    },
    FileKind {
        id: "canvas",
        extensions: &["canvas"],
    },
    FileKind {
        id: "base",
        extensions: &["base"],
    },
];

/// The kinds offered on `os`. Linux sets defaults per MIME type, and there
/// canvas and base files are plain `application/json` and `application/yaml`:
/// taking those would make Jasper open every JSON and YAML file.
fn kinds_for(os: &str) -> &'static [FileKind] {
    match os {
        "linux" => &KINDS[..1],
        _ => KINDS,
    }
}

/// What the button can do for this copy of Jasper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)] // each platform uses some of these
pub enum Method {
    /// Jasper asks the system to change the defaults.
    Direct,
    /// Only the user may change them: the button opens the system's page.
    SystemSettings,
    /// macOS runs a downloaded app from a throwaway path until it is moved.
    MoveApp,
    /// This copy is not registered with the system (bare binary, AppImage).
    NotInstalled,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KindStatus {
    pub id: &'static str,
    /// `None`: the system did not say.
    pub is_default: Option<bool>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct DefaultAppStatus {
    pub method: Method,
    pub kinds: Vec<KindStatus>,
}

/// A kind is Jasper's only when every one of its extensions is.
fn kind_status(kind: &FileKind, is_default: impl Fn(&str) -> Option<bool>) -> KindStatus {
    let states: Vec<_> = kind.extensions.iter().map(|ext| is_default(ext)).collect();
    let is_default = if states.contains(&Some(false)) {
        Some(false)
    } else if states.contains(&None) {
        None
    } else {
        Some(true)
    };
    KindStatus {
        id: kind.id,
        is_default,
    }
}

/// Reads the real state from the system. Blocking.
pub fn status() -> DefaultAppStatus {
    DefaultAppStatus {
        method: platform::method(),
        kinds: kinds_for(std::env::consts::OS)
            .iter()
            .map(|kind| kind_status(kind, platform::is_default))
            .collect(),
    }
}

/// Asks the system to open Jasper's types with Jasper, then reads the state
/// again: the user may say no to the system's own question, and that is a
/// normal outcome, not an error. Blocking, for as long as that question is up.
pub fn make_default() -> Result<DefaultAppStatus, String> {
    // One at a time: each call can put system dialogs on the screen.
    static RUNNING: Mutex<()> = Mutex::new(());
    let Ok(_running) = RUNNING.try_lock() else {
        return Err("already waiting for the system".into());
    };

    let before = status();
    if matches!(before.method, Method::MoveApp | Method::NotInstalled) {
        return Ok(before);
    }
    let missing: Vec<&str> = kinds_for(std::env::consts::OS)
        .iter()
        .zip(&before.kinds)
        .filter(|(_, status)| status.is_default != Some(true))
        .flat_map(|(kind, _)| kind.extensions.iter().copied())
        .collect();
    if missing.is_empty() {
        return Ok(before);
    }
    platform::make_default(&missing)?;
    Ok(status())
}

#[cfg(test)]
#[path = "default_app/tests.rs"]
mod tests;
