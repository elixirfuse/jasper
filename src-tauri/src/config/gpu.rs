use serde::Deserialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Must stay in sync with `tauri.conf.json` -> `identifier` because Tauri's
/// `app_config_dir()` resolves to `<config_dir>/<identifier>` (and `apply_disable_gpu_from_config`
/// runs before `tauri::Builder::default()` constructs an `AppHandle`).
const APP_IDENTIFIER: &str = "com.whit3rabbit.jasper";

/// Wry passes these flags to WebView2 by default when `additional_browser_args`
/// is not overridden; setting `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` /
/// `additional_browser_args` replaces them unless re-included.
const WRY_DEFAULT_WEBVIEW2_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

#[derive(Deserialize)]
struct GpuFlag {
    #[serde(default)]
    disable_gpu: bool,
}

#[allow(dead_code)]
pub(crate) fn preinit_config_path_linux(
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    let base = match xdg {
        Some(x) if !x.is_empty() && Path::new(x).is_absolute() => PathBuf::from(x),
        _ => match home {
            Some(h) if !h.is_empty() => PathBuf::from(h).join(".config"),
            _ => return None,
        },
    };
    Some(base.join(APP_IDENTIFIER).join("jasper.json"))
}

#[allow(dead_code)]
pub(crate) fn preinit_config_path_windows(appdata: Option<&OsStr>) -> Option<PathBuf> {
    let base = match appdata {
        Some(a) if !a.is_empty() => PathBuf::from(a),
        _ => return None,
    };
    Some(base.join(APP_IDENTIFIER).join("jasper.json"))
}

#[allow(dead_code)]
pub(crate) fn read_disable_gpu_from_path(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    let Ok(raw) = super::io::read_capped_json(path) else {
        return false;
    };
    serde_json::from_str::<GpuFlag>(&raw)
        .map(|f| f.disable_gpu)
        .unwrap_or(false)
}

#[allow(dead_code)]
pub(crate) fn merge_webview2_disable_gpu_args(existing: Option<&str>) -> String {
    match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            if s.split_whitespace().any(|tok| tok == "--disable-gpu") {
                s.to_string()
            } else {
                format!("{s} --disable-gpu")
            }
        }
        None => format!("{WRY_DEFAULT_WEBVIEW2_ARGS} --disable-gpu"),
    }
}

/// Read `disable_gpu` from `<app_config_dir>/jasper.json` before Tauri
/// initializes its webview and apply platform software-rendering overrides.
///
/// - **Linux (WebKitGTK):** sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` and
///   `WEBKIT_DISABLE_COMPOSITING_MODE=1` when unset.
/// - **Windows (WebView2):** appends `--disable-gpu` to
///   `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (preserving wry's default
///   `--disable-features=...` flags when unset).
/// - **macOS (WKWebView):** no-op; Apple provides no public API or flag to
///   disable hardware acceleration.
pub fn apply_disable_gpu_from_config() {
    #[cfg(target_os = "linux")]
    {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = std::env::var_os("HOME");
        let Some(path) = preinit_config_path_linux(xdg.as_deref(), home.as_deref()) else {
            return;
        };
        if read_disable_gpu_from_path(&path) {
            if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
                std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            }
            if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
                std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA");
        let Some(path) = preinit_config_path_windows(appdata.as_deref()) else {
            return;
        };
        if read_disable_gpu_from_path(&path) {
            let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").ok();
            let merged = merge_webview2_disable_gpu_args(existing.as_deref());
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", merged);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_tmp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("jasper_gpu_{tag}_{}_{}", std::process::id(), nanos))
    }

    #[test]
    fn app_identifier_matches_tauri_conf() {
        let raw = include_str!("../../tauri.conf.json");
        let v: serde_json::Value = serde_json::from_str(raw).expect("parse tauri.conf.json");
        assert_eq!(
            v.get("identifier").and_then(|i| i.as_str()),
            Some(APP_IDENTIFIER)
        );
    }

    // Unix-only: `/custom/xdg` is not absolute on Windows, so the XDG branch
    // falls back to HOME there and the expectations below do not apply.
    #[cfg(unix)]
    #[test]
    fn preinit_config_path_linux_resolves_xdg_and_home() {
        let abs_xdg = OsStr::new("/custom/xdg");
        let home = OsStr::new("/home/alice");
        assert_eq!(
            preinit_config_path_linux(Some(abs_xdg), Some(home)),
            Some(PathBuf::from(
                "/custom/xdg/com.whit3rabbit.jasper/jasper.json"
            ))
        );

        let rel_xdg = OsStr::new("relative/xdg");
        assert_eq!(
            preinit_config_path_linux(Some(rel_xdg), Some(home)),
            Some(PathBuf::from(
                "/home/alice/.config/com.whit3rabbit.jasper/jasper.json"
            ))
        );

        let empty_xdg = OsStr::new("");
        assert_eq!(
            preinit_config_path_linux(Some(empty_xdg), Some(home)),
            Some(PathBuf::from(
                "/home/alice/.config/com.whit3rabbit.jasper/jasper.json"
            ))
        );

        assert_eq!(preinit_config_path_linux(None, None), None);
        assert_eq!(
            preinit_config_path_linux(Some(rel_xdg), Some(OsStr::new(""))),
            None
        );
    }

    #[test]
    fn preinit_config_path_windows_resolves_appdata() {
        assert_eq!(
            preinit_config_path_windows(Some(OsStr::new("C:\\Users\\Alice\\AppData\\Roaming"))),
            Some(
                PathBuf::from("C:\\Users\\Alice\\AppData\\Roaming")
                    .join("com.whit3rabbit.jasper")
                    .join("jasper.json")
            )
        );
        assert_eq!(preinit_config_path_windows(Some(OsStr::new(""))), None);
        assert_eq!(preinit_config_path_windows(None), None);
    }

    #[test]
    fn read_disable_gpu_from_path_handles_missing_and_variants() {
        let dir = unique_tmp_dir("read");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("jasper.json");

        assert!(!read_disable_gpu_from_path(&file));

        std::fs::write(&file, r#"{"disable_gpu":true}"#).unwrap();
        assert!(read_disable_gpu_from_path(&file));

        std::fs::write(&file, r#"{"disable_gpu":false}"#).unwrap();
        assert!(!read_disable_gpu_from_path(&file));

        std::fs::write(&file, r#"{}"#).unwrap();
        assert!(!read_disable_gpu_from_path(&file));

        std::fs::write(&file, r#"{not valid json"#).unwrap();
        assert!(!read_disable_gpu_from_path(&file));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn merge_webview2_disable_gpu_args_preserves_defaults_and_custom_flags() {
        assert_eq!(
            merge_webview2_disable_gpu_args(None),
            format!("{WRY_DEFAULT_WEBVIEW2_ARGS} --disable-gpu")
        );
        assert_eq!(
            merge_webview2_disable_gpu_args(Some("   ")),
            format!("{WRY_DEFAULT_WEBVIEW2_ARGS} --disable-gpu")
        );
        assert_eq!(
            merge_webview2_disable_gpu_args(Some("--remote-debugging-port=9222")),
            "--remote-debugging-port=9222 --disable-gpu"
        );
        assert_eq!(
            merge_webview2_disable_gpu_args(Some(" --disable-gpu --foo=bar ")),
            "--disable-gpu --foo=bar"
        );
    }
}
