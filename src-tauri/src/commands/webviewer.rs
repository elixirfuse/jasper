//! Tauri commands for managing Web Viewer native child webviews (`wv-*`).
//!
//! All commands that touch `Window::add_child` or `Webview` are `async fn`
//! to avoid WebView2 deadlocks on Windows.

use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, WebviewBuilder, WebviewUrl};
use tauri_plugin_opener::OpenerExt;

use crate::webviewer::{fetch_reader_page, validate_label, validate_web_url, ReaderPage};

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn webviewer_ensure(
    window: tauri::Window,
    app: AppHandle,
    label: String,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    validate_label(&label)?;
    let parsed = validate_web_url(&url)?;
    let w = width.max(1.0);
    let h = height.max(1.0);

    if let Some(existing) = app.get_webview(&label) {
        let _ = existing.set_bounds(Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(w, h).into(),
        });
        let _ = existing.show();
        if existing.url().ok().as_ref() != Some(&parsed) {
            existing.navigate(parsed).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }

    let emit_win = window.clone();
    let emit_label = label.clone();
    let builder = WebviewBuilder::new(&label, WebviewUrl::External(parsed))
        .on_document_title_changed(move |_wv, title| {
            use tauri::Emitter;
            let _ = emit_win.emit(
                "webviewer://title-changed",
                serde_json::json!({
                    "label": emit_label,
                    "title": title,
                }),
            );
        });

    window
        .add_child(builder, LogicalPosition::new(x, y), LogicalSize::new(w, h))
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn webviewer_navigate(app: AppHandle, label: String, url: String) -> Result<(), String> {
    validate_label(&label)?;
    let parsed = validate_web_url(&url)?;
    let wv = app
        .get_webview(&label)
        .ok_or_else(|| "webviewer not mounted".to_owned())?;
    wv.navigate(parsed).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn webviewer_set_bounds(
    app: AppHandle,
    label: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    validate_label(&label)?;
    if let Some(wv) = app.get_webview(&label) {
        wv.set_bounds(Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(width.max(1.0), height.max(1.0)).into(),
        })
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn webviewer_set_visible(
    app: AppHandle,
    label: String,
    visible: bool,
) -> Result<(), String> {
    validate_label(&label)?;
    if let Some(wv) = app.get_webview(&label) {
        if visible {
            wv.show().map_err(|e| e.to_string())?;
        } else {
            wv.hide().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn webviewer_close(app: AppHandle, label: String) -> Result<(), String> {
    validate_label(&label)?;
    if let Some(wv) = app.get_webview(&label) {
        wv.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn webviewer_nav_action(
    app: AppHandle,
    label: String,
    action: String,
) -> Result<(), String> {
    validate_label(&label)?;
    let script = match action.as_str() {
        "back" => "window.history.back();",
        "forward" => "window.history.forward();",
        "reload" => "window.location.reload();",
        _ => return Err("unknown navigation action".into()),
    };
    let wv = app
        .get_webview(&label)
        .ok_or_else(|| "webviewer not mounted".to_owned())?;
    wv.eval(script).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn webviewer_set_zoom(app: AppHandle, label: String, zoom: f64) -> Result<(), String> {
    validate_label(&label)?;
    let clamped = if zoom.is_finite() {
        zoom.clamp(0.5, 3.0)
    } else {
        1.0
    };
    if let Some(wv) = app.get_webview(&label) {
        wv.set_zoom(clamped).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn webviewer_clear_data(app: AppHandle) -> Result<(), String> {
    for (label, wv) in app.webviews() {
        if label.starts_with("wv-") {
            let _ = wv.clear_all_browsing_data();
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn webviewer_open_external(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = validate_web_url(&url)?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("external open requires http or https".into());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn webviewer_fetch_reader(url: String) -> Result<ReaderPage, String> {
    tokio::task::spawn_blocking(move || fetch_reader_page(&url))
        .await
        .map_err(|e| format!("reader task failed: {e}"))?
}

/// Close all child webviews (`wv-*`) attached to `window_label`.
pub fn close_all_for_window(app: &AppHandle, window_label: &str) {
    for (label, wv) in app.webviews() {
        if label.starts_with("wv-") && wv.window().label() == window_label {
            let _ = wv.close();
        }
    }
}

/// Close all child webviews (`wv-*`) across the app (used on vault teardown).
pub fn close_all_webviews(app: &AppHandle) {
    for (label, wv) in app.webviews() {
        if label.starts_with("wv-") {
            let _ = wv.close();
        }
    }
}
