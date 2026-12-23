//! C ABI bindings for the jasper-import engine.
//!
//! Surface for Swift and Android (JNI) hosts:
//!
//! - [`jasper_import_version`] — engine version string.
//! - [`jasper_import_formats`] — JSON array of supported formats.
//! - [`jasper_import_detect`] — best-effort format detection from paths.
//! - [`jasper_import_run`] — run an import to completion (blocking).
//! - [`jasper_import_run_async`] / [`jasper_import_cancel`] /
//!   [`jasper_import_wait`] — background run with cancellation.
//! - [`jasper_import_string_free`] — free every string this library hands
//!   out.
//!
//! All JSON in/out uses the same shapes as the Rust API:
//! `ImportOptions` serializes verbatim; run results are
//! `{"ok": bool, "error": string|null, "durationMs": n, "stats": {...},
//! "log": [...], "logTruncated": bool}`.
//!
//! Callbacks (`jasper_import_progress_cb`) receive `(kind, a, b, message,
//! user_data)` where `kind` is 0 = status, 1 = progress, 2 = log entry
//! (`message` holds the JSON-encoded [`ImportLogEntry`]). Pass null to
//! run silently; pull the log from the run result instead.
//!
//! Every pointer returned by this library is owned by the caller and must
//! be released with [`jasper_import_string_free`] (strings) or
//! [`jasper_import_job_free`] (job handles).

use base64::Engine as _;
use jasper_import::{
    clear_default_http_transport, detect_format, importer_for, set_default_http_transport,
    spec_for, validate_format_options, validate_import_source, FormatId, HttpRequest, HttpResponse,
    HttpTransport, ImportContext, ImportError, ImportHooks, ImportLogEntry, ImportOptions,
    SourceRoot,
};
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Maximum serialized JSON envelope size accepted from the FFI HTTP callback.
const MAX_FFI_HTTP_JSON_BYTES: usize = 64 * 1024 * 1024; // 64 MiB

/// Progress callback: `kind` 0 = status, 1 = progress, 2 = log entry.
pub type JasperImportProgressCb =
    extern "C" fn(kind: u32, a: u64, b: u64, message: *const c_char, user_data: *mut c_void);

/// Legacy host HTTP callback returning a NUL-terminated UTF-8 JSON string.
/// Prefer [`JasperImportHttpBufCb`] so the host supplies an explicit byte length.
pub type JasperImportHttpCb = unsafe extern "C" fn(
    method: *const c_char,
    url: *const c_char,
    headers_json: *const c_char,
    body_ptr: *const u8,
    body_len: usize,
    user_data: *mut c_void,
) -> *mut c_char;

/// Host HTTP callback returning an explicit `(ptr, *out_len)` UTF-8 JSON buffer
/// of shape `{"status": 200, "headers": [["k", "v"]], "bodyBase64": "...", "error": null}`
/// (or `"body"` string instead of `"bodyBase64"`), freed with `free_cb` when provided.
pub type JasperImportHttpBufCb = unsafe extern "C" fn(
    method: *const c_char,
    url: *const c_char,
    headers_json: *const c_char,
    body_ptr: *const u8,
    body_len: usize,
    out_len: *mut usize,
    user_data: *mut c_void,
) -> *mut u8;

/// Callback used to free the pointer returned by [`JasperImportHttpCb`].
pub type JasperImportFreeFn = unsafe extern "C" fn(ptr: *mut c_char);

/// Callback used to free the pointer returned by [`JasperImportHttpBufCb`].
pub type JasperImportBufFreeFn = unsafe extern "C" fn(ptr: *mut u8, len: usize);

enum HttpCbKind {
    CString {
        cb: JasperImportHttpCb,
        free_cb: Option<JasperImportFreeFn>,
    },
    Buffer {
        cb: JasperImportHttpBufCb,
        free_cb: Option<JasperImportBufFreeFn>,
    },
}

struct FfiHttpTransport {
    kind: HttpCbKind,
    user_data: *mut c_void,
}

