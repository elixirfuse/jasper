/*
 * jasper-import-ffi — C ABI for the jasper import engine.
 *
 * Hand-written header for Swift and Android (JNI) hosts. All returned
 * strings are heap-allocated by the library and must be released with
 * jasper_import_string_free. Job handles come from
 * jasper_import_run_async and are released with jasper_import_job_free
 * (wait first).
 */
#ifndef JASPER_IMPORT_FFI_H
#define JASPER_IMPORT_FFI_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Progress callback kinds. */
#define JASPER_CB_STATUS 0
#define JASPER_CB_PROGRESS 1
#define JASPER_CB_LOG 2

/* Opaque job handle from jasper_import_run_async. */
typedef struct JasperImportJob JasperImportJob;

/*
 * Progress callback. kind: 0 = status message, 1 = progress (a=current,
 * b=total), 2 = log entry (message = JSON ImportLogEntry). `message` is
 * only valid for the duration of the call; copy if retained. May be NULL
 * when starting a run (then the result JSON carries the log summary).
 */
typedef void (*jasper_import_progress_cb)(uint32_t kind,
                                         uint64_t a,
                                         uint64_t b,
                                         const char *message,
                                         void *user_data);

/* Engine version (semver string). */
const char *jasper_import_version(void);

/* Supported formats: JSON array
 * [{"id","label","extensions":[...],"defaultFolder","description"}]. */
const char *jasper_import_formats(void);

/*
 * Optional host HTTP transport callback for network-backed importers
 * (notion-api, airtable-api, onenote). Must return a NUL-terminated UTF-8
 * JSON string: {"status":200,"headers":[["k","v"]],"bodyBase64":"...","error":null}
 * (or "body" string). If free_cb is non-NULL, it is called to release the
 * returned pointer.
 */
typedef char *(*jasper_import_http_cb)(const char *method,
                                       const char *url,
                                       const char *headers_json,
                                       const uint8_t *body_ptr,
                                       uintptr_t body_len,
                                       void *user_data);
typedef void (*jasper_import_free_fn)(char *ptr);

/* Register (or pass NULL cb to clear) the host HTTP transport. */
void jasper_import_set_http_transport(jasper_import_http_cb cb,
                                      jasper_import_free_fn free_cb,
                                      void *user_data);

/* Explicit (ptr, len) host HTTP transport callback (preferred over C-string). */
typedef uint8_t *(*jasper_import_http_buf_cb)(const char *method,
                                              const char *url,
                                              const char *headers_json,
                                              const uint8_t *body_ptr,
                                              uintptr_t body_len,
                                              uintptr_t *out_len,
                                              void *user_data);
typedef void (*jasper_import_buf_free_fn)(uint8_t *ptr, uintptr_t len);

/* Register (or pass NULL cb to clear) the explicit-length host HTTP transport. */
void jasper_import_set_http_transport_buf(jasper_import_http_buf_cb cb,
                                          jasper_import_buf_free_fn free_cb,
                                          void *user_data);

/*
 * Best-effort format detection for picked paths.
 * paths_json: UTF-8 JSON array of path strings, NUL-terminated.
 * Returns {"format": "<id>" | null}; free with jasper_import_string_free.
 */
const char *jasper_import_detect(const char *paths_json);

/*
 * Run configuration (UTF-8 JSON, NUL-terminated):
 * {
 *   "format": "<id>",              // from jasper_import_formats
 *   "sourcePaths": ["/path", ...], // picked files/folders on disk
 *   "vaultPath": "/vault/root",    // destination vault directory
 *   "options": { ... }             // ImportOptions JSON (all optional)
 * }
 * ImportOptions keys: outputFolder (string), duplicates
 * ("create-copy"|"skip"|"update"), noteTemplate, titleTemplate,
 * attachmentsSubfolder, formatOptions (object keyed by format id).
 */

/* Run an import to completion (blocking). Returns run-result JSON:
 * {"ok": bool, "error": string|null, "durationMs": n, "stats":
 * {"notes","attachments","checkpoints","progressCurrent","progressTotal",
 *  "cancelled","skipped","failed"}, "log": [{"outcome","name","reason",
 *  "code"}], "logTruncated": bool}. Free with jasper_import_string_free. */
const char *jasper_import_run(const char *config_json);

/*
 * Start an import on a background thread. Returns an opaque job handle,
 * or NULL when config_json is malformed (then *error_json holds the
 * error JSON; free it with jasper_import_string_free). user_data is
 * passed back to progress_cb on the worker thread — keep it alive until
 * the job finishes.
 */
JasperImportJob *jasper_import_run_async(const char *config_json,
                                         jasper_import_progress_cb progress_cb,
                                         void *user_data,
                                         char **error_json);

/* Ask a running job to stop at its next checkpoint. */
void jasper_import_cancel(JasperImportJob *job);

/* Wait for a job to finish; returns the run-result JSON (free with
 * jasper_import_string_free). Call once per job. */
const char *jasper_import_wait(JasperImportJob *job);

/* Non-blocking: true when the job's worker thread has finished. */
bool jasper_import_job_is_finished(JasperImportJob *job);

/* Free a job handle (wait first; freeing a running job detaches it). */
void jasper_import_job_free(JasperImportJob *job);

/* Free any string returned by this library. */
void jasper_import_string_free(char *s);

#ifdef __cplusplus
}
#endif

#endif /* JASPER_IMPORT_FFI_H */
