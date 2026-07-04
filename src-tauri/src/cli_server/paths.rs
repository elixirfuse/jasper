use std::path::PathBuf;

/// Resolve the socket/pipe address for this platform. Mirrors Obsidian's
/// selection (card EH-0006):
///   - macOS: `~/.jasper-cli.sock` (XDG_RUNTIME_DIR skipped on darwin).
///   - Linux: `$XDG_RUNTIME_DIR/.jasper-cli.sock`, falling back to `~/.jasper-cli.sock`.
///   - Windows: `\\.\pipe\jasper-cli-<username>`.
pub fn socket_path() -> PathBuf {
    socket_path_for_platform()
}

#[cfg(windows)]
fn socket_path_for_platform() -> PathBuf {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".to_owned());
    PathBuf::from(format!(r"\\.\pipe\jasper-cli-{user}"))
}

#[cfg(target_os = "macos")]
fn socket_path_for_platform() -> PathBuf {
    // macOS: skip XDG_RUNTIME_DIR (matches Obsidian's darwin branch).
    home_dir_path(".jasper-cli.sock")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn socket_path_for_platform() -> PathBuf {
    // Linux: XDG_RUNTIME_DIR first, then home.
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join(".jasper-cli.sock");
        }
    }
    home_dir_path(".jasper-cli.sock")
}

/// `~/.jasper-cli.sock` resolved from `$HOME`. Falls back to a literal `~`
/// (the daemon will surface a clear bind error if HOME is unset).
#[cfg(not(windows))]
fn home_dir_path(name: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "~".to_owned());
    PathBuf::from(home).join(name)
}