unsafe impl Send for FfiHttpTransport {}
unsafe impl Sync for FfiHttpTransport {}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FfiHttpResponsePayload {
    #[serde(default)]
    status: u16,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body_base64: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// Scan at most `max_len` bytes from `ptr` looking for a NUL terminator.
/// Returns `None` if no terminator appears within `max_len`.
unsafe fn bounded_cstr_bytes(ptr: *const c_char, max_len: usize) -> Option<Vec<u8>> {
    let bytes = ptr as *const u8;
    for i in 0..max_len {
        if *bytes.add(i) == 0 {
            return Some(std::slice::from_raw_parts(bytes, i).to_vec());
        }
    }
    None
}

impl HttpTransport for FfiHttpTransport {
    fn request(&self, request: HttpRequest) -> jasper_import::Result<HttpResponse> {
        if !request.url.starts_with("https://") {
            return Err(ImportError::Network(
                "FFI HTTP transport only allows https:// URLs".into(),
            ));
        }
        let method = CString::new(request.method.replace('\0', ""))
            .map_err(|e| ImportError::Network(format!("invalid HTTP method: {e}")))?;
        let url = CString::new(request.url.replace('\0', ""))
            .map_err(|e| ImportError::Network(format!("invalid URL: {e}")))?;
        let headers_val = serde_json::Value::Array(
            request
                .headers
                .iter()
                .map(|(k, v)| serde_json::json!([k, v]))
                .collect(),
        );
        let headers_c = CString::new(headers_val.to_string())
            .map_err(|e| ImportError::Network(format!("invalid headers JSON: {e}")))?;
        let (body_ptr, body_len) = match &request.body {
            Some(bytes) if !bytes.is_empty() => (bytes.as_ptr(), bytes.len()),
            _ => (ptr::null(), 0),
        };

        let payload_bytes: Vec<u8> = match &self.kind {
            HttpCbKind::CString { cb, free_cb } => {
                let raw_ptr = unsafe {
                    cb(
                        method.as_ptr(),
                        url.as_ptr(),
                        headers_c.as_ptr(),
                        body_ptr,
                        body_len,
                        self.user_data,
                    )
                };
                if raw_ptr.is_null() {
                    return Err(ImportError::Network(
                        "HTTP transport callback returned null".into(),
                    ));
                }
                let res = unsafe { bounded_cstr_bytes(raw_ptr, MAX_FFI_HTTP_JSON_BYTES) };
                if let Some(free_fn) = free_cb {
                    unsafe { free_fn(raw_ptr) };
                }
                res.ok_or_else(|| {
                    ImportError::Network(
                        "HTTP response exceeded maximum allowed size or lacked NUL terminator"
                            .into(),
                    )
                })?
            }
            HttpCbKind::Buffer { cb, free_cb } => {
                let mut out_len: usize = 0;
                let raw_ptr = unsafe {
                    cb(
                        method.as_ptr(),
                        url.as_ptr(),
                        headers_c.as_ptr(),
                        body_ptr,
                        body_len,
                        &mut out_len,
                        self.user_data,
                    )
                };
                if raw_ptr.is_null() {
                    return Err(ImportError::Network(
                        "HTTP transport callback returned null".into(),
                    ));
                }
                if out_len > MAX_FFI_HTTP_JSON_BYTES {
                    if let Some(free_fn) = free_cb {
                        unsafe { free_fn(raw_ptr, out_len) };
                    }
                    return Err(ImportError::Network(
                        "HTTP response exceeded maximum allowed size".into(),
                    ));
                }
                let bytes = unsafe { std::slice::from_raw_parts(raw_ptr, out_len).to_vec() };
                if let Some(free_fn) = free_cb {
                    unsafe { free_fn(raw_ptr, out_len) };
                }
                bytes
            }
        };

        let parsed: FfiHttpResponsePayload = serde_json::from_slice(&payload_bytes)
            .map_err(|e| ImportError::Network(format!("invalid FFI HTTP response JSON: {e}")))?;
        if let Some(err) = parsed.error.filter(|e| !e.trim().is_empty()) {
            return Err(ImportError::Network(err));
        }
        let body = if let Some(b64) = parsed.body_base64 {
            let max_b64 = ((jasper_import::http::MAX_RESPONSE_BYTES / 3) + 2) * 4;
            if b64.len() as u64 > max_b64 {
                return Err(ImportError::Network(
                    "HTTP response exceeded maximum allowed size".into(),
                ));
            }
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64.as_bytes())
                .map_err(|e| ImportError::Network(format!("invalid base64 HTTP body: {e}")))?;
            if decoded.len() as u64 > jasper_import::http::MAX_RESPONSE_BYTES {
                return Err(ImportError::Network(
                    "HTTP response exceeded maximum allowed size".into(),
                ));
            }
            decoded
        } else if let Some(text) = parsed.body {
            if text.len() as u64 > jasper_import::http::MAX_RESPONSE_BYTES {
                return Err(ImportError::Network(
                    "HTTP response exceeded maximum allowed size".into(),
                ));
            }
            text.into_bytes()
        } else {
            Vec::new()
        };

        Ok(HttpResponse {
            status: parsed.status,
            headers: parsed.headers,
            body,
        })
    }
}

/// Register (or clear when `cb` is null) the host HTTP transport used by
/// network-backed importers (`notion-api`, `airtable-api`, `onenote`).
///
/// # Safety
/// If `cb` is non-null, it (and `free_cb` / `user_data` if provided) must
/// remain valid and thread-safe for the lifetime of any running import.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_set_http_transport(
    cb: Option<JasperImportHttpCb>,
    free_cb: Option<JasperImportFreeFn>,
    user_data: *mut c_void,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| match cb {
        Some(cb) => set_default_http_transport(Arc::new(FfiHttpTransport {
            kind: HttpCbKind::CString { cb, free_cb },
            user_data,
        })),
        None => clear_default_http_transport(),
    }));
}

/// Register (or clear when `cb` is null) an explicit `(ptr, len)` host HTTP
/// transport callback used by network-backed importers.
///
/// # Safety
/// If `cb` is non-null, it (and `free_cb` / `user_data` if provided) must
/// remain valid and thread-safe for the lifetime of any running import.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_set_http_transport_buf(
    cb: Option<JasperImportHttpBufCb>,
    free_cb: Option<JasperImportBufFreeFn>,
    user_data: *mut c_void,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| match cb {
        Some(cb) => set_default_http_transport(Arc::new(FfiHttpTransport {
            kind: HttpCbKind::Buffer { cb, free_cb },
            user_data,
        })),
        None => clear_default_http_transport(),
    }));
}

struct JobState {
    thread: Option<std::thread::JoinHandle<String>>,
    finished: bool,
}

/// Opaque background-job handle with internally synchronized state.
pub struct JasperImportJob {
    ctx: Arc<ImportContext>,
    state: Mutex<JobState>,
}

struct CbHooks {
    cb: JasperImportProgressCb,
    user_data: *mut c_void,
}
unsafe impl Send for CbHooks {}
unsafe impl Sync for CbHooks {}

impl ImportHooks for CbHooks {
    fn on_status(&self, message: &str) {
        let Ok(msg) = CString::new(message) else {
            return;
        };
        (self.cb)(0, 0, 0, msg.as_ptr(), self.user_data);
    }

    fn on_progress(&self, current: u64, total: u64) {
        let Ok(msg) = CString::new("") else {
            return;
        };
        (self.cb)(1, current, total, msg.as_ptr(), self.user_data);
    }

    fn on_log(&self, entry: &ImportLogEntry) {
        let Ok(msg) = CString::new(log_entry_json(entry).to_string()) else {
            return;
        };
        (self.cb)(2, 0, 0, msg.as_ptr(), self.user_data);
    }
}

/// A log entry as hosts receive it, from the callback and in the run result.
fn log_entry_json(entry: &ImportLogEntry) -> serde_json::Value {
    serde_json::json!({
        "outcome": entry.outcome.to_string(),
        "name": entry.name,
        "reason": entry.reason,
        "code": entry.code,
    })
}

/// Hand a Rust string across the FFI boundary (never null).
fn hand_out(value: String) -> *mut c_char {
    // Interior NULs cannot survive JSON/CString; replace defensively.
    let value = value.replace('\0', "�");
    match CString::new(value) {
        Ok(s) => s.into_raw(),
        Err(_) => CString::new("")
            .expect("empty string has no NUL")
            .into_raw(),
    }
}

/// Free a string returned by this library.
///
/// # Safety
/// `s` must be a pointer handed out by this library, and must not be
/// freed twice.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_string_free(s: *mut c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !s.is_null() {
            drop(CString::from_raw(s));
        }
    }));
}

/// Engine version as a semver string.
#[no_mangle]
pub extern "C" fn jasper_import_version() -> *mut c_char {
    catch_unwind(|| hand_out(jasper_import::VERSION.to_string()))
        .unwrap_or_else(|_| hand_out(String::new()))
}

/// The supported formats as a JSON array:
/// `[{"id","label","extensions":[...],"defaultFolder","description"}]`.
#[no_mangle]
pub extern "C" fn jasper_import_formats() -> *mut c_char {
    catch_unwind(|| {
        let formats: Vec<serde_json::Value> = FormatId::all()
            .iter()
            .map(|id| {
                let importer = importer_for(*id);
                serde_json::json!({
                    "id": id.id(),
                    "label": id.label(),
                    "extensions": importer.extensions(),
                    "defaultFolder": importer.default_output_folder(),
                    "description": importer.description(),
                })
            })
            .collect();
        hand_out(serde_json::Value::Array(formats).to_string())
    })
    .unwrap_or_else(|_| hand_out("[]".to_string()))
}

/// Best-effort format detection for the given source paths.
/// Returns `{"format": "<id>" | null}`.
///
/// # Safety
/// `paths_json` must be a NUL-terminated UTF-8 C string holding a JSON
/// array of path strings, or null.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_detect(paths_json: *const c_char) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        let detected: Option<String> = (|| {
            if paths_json.is_null() {
                return None;
            }
            let paths: Vec<String> =
                serde_json::from_slice(CStr::from_ptr(paths_json).to_bytes()).ok()?;
            let root = SourceRoot::from_disk_paths(&paths).ok()?;
            let format = detect_format(&root)?;
            Some(format.id().to_string())
        })();

        let value = serde_json::json!({ "format": detected });
        hand_out(value.to_string())
    }))
    .unwrap_or_else(|_| hand_out(r#"{"format":null}"#.to_string()))
}

/// Configuration for one import run (JSON keys are camelCase).
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RunConfig {
    /// Format id from [`jasper_import_formats`].
    format: String,
    /// Paths of picked files/folders on disk.
    #[serde(default)]
    source_paths: Vec<String>,
    /// Destination vault root directory (created when missing).
    vault_path: String,
    /// `ImportOptions` JSON (output folder, duplicates, templates,
    /// format-specific options).
    #[serde(default)]
    options: ImportOptions,
}

fn error_json_string(msg: &str) -> String {
    serde_json::json!({ "ok": false, "error": msg }).to_string()
}

/// Run an import to completion. Blocking; returns the run-result JSON.
///
/// # Safety
/// `config_json` must be a NUL-terminated UTF-8 C string, or null.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_run(config_json: *const c_char) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        let value = (|| -> Result<String, String> {
            if config_json.is_null() {
                return Err("null config_json".into());
            }
            let config: RunConfig = serde_json::from_slice(CStr::from_ptr(config_json).to_bytes())
                .map_err(|e| format!("invalid run config: {e}"))?;
            let ctx = Arc::new(ImportContext::new());
            Ok(run_with_ctx(&config, ctx))
        })();

        hand_out(value.unwrap_or_else(|e| error_json_string(&e)))
    }))
    .unwrap_or_else(|_| hand_out(error_json_string("internal panic in jasper_import_run")))
}

/// Start an import on a background thread. Returns an opaque job handle
/// (release with [`jasper_import_job_free`] after [`jasper_import_wait`]).
/// Returns null when `config_json` is null or malformed (reason in `error_json`).
///
/// # Safety
/// `config_json` must be null or a valid NUL-terminated UTF-8 C string.
/// `error_json` must be null or a valid writable pointer to a `*mut c_char` slot
/// (need not be initialized). `user_data` must outlive the job or be null.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_run_async(
    config_json: *const c_char,
    progress_cb: Option<JasperImportProgressCb>,
    user_data: *mut c_void,
    error_json: *mut *mut c_char,
) -> *mut JasperImportJob {
    catch_unwind(AssertUnwindSafe(|| {
        if config_json.is_null() {
            if !error_json.is_null() {
                ptr::write(error_json, hand_out(error_json_string("null config_json")));
            }
            return ptr::null_mut();
        }
        let parsed: Result<RunConfig, String> =
            serde_json::from_slice(CStr::from_ptr(config_json).to_bytes())
                .map_err(|e| format!("invalid run config: {e}"));
        let config = match parsed {
            Ok(config) => config,
            Err(e) => {
                if !error_json.is_null() {
                    let message = hand_out(error_json_string(&e));
                    ptr::write(error_json, message);
                }
                return ptr::null_mut();
            }
        };

        let ctx = Arc::new(ImportContext::new());
        let hooks: Option<Arc<dyn ImportHooks>> =
            progress_cb.map(|cb| Arc::new(CbHooks { cb, user_data }) as Arc<dyn ImportHooks>);
        if let Some(hooks) = &hooks {
            ctx.set_hooks(Arc::clone(hooks));
        }

        let thread_ctx = Arc::clone(&ctx);
        let thread = std::thread::spawn(move || {
            catch_unwind(AssertUnwindSafe(|| run_with_ctx(&config, thread_ctx)))
                .unwrap_or_else(|_| error_json_string("import thread panicked"))
        });

        let job = Box::new(JasperImportJob {
            ctx,
            state: Mutex::new(JobState {
                thread: Some(thread),
                finished: false,
            }),
        });
        Box::into_raw(job)
    }))
    .unwrap_or_else(|_| {
        if !error_json.is_null() {
            ptr::write(
                error_json,
                hand_out(error_json_string(
                    "internal panic in jasper_import_run_async",
                )),
            );
        }
        ptr::null_mut()
    })
}

/// Shared run body for both entry points; keeps the ctx the caller owns and
/// enforces the same host protections as the desktop bridge.
fn run_with_ctx(config: &RunConfig, ctx: Arc<ImportContext>) -> String {
    let started = SystemTime::now();
    let result = (|| -> Result<(), String> {
        let format = FormatId::all()
            .iter()
            .find(|id| id.id() == config.format)
            .ok_or_else(|| format!("unknown format id {:?}", config.format))?
            .to_owned();
        let vault_path = Path::new(&config.vault_path);
        for src in &config.source_paths {
            validate_import_source(vault_path, Path::new(src)).map_err(|e| e.to_string())?;
        }
        let spec = spec_for(format);
        if let Some(serde_json::Value::Object(map)) =
            config.options.format_options.get(spec.options_key)
        {
            if !map.values().any(|v| v.is_object()) {
                validate_format_options(format, map)?;
            }
        }
        let source = SourceRoot::from_disk_paths(&config.source_paths)
            .map_err(|e| format!("could not read sources: {e}"))?;
        let vault = jasper_import::FsVaultWriter::new(&config.vault_path);
        importer_for(format)
            .import(&ctx, &source, &config.options, &vault)
            .map_err(|e| e.to_string())
    })();

    let stats = ctx.stats();
    serde_json::json!({
        "ok": result.is_ok(),
        "error": result.as_ref().err(),
        "durationMs": started.elapsed().map(|d| d.as_millis() as u64).unwrap_or(0),
        "stats": stats,
        "log": ctx.log().iter().map(log_entry_json).collect::<Vec<_>>(),
        "logTruncated": ctx.log_truncated(),
    })
    .to_string()
}

/// Ask a running job to stop at its next checkpoint.
///
/// # Safety
/// `job` must be a handle from [`jasper_import_run_async`], not yet freed.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_cancel(job: *mut JasperImportJob) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !job.is_null() {
            (*job).ctx.cancel();
        }
    }));
}

/// Wait for a job to finish, returning the run-result JSON. The job stays
/// valid (its context still queryable) until [`jasper_import_job_free`].
///
/// # Safety
/// `job` must be a handle from [`jasper_import_run_async`], not yet freed.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_wait(job: *mut JasperImportJob) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        if job.is_null() {
            return hand_out(error_json_string("null job"));
        }
        let job_ref = &*job;
        let thread = job_ref
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .thread
            .take();
        if let Some(thread) = thread {
            let result = thread
                .join()
                .unwrap_or_else(|_| error_json_string("import thread panicked"));
            job_ref
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finished = true;
            hand_out(result)
        } else {
            hand_out(error_json_string("job already waited"))
        }
    }))
    .unwrap_or_else(|_| hand_out(error_json_string("internal panic in jasper_import_wait")))
}

/// Whether a job has finished (non-blocking).
///
/// # Safety
/// `job` must be a handle from [`jasper_import_run_async`], not yet freed.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_job_is_finished(job: *mut JasperImportJob) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        if job.is_null() {
            return false;
        }
        let state = (*job).state.lock().unwrap_or_else(|e| e.into_inner());
        // No handle and not `finished` means another thread is inside
        // `jasper_import_wait`: it took the handle and the job still runs.
        state.finished || state.thread.as_ref().is_some_and(|t| t.is_finished())
    }))
    .unwrap_or(false)
}

/// Free a job handle. Wait first ([`jasper_import_wait`]); freeing a
/// running job detaches the thread (it keeps running to completion).
///
/// # Safety
/// `job` must be a handle from [`jasper_import_run_async`], freed once.
#[no_mangle]
pub unsafe extern "C" fn jasper_import_job_free(job: *mut JasperImportJob) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !job.is_null() {
            drop(Box::from_raw(job));
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::sync::Mutex;

    #[test]
    fn version_and_formats_json() {
        let v = unsafe { CStr::from_ptr(jasper_import_version()) };
        assert!(v.to_str().unwrap().contains('.'));

        let formats = unsafe { CStr::from_ptr(jasper_import_formats()).to_str().unwrap() };
        let parsed: serde_json::Value = serde_json::from_str(formats).unwrap();
        let list = parsed.as_array().unwrap();
        assert_eq!(list.len(), 18);
        assert!(list.iter().any(|f| f["id"] == "csv"));
    }

    #[test]
    fn detect_unknown_returns_null_format() {
        let dir = std::env::temp_dir().join("jasper-ffi-detect-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mystery.bin");
        std::fs::write(&file, b"\x00\x01").unwrap();
        let paths = CString::new(serde_json::json!([file.to_string_lossy()]).to_string()).unwrap();
        let out = unsafe {
            CStr::from_ptr(jasper_import_detect(paths.as_ptr()))
                .to_str()
                .unwrap()
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(out).unwrap()["format"],
            serde_json::Value::Null
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn run_csv_end_to_end_through_ffi() {
        let source_dir = std::env::temp_dir().join("jasper-ffi-csv-src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(source_dir.join("rows.csv"), "Title,Content\nHello,World\n").unwrap();
        std::fs::write(source_dir.join("empty.csv"), "").unwrap();
        let vault = std::env::temp_dir().join("jasper-ffi-csv-vault");
        std::fs::remove_dir_all(&vault).ok();

        let config = serde_json::json!({
            "format": "csv",
            "sourcePaths": [
                source_dir.join("rows.csv").to_string_lossy(),
                source_dir.join("empty.csv").to_string_lossy(),
            ],
            "vaultPath": vault.to_string_lossy(),
            "options": { "outputFolder": "CSV import" }
        });
        let config_c = CString::new(config.to_string()).unwrap();
        let out = unsafe {
            CStr::from_ptr(jasper_import_run(config_c.as_ptr()))
                .to_str()
                .unwrap()
        };
        let parsed: serde_json::Value = serde_json::from_str(out).unwrap();
        assert_eq!(parsed["ok"], serde_json::Value::Bool(true), "{out}");
        assert_eq!(parsed["stats"]["notes"], 1);
        // A run without a callback finds here what was left out.
        assert_eq!(parsed["stats"]["skipped"], 1, "{out}");
        let log = parsed["log"].as_array().expect("a log array");
        let skipped: Vec<_> = log
            .iter()
            .filter(|entry| entry["outcome"] == "skipped")
            .collect();
        assert_eq!(skipped.len(), 1, "{out}");
        assert!(
            skipped[0]["name"].as_str().unwrap().contains("empty.csv"),
            "{out}"
        );
        assert_eq!(parsed["logTruncated"], false);
        let note = std::fs::read_to_string(vault.join("CSV import/Hello.md")).unwrap();
        assert!(note.contains("World"));

        std::fs::remove_dir_all(&source_dir).ok();
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn async_run_with_callback_and_cancel() {
        static STATUSES: Mutex<u32> = Mutex::new(0);
        static PROGRESS: Mutex<u32> = Mutex::new(0);
        extern "C" fn cb(kind: u32, _a: u64, _b: u64, _msg: *const c_char, _ud: *mut c_void) {
            match kind {
                0 => *STATUSES.lock().unwrap() += 1,
                1 => *PROGRESS.lock().unwrap() += 1,
                _ => {}
            }
        }

        let source_dir = std::env::temp_dir().join("jasper-ffi-async-src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("rows.csv"),
            "Title,Content\nOne,1\nTwo,2\nThree,3\n",
        )
        .unwrap();
        let vault = std::env::temp_dir().join("jasper-ffi-async-vault");
        std::fs::remove_dir_all(&vault).ok();

        let config = serde_json::json!({
            "format": "csv",
            "sourcePaths": [source_dir.join("rows.csv").to_string_lossy()],
            "vaultPath": vault.to_string_lossy()
        });
        let config_c = CString::new(config.to_string()).unwrap();
        let mut err: *mut c_char = ptr::null_mut();
        let job = unsafe {
            jasper_import_run_async(config_c.as_ptr(), Some(cb), ptr::null_mut(), &mut err)
        };
        assert!(!job.is_null());

        let out = unsafe { CStr::from_ptr(jasper_import_wait(job)).to_str().unwrap() };
        assert!(unsafe { jasper_import_job_is_finished(job) });
        let parsed: serde_json::Value = serde_json::from_str(out).unwrap();
        assert_eq!(parsed["ok"], serde_json::Value::Bool(true), "{out}");
        assert_eq!(parsed["stats"]["notes"], 3);
        assert!(*PROGRESS.lock().unwrap() > 0);

        unsafe {
            jasper_import_job_free(job);
            if !err.is_null() {
                jasper_import_string_free(err);
            }
        }
        std::fs::remove_dir_all(&source_dir).ok();
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn a_job_being_waited_on_is_not_finished_until_it_ends() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        // Holds the import inside its first callback, so the job is certain
        // to be running while another thread waits on it.
        static RELEASE: AtomicBool = AtomicBool::new(false);
        extern "C" fn hold(_k: u32, _a: u64, _b: u64, _msg: *const c_char, _ud: *mut c_void) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !RELEASE.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        let dir = std::env::temp_dir().join(format!("jasper-ffi-wait-{}", std::process::id()));
        let source = dir.join("src");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("rows.csv"), "Title,Content\nOne,1\n").unwrap();
        let config = serde_json::json!({
            "format": "csv",
            "sourcePaths": [source.join("rows.csv").to_string_lossy()],
            "vaultPath": dir.join("vault").to_string_lossy()
        });
        let config_c = CString::new(config.to_string()).unwrap();
        let job = unsafe {
            jasper_import_run_async(
                config_c.as_ptr(),
                Some(hold),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        assert!(!job.is_null());

        let handle = job as usize;
        let waiter = std::thread::spawn(move || unsafe {
            let out = jasper_import_wait(handle as *mut JasperImportJob);
            let ok = CStr::from_ptr(out)
                .to_str()
                .unwrap()
                .contains("\"ok\":true");
            jasper_import_string_free(out);
            ok
        });
        // `wait` has taken the thread handle and is blocked in the join.
        let state = unsafe { &(*job).state };
        while state.lock().unwrap().thread.is_some() {
            std::thread::sleep(Duration::from_millis(2));
        }
        let finished_early = unsafe { jasper_import_job_is_finished(job) };
        RELEASE.store(true, Ordering::SeqCst);
        assert!(waiter.join().unwrap());
        let finished_after = unsafe { jasper_import_job_is_finished(job) };
        unsafe { jasper_import_job_free(job) };
        std::fs::remove_dir_all(&dir).ok();
        assert!(!finished_early, "the import was still running");
        assert!(finished_after);
    }

    #[test]
    fn malformed_config_reports_error() {
        let bad = CString::new("{not json").unwrap();
        let mut err: *mut c_char = ptr::null_mut();
        let job = unsafe { jasper_import_run_async(bad.as_ptr(), None, ptr::null_mut(), &mut err) };
        assert!(job.is_null());
        assert!(!err.is_null());
        let message = unsafe { CStr::from_ptr(err).to_str().unwrap() };
        assert!(message.contains("invalid run config"));
        unsafe { jasper_import_string_free(err) };
    }

    #[test]
    fn unknown_format_reports_error() {
        let config = CString::new(
            serde_json::json!({
                "format": "nope",
                "sourcePaths": [],
                "vaultPath": "/tmp/jasper-ffi-nowhere"
            })
            .to_string(),
        )
        .unwrap();
        let out = unsafe {
            CStr::from_ptr(jasper_import_run(config.as_ptr()))
                .to_str()
                .unwrap()
        };
        let parsed: serde_json::Value = serde_json::from_str(out).unwrap();
        assert_eq!(parsed["ok"], serde_json::Value::Bool(false));
        assert!(parsed["error"].as_str().unwrap().contains("unknown format"));
    }

    #[test]
    fn http_transport_bridge_roundtrip() {
        unsafe extern "C" fn mock_http(
            method: *const c_char,
            url: *const c_char,
            _headers_json: *const c_char,
            _body_ptr: *const u8,
            _body_len: usize,
            _user_data: *mut c_void,
        ) -> *mut c_char {
            let m = CStr::from_ptr(method).to_str().unwrap();
            let u = CStr::from_ptr(url).to_str().unwrap();
            let payload = serde_json::json!({
                "status": 200,
                "headers": [["Content-Type", "application/json"]],
                "bodyBase64": base64::engine::general_purpose::STANDARD.encode(
                    format!("{{\"method\":\"{m}\",\"url\":\"{u}\"}}")
                ),
            });
            CString::new(payload.to_string()).unwrap().into_raw()
        }
        unsafe extern "C" fn mock_free(ptr: *mut c_char) {
            if !ptr.is_null() {
                drop(CString::from_raw(ptr));
            }
        }

        unsafe {
            jasper_import_set_http_transport(Some(mock_http), Some(mock_free), ptr::null_mut())
        };
        let transport = jasper_import::default_http_transport().expect("transport installed");
        let resp = transport
            .request(HttpRequest::get("https://api.example.test/v1/pages"))
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.json().unwrap()["method"], "GET");
        unsafe { jasper_import_set_http_transport(None, None, ptr::null_mut()) };
        assert!(jasper_import::default_http_transport().is_none());
    }
}
