//! Navigation, egress and web-permission policy for the webviews.
//!
//! Tauri v2's `plugin::Builder::on_navigation` hook fires for *every* webview
//! — including the config-declared `main` window — and returning `false`
//! cancels the navigation. We funnel every attempted URL through a single pure
//! classifier ([`classify`]) so the policy can be unit-tested independently of
//! the Tauri runtime, then attach the side effects (hand-to-OS-browser, scheme
//! confirm dialog) in the plugin's handler.
//!
//! ## Why a plugin, not a per-window builder hook
//! `WebviewWindowBuilder::on_navigation` is builder-only; the runtime
//! `Webview`/`WebviewWindow` types have no setter for it. A plugin is the only
//! way to attach app-wide navigation policy to the config-declared window
//! without moving it into a programmatic builder. (UA scrubbing, which *is*
//! builder-only, is therefore deferred — see TODO.md §5.)
//!
//! ## Threat model (CVE-2023-2110 / deep-link hardening)
//! In-app navigation to remote resources is denied outright: a `http(s)` link
//! never loads inside the webview, it is handed to the OS default browser via
//! `tauri-plugin-opener`. Script/file schemes (`javascript:`, `file:`) that
//! could carry XSS or path-traversal payloads are hard-denied. Non-standard
//! schemes (`slack://`, custom handlers) get a blocking confirm dialog before
//! escalation, with a per-scheme "remember" allowlist
//! ([`crate::config::GlobalConfig::open_schemes`]).

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Emitter, Manager, Url, Webview, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

use crate::AppState;

/// Hosts treated as in-app (local) origins. Navigation to these is always
/// allowed because it never leaves the application.
const LOCAL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "0.0.0.0", "[::1]"];

/// The decision returned by [`classify`] for one attempted navigation URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavDecision {
    /// Stay in-app: the URL is a local/own-scheme origin (tauri://, dev
    /// localhost, `jasper-vault://`, `about:blank`). Navigation is allowed.
    Allow,
    /// A web/mail/phone URL (`http`, `https`, `mailto`, `tel`, `sms`). Deny
    /// in-app navigation and hand it to the OS default browser via the opener
    /// plugin.
    OpenExternal,
    /// A non-standard scheme (`slack://`, `obsidian://`, …). Deny in-app
    /// navigation and surface a confirm dialog; carries the lowercased scheme
    /// (without `:`) so the handler can check/extend the remember-allowlist.
    ConfirmScheme(String),
    /// A dangerous scheme (`javascript:`, `vbscript:`, `file:`, `data:`).
    /// Hard-deny, no escalation. Defense-in-depth on top of the CSP.
    Deny,
}

// Schemes that must never execute as a top-level navigation, regardless of
// CSP, and the ones handed to the OS; both lists live in `jasper_core` so note
// links and navigation agree. `javascript:`/`vbscript:` are XSS vectors;
// `file:` is the CVE-2023-2110 path-traversal vector (all legitimate file
// access goes through the token-gated, contained `jasper-vault://` scheme
// instead); `data:` top-level navigation can carry HTML/JS (`data:` images
// are still allowed by the CSP `img-src data:` directive, which does not route
// through this navigation handler).
use jasper_core::nav_policy::{DENIED_SCHEMES, EXTERNAL_SCHEMES};

/// Whether `path` is the app's entry document on its own origin. Jasper is a
/// single `index.html` SPA: it only ever navigates to itself (initial load,
/// reload, `#fragment` links). Any other path under the app origin is a
/// *rendered relative link* that fell through to default navigation — `[[Note]]`
/// emits `<a href="Note.md">` — and would replace the running app with a 404
/// page. A foreign host on the `tauri` scheme (`tauri://evil.example/…`) is
/// never the app either.
fn is_app_entry_path(path: &str) -> bool {
    // `tauri` is not a special scheme, so a bare `tauri://localhost` keeps an
    // EMPTY path where an `http(s)` URL would normalise to `/`.
    path.is_empty() || path == "/" || path == "/index.html"
}

/// Classify an attempted navigation URL into a [`NavDecision`].
///
/// Pure & allocation-light so it can be exhaustively unit-tested without a
/// Tauri runtime. The plugin handler ([`handle_navigation`]) attaches the
/// real side effects (opener/dialog) based on this verdict.
#[doc(hidden)]
pub fn classify(url: &Url) -> NavDecision {
    // Backport shared obfuscation/BiDi-override guard from jasper-core.
    if jasper_core::nav_policy::contains_obfuscated_uri_chars(url.as_str()) {
        return NavDecision::Deny;
    }

    let scheme = url.scheme();

    // Hard-deny dangerous script/file schemes first (defense-in-depth).
    if DENIED_SCHEMES.contains(&scheme) {
        return NavDecision::Deny;
    }

    // Own / in-app schemes: never leave the webview.
    if scheme == "tauri" {
        // The app origin on macOS / Linux. Allow only the entry document — see
        // [`is_app_entry_path`]. Denied, never OpenExternal: the OS browser must
        // not be handed the app origin.
        let is_app = url.host_str() == Some("localhost") && is_app_entry_path(url.path());
        return if is_app {
            NavDecision::Allow
        } else {
            NavDecision::Deny
        };
    }
    // Plugin code: loaded by a <script> tag only, never a page.
    if scheme == crate::PLUGIN_SCHEME || is_plugin_script_host(url.host_str().unwrap_or("")) {
        return NavDecision::Deny;
    }
    if scheme == "jasper-vault"
        || scheme == "about"
        || scheme == "chrome"
        || scheme == "edge"
        || scheme == "ms-appx-web"
    {
        return NavDecision::Allow;
    }

    // Tauri's local app origin (`https://tauri.localhost` on Windows,
    // `tauri://localhost` elsewhere) plus dev servers.
    let host = url.host_str().unwrap_or("");
    // Loopback hosts are in-app ONLY in debug builds (dev servers). In release a
    // note link to http://127.0.0.1:PORT must go to the OS browser, never load
    // a local service inside the privileged webview.
    let loopback_ok = cfg!(debug_assertions) && LOCAL_HOSTS.contains(&host);
    if (scheme == "https" || scheme == "http") && host == "tauri.localhost" {
        // Windows form of the app origin: same entry-document-only rule.
        return if is_app_entry_path(url.path()) {
            NavDecision::Allow
        } else {
            NavDecision::Deny
        };
    }
    if (scheme == "https" || scheme == "http") && loopback_ok {
        return NavDecision::Allow;
    }

    // Windows form of a vault media URL. It carries the session token, so it is
    // never handed to the OS browser, which would send it to whatever listens
    // on this machine's port 80.
    if is_vault_media_host(host) {
        return NavDecision::Deny;
    }

    // Web/comms URLs: route to the OS browser, never load in-app.
    if EXTERNAL_SCHEMES.contains(&scheme) {
        return NavDecision::OpenExternal;
    }

    if is_drive_letter_scheme(scheme) {
        return NavDecision::Deny;
    }
    // Any other scheme: ask before escalating to the OS.
    NavDecision::ConfirmScheme(scheme.to_ascii_lowercase())
}

/// Navigation classifier scoped by webview label.
///
/// Child webviews (`wv-*`) created by Web Viewer are untrusted web sandboxes:
/// - Allow `http://`, `https://`, and `about:blank`.
/// - Hard-deny `javascript:`, `vbscript:`, `file:`, `data:`, BiDi obfuscation,
///   and ALL app-internal origins (`tauri://`, `jasper-vault://`, `chrome://`,
///   `edge://`, `ms-appx-web://`, `tauri.localhost`).
/// - Hand `mailto:`/`tel:`/`sms:` to OS opener; confirm unknown schemes.
///
/// Only `/trust-prompt.html` on the app origin is allowed inside an isolated
/// Rust-owned plugin trust prompt window (`plugin-trust-*`). Everything else
/// — including `/index.html`, `about:blank`, external URLs, and scripts — is
/// hard-denied.
fn classify_trust_prompt(url: &Url) -> NavDecision {
    if jasper_core::nav_policy::contains_obfuscated_uri_chars(url.as_str()) {
        return NavDecision::Deny;
    }
    let scheme = url.scheme();
    if DENIED_SCHEMES.contains(&scheme) || url.path() != "/trust-prompt.html" {
        return NavDecision::Deny;
    }
    let host = url.host_str().unwrap_or("");
    let is_app_origin = (scheme == "tauri" && host == "localhost")
        || ((scheme == "https" || scheme == "http") && host == "tauri.localhost")
        || (cfg!(debug_assertions)
            && (scheme == "https" || scheme == "http")
            && LOCAL_HOSTS.contains(&host));
    if is_app_origin {
        NavDecision::Allow
    } else {
        NavDecision::Deny
    }
}

/// Host of `http://jasper-vault.localhost/<token>/...`, the form vault media
/// URLs take on Windows (`protocol::resource_prefix`).
pub(crate) fn is_vault_media_host(host: &str) -> bool {
    host.trim_end_matches('.') == "jasper-vault.localhost"
}

/// Windows form of the scheme plugin code is loaded from.
fn is_plugin_script_host(host: &str) -> bool {
    host.trim_end_matches('.') == "jasper-plugin.localhost"
}

pub fn classify_for_webview(label: &str, url: &Url) -> NavDecision {
    if label.starts_with("plugin-trust-") {
        return classify_trust_prompt(url);
    }
    if !label.starts_with("wv-") {
        return classify(url);
    }
    if jasper_core::nav_policy::contains_obfuscated_uri_chars(url.as_str()) {
        return NavDecision::Deny;
    }
    let scheme = url.scheme();
    if DENIED_SCHEMES.contains(&scheme) {
        return NavDecision::Deny;
    }
    let host = url.host_str().unwrap_or("");
    if matches!(
        scheme,
        "jasper-vault" | "jasper-plugin" | "tauri" | "chrome" | "edge" | "ms-appx-web"
    ) || host == "tauri.localhost"
        || is_vault_media_host(host)
        || is_plugin_script_host(host)
    {
        return NavDecision::Deny;
    }
    if scheme == "about" {
        return if url.as_str() == "about:blank" {
            NavDecision::Allow
        } else {
            NavDecision::Deny
        };
    }
    if matches!(scheme, "http" | "https") {
        return NavDecision::Allow;
    }
    if matches!(scheme, "mailto" | "tel" | "sms") {
        return NavDecision::OpenExternal;
    }
    if is_drive_letter_scheme(scheme) {
        return NavDecision::Deny;
    }
    NavDecision::ConfirmScheme(scheme.to_ascii_lowercase())
}

/// Whether a scheme the user approved before opens without asking again in
/// the webview `label`. Not in a Web Viewer child (`wv-*`): that is a remote
/// page, and one OK given to a link in a note must not let every web page
/// launch the same OS handler silently. Approvals given there are not
/// remembered either.
fn remembered_scheme_applies(label: &str) -> bool {
    !label.starts_with("wv-") && !label.starts_with("plugin-trust-")
}

/// `c:/Windows/System32/calc.exe` parses with scheme `c`: a drive path, not a
/// scheme. Handed to the OS opener it is a local file, which ShellExecute
/// runs on Windows. `jasper_core`'s `classify_uri` rejects these too.
fn is_drive_letter_scheme(scheme: &str) -> bool {
    scheme.len() == 1
}

/// Plugin handler: map a [`NavDecision`] to navigation permission + side
/// effects. Returns `true` only for [`NavDecision::Allow`]; every other branch
/// cancels the in-app navigation and dispatches its side effect (opener or
/// confirm dialog).
///
/// Kept thin — all policy lives in [`classify`] / [`classify_for_webview`].
fn handle_navigation(webview: &Webview<Wry>, url: &Url) -> bool {
    let label = webview.label();
    match classify_for_webview(label, url) {
        NavDecision::Allow => {
            if label.starts_with("wv-") && matches!(url.scheme(), "http" | "https") {
                let _ = webview.window().emit(
                    "webviewer://navigated",
                    serde_json::json!({
                        "label": label,
                        "url": url.as_str(),
                    }),
                );
            }
            true
        }
        NavDecision::OpenExternal => {
            open_external_best_effort(webview, url);
            false
        }
        NavDecision::ConfirmScheme(scheme) => {
            // Fast path: scheme already approved → hand off immediately.
            // Otherwise DENY the in-app navigation now and ask asynchronously —
            // `on_navigation` runs on the webview/main thread, where a blocking
            // dialog can deadlock or panic on some platforms. The confirm/open
            // happens in the dialog callback instead (EH review #9).
            if remembered_scheme_applies(label) && scheme_remembered(webview, &scheme) {
                open_external_best_effort(webview, url);
            } else {
                prompt_scheme_async(webview, &scheme, url);
            }
            false
        }
        NavDecision::Deny => false,
    }
}

/// Return `true` if `url` is an `http`/`https` URL that `classify` permits
/// opening in the OS browser.
pub fn can_open_external_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && classify(url) == NavDecision::OpenExternal
}

/// Open an `http`/`https` URL in the OS default browser only after checking
/// [`classify`].
pub fn open_external_http_url(app: &tauri::AppHandle, url: &Url) -> Result<(), String> {
    if !can_open_external_http(url) {
        return Err("navigation policy denied external open".into());
    }
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Best-effort hand-off to the OS default browser. Logs on failure; never
/// panics (the navigation was already cancelled by the caller returning
/// `false`).
fn open_external_best_effort(webview: &Webview<Wry>, url: &Url) {
    let app = webview.app_handle();
    if let Err(e) = app.opener().open_url(url.as_str(), None::<&str>) {
        eprintln!("[nav_policy] opener failed for {url}: {e:?}");
    }
}

/// Fast path: was this scheme previously approved ("always open")?
fn scheme_remembered(webview: &Webview<Wry>, scheme: &str) -> bool {
    webview
        .state::<AppState>()
        .config
        .lock()
        .map(|g| g.open_schemes.contains(scheme))
        .unwrap_or(false)
}

/// Non-blocking confirm dialog for a non-standard scheme. Shown from the
/// navigation handler AFTER the navigation has already been cancelled, so it
/// must not block the webview/main thread. On "OK" the scheme is remembered
/// (best-effort) and the URL is handed to the OS browser — both inside the
/// callback, off the navigation path (EH review #9).
fn prompt_scheme_async(webview: &Webview<Wry>, scheme: &str, url: &Url) {
    // Clone owned copies into the 'static callback (Webview/Url/String are all
    // Send + 'static; Webview is a cheap Arc handle).
    let webview = webview.clone();
    let scheme = scheme.to_string();
    let url = url.clone();
    webview
        .app_handle()
        .dialog()
        .message(format!(
            "This link ({scheme}://) will open in another application.\n\n{url}\n\n\
             Only proceed if you trust the source."
        ))
        .title("Open external link?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancel)
        .show(move |confirmed| {
            if confirmed {
                if remembered_scheme_applies(webview.label()) {
                    remember_scheme_best_effort(&webview, &scheme);
                }
                open_external_best_effort(&webview, &url);
            }
        });
}

/// Persist a newly-approved scheme into the global config's `open_schemes`.
/// Mutates the in-memory [`AppState`] config under its lock (the single source
/// of truth), then persists it — avoiding the load→modify→save race with other
/// config writers (#34).
fn remember_scheme_best_effort(webview: &Webview<Wry>, scheme: &str) {
    let app = webview.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // Mutate the in-memory config under its lock (single source of truth),
    // release it, then persist: this runs on a dialog callback thread, so
    // the save must be ordered against saves from other threads.
    {
        let mut g = match state.config.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if !g.open_schemes.insert(scheme.to_string()) {
            return; // already remembered
        }
    }
    if let Err(e) = crate::config::persist(app, &state.config) {
        eprintln!("[nav_policy] failed to persist open_schemes: {e:?}");
    }
}

// ── Web permission policy ───────────────────────────────────────────────
//
// Tauri's app-level `Builder::on_permission_request` runs for EVERY webview,
// including the config-declared `main` window (the per-webview builder hook is
// builder-only, like `on_navigation`). Without a handler, web content's
// permission requests fall through to the platform default — and wry's macOS
// `requestMediaCapturePermission` delegate GRANTS camera and microphone access
// to any script in the webview with no prompt (wry 0.58.2,
// `wkwebview/class/wry_web_view_ui_delegate.rs`: `WKPermissionDecision::Grant`
// when no handler is set). That is the mechanism of Obsidian's CVE-2023-33244 /
// CVE-2023-27035: an embedded page reaching microphone, camera and notification
// APIs it was never meant to have. Jasper has no remote frames today and
// vault-served documents are `CSP: sandbox`ed, so nothing untrusted can
// currently reach these APIs — this denies them so a future embedded-web
// feature or an XSS cannot either. A feature that genuinely needs one (e.g. an
// audio recorder) must allow it HERE, explicitly.

/// Web permissions Jasper always denies, in every webview. Everything not
/// listed keeps the platform default (`PermissionResponse::Default`), so
/// clipboard, downloads and autoplay behave exactly as before.
pub fn permission_response(
    kind: tauri::webview::PermissionKind,
) -> tauri::webview::PermissionResponse {
    use tauri::webview::{PermissionKind, PermissionResponse};
    match kind {
        PermissionKind::Camera
        | PermissionKind::Microphone
        | PermissionKind::DisplayCapture
        | PermissionKind::Geolocation
        | PermissionKind::Notifications
        | PermissionKind::Sensors => PermissionResponse::Deny,
        _ => PermissionResponse::Default,
    }
}

/// Build the navigation-policy plugin. Register after `.manage(AppState)` so
/// the handler can read the scheme allowlist out of state.
pub fn init() -> TauriPlugin<Wry> {
    Builder::<Wry>::new("jasper-nav-policy")
        .on_navigation(handle_navigation)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::webview::PermissionResponse;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    // ── Allow: own / local schemes ──
    #[test]
    fn allow_jasper_vault_scheme() {
        assert_eq!(
            classify(&u("jasper-vault://abc123/note.md")),
            NavDecision::Allow
        );
    }

    #[test]
    fn plugin_code_is_never_a_page_in_any_webview() {
        for url in [
            "jasper-plugin://localhost/ticket",
            "http://jasper-plugin.localhost/ticket",
            "http://jasper-plugin.localhost./ticket",
        ] {
            for label in ["main", "vault-1", "floating-1", "wv-1", "plugin-trust-1"] {
                assert_eq!(
                    classify_for_webview(label, &u(url)),
                    NavDecision::Deny,
                    "{label} {url}"
                );
            }
        }
    }

    #[test]
    fn allow_about_blank() {
        assert_eq!(classify(&u("about:blank")), NavDecision::Allow);
    }

    #[test]
    fn allow_tauri_scheme() {
        assert_eq!(classify(&u("tauri://localhost")), NavDecision::Allow);
    }

    #[test]
    fn allow_tauri_localhost_https() {
        assert_eq!(
            classify(&u("https://tauri.localhost/index.html")),
            NavDecision::Allow
        );
    }

    // ── App origin: entry document only ──
    #[test]
    fn allow_app_entry_document_only() {
        // The SPA only ever navigates to itself: initial load, reload, and
        // `#fragment` links all stay on the entry document.
        assert_eq!(classify(&u("tauri://localhost/")), NavDecision::Allow);
        // Bare origin: `tauri` is not a special scheme, so the path stays
        // EMPTY instead of normalising to `/`. It is still the app.
        assert_eq!(classify(&u("tauri://localhost")), NavDecision::Allow);
        assert_eq!(
            classify(&u("tauri://localhost#settings")),
            NavDecision::Allow
        );
        assert_eq!(
            classify(&u("tauri://localhost/index.html")),
            NavDecision::Allow
        );
        assert_eq!(
            classify(&u("tauri://localhost/index.html#settings")),
            NavDecision::Allow
        );
        // Windows form of the app origin.
        assert_eq!(
            classify(&u("http://tauri.localhost/index.html")),
            NavDecision::Allow
        );
        assert_eq!(classify(&u("https://tauri.localhost/")), NavDecision::Allow);
    }

    #[test]
    fn deny_rendered_relative_link_on_app_origin() {
        // `[[Note]]` renders as `<a href="Note.md">`. A navigation to that
        // relative path would replace the running app with a 404 page, so it is
        // denied — NOT OpenExternal: the OS browser must never be handed the
        // app origin.
        assert_eq!(classify(&u("tauri://localhost/Note.md")), NavDecision::Deny);
        assert_eq!(
            classify(&u("tauri://localhost/folder/Note.md?x=1#h")),
            NavDecision::Deny
        );
        assert_eq!(
            classify(&u("http://tauri.localhost/Note.md")),
            NavDecision::Deny
        );
    }

    #[test]
    fn deny_foreign_host_on_tauri_scheme() {
        // The scheme alone does not make a URL the app: any host other than
        // `localhost` is denied, including lookalike subdomains.
        assert_eq!(
            classify(&u("tauri://evil.example/index.html")),
            NavDecision::Deny
        );
        assert_eq!(classify(&u("tauri://evil.example/")), NavDecision::Deny);
        assert_eq!(
            classify(&u("tauri://localhost.evil.example/")),
            NavDecision::Deny
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn allow_dev_localhost() {
        assert_eq!(classify(&u("http://localhost:1420/")), NavDecision::Allow);
        assert_eq!(classify(&u("http://127.0.0.1:1420/")), NavDecision::Allow);
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_loopback_goes_external() {
        assert_eq!(
            classify(&u("http://127.0.0.1:8080/")),
            NavDecision::OpenExternal
        );
    }

    // ── Deny: dangerous schemes ──
    #[test]
    fn deny_javascript_scheme() {
        assert_eq!(classify(&u("javascript:alert(1)")), NavDecision::Deny);
    }

    #[test]
    fn deny_file_scheme() {
        assert_eq!(classify(&u("file:///etc/passwd")), NavDecision::Deny);
    }

    /// Handing a share URL to the OS makes it connect and offer the user's
    /// credentials (NTLM hash on Windows). `search-ms:` does the same through
    /// Explorer (`crumb=location:\\host\share`). Denied in notes and in Web
    /// Viewer pages, never offered as "open with the system".
    #[test]
    fn deny_network_share_schemes() {
        for raw in [
            "smb://attacker/share",
            "SMB://attacker/share",
            "cifs://attacker/share",
            "afp://attacker/share",
            "nfs://attacker/share",
            "search-ms:query=x&crumb=location:%5C%5Cattacker%5Cshare",
            "search:query=x",
        ] {
            assert_eq!(classify(&u(raw)), NavDecision::Deny, "{raw}");
            assert_eq!(
                classify_for_webview("wv-1", &u(raw)),
                NavDecision::Deny,
                "{raw}"
            );
        }
    }

    #[test]
    fn deny_data_top_level_navigation() {
        assert_eq!(
            classify(&u("data:text/html,<script>alert(1)</script>")),
            NavDecision::Deny
        );
    }

    // ── OpenExternal: web/comms ──
    #[test]
    fn external_http() {
        assert_eq!(
            classify(&u("http://example.com/")),
            NavDecision::OpenExternal
        );
    }

    #[test]
    fn external_https() {
        assert_eq!(
            classify(&u("https://example.com/path?q=1")),
            NavDecision::OpenExternal
        );
    }

    #[test]
    fn external_mailto() {
        assert_eq!(
            classify(&u("mailto:foo@bar.com")),
            NavDecision::OpenExternal
        );
    }

    #[test]
    fn external_tel_sms() {
        assert_eq!(classify(&u("tel:+155512345")), NavDecision::OpenExternal);
        assert_eq!(classify(&u("sms:+155512345")), NavDecision::OpenExternal);
    }

    // ── ConfirmScheme: non-standard ──
    #[test]
    fn confirm_custom_scheme_lowercased() {
        assert_eq!(
            classify(&u("slack://channel/abc")),
            NavDecision::ConfirmScheme("slack".into())
        );
        assert_eq!(
            classify(&u("OBSIDIAN://open?vault=x")),
            NavDecision::ConfirmScheme("obsidian".into())
        );
    }

    /// `c:/...` parses as scheme `c`. Handed to the OS opener it is a local
    /// path, and on Windows ShellExecute runs it. Never a scheme to confirm.
    #[test]
    fn deny_single_letter_schemes_as_drive_paths() {
        for url in [
            "c:/Windows/System32/calc.exe",
            "C:/x.exe",
            "z:\\share\\x.bat",
        ] {
            assert_eq!(classify(&u(url)), NavDecision::Deny, "{url}");
            assert_eq!(
                classify_for_webview("wv-leaf-1", &u(url)),
                NavDecision::Deny,
                "{url}"
            );
        }
    }

    /// A scheme approved once is remembered, but a remote page in a Web Viewer
    /// child must not inherit that approval and launch the handler silently.
    #[test]
    fn remembered_schemes_apply_only_outside_web_viewer_children() {
        assert!(remembered_scheme_applies("main"));
        assert!(remembered_scheme_applies("floating-1"));
        assert!(!remembered_scheme_applies("wv-leaf-1"));
        assert!(!remembered_scheme_applies("plugin-trust-abc"));
    }

    #[test]
    fn trust_prompt_webview_allows_only_trust_prompt_html() {
        for allowed in [
            "tauri://localhost/trust-prompt.html",
            "https://tauri.localhost/trust-prompt.html",
        ] {
            assert_eq!(
                classify_for_webview("plugin-trust-abc123", &u(allowed)),
                NavDecision::Allow,
                "{allowed}"
            );
        }
        for denied in [
            "tauri://localhost/",
            "tauri://localhost/index.html",
            "https://tauri.localhost/index.html",
            "about:blank",
            "https://example.com/trust-prompt.html",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.com/file",
        ] {
            assert_eq!(
                classify_for_webview("plugin-trust-abc123", &u(denied)),
                NavDecision::Deny,
                "{denied}"
            );
        }
    }

    #[test]
    fn confirm_ftp_scheme() {
        assert_eq!(
            classify(&u("ftp://example.com/file")),
            NavDecision::ConfirmScheme("ftp".into())
        );
    }

    #[test]
    fn deny_bidi_and_obfuscated_urls() {
        let bidi_url = Url::parse("https://example.com/\u{202E}txt.exe").unwrap();
        assert_eq!(classify(&bidi_url), NavDecision::Deny);
    }

    #[test]
    fn webviewer_child_allows_web_and_denies_app_internals() {
        let lbl = "wv-leaf-1";
        assert_eq!(
            classify_for_webview(lbl, &u("https://example.com/a")),
            NavDecision::Allow
        );
        assert_eq!(
            classify_for_webview(lbl, &u("http://example.com/a")),
            NavDecision::Allow
        );
        assert_eq!(
            classify_for_webview(lbl, &u("about:blank")),
            NavDecision::Allow
        );
        assert_eq!(
            classify_for_webview(lbl, &u("about:config")),
            NavDecision::Deny
        );
        assert_eq!(
            classify_for_webview(lbl, &u("tauri://localhost")),
            NavDecision::Deny
        );
        assert_eq!(
            classify_for_webview(lbl, &u("https://tauri.localhost/index.html")),
            NavDecision::Deny
        );
        assert_eq!(
            classify_for_webview(lbl, &u("jasper-vault://tok/note.md")),
            NavDecision::Deny
        );
        assert_eq!(
            classify_for_webview(lbl, &u("file:///etc/passwd")),
            NavDecision::Deny
        );
        assert_eq!(
            classify_for_webview(lbl, &u("javascript:alert(1)")),
            NavDecision::Deny
        );
        assert_eq!(
            classify_for_webview(lbl, &u("mailto:a@b.com")),
            NavDecision::OpenExternal
        );
    }

    // ── Web permission policy ──
    #[test]
    fn device_permissions_are_denied() {
        use tauri::webview::PermissionKind as K;
        for kind in [
            K::Camera,
            K::Microphone,
            K::DisplayCapture,
            K::Geolocation,
            K::Notifications,
            K::Sensors,
        ] {
            assert_eq!(
                permission_response(kind),
                PermissionResponse::Deny,
                "{kind}"
            );
        }
    }

    #[test]
    fn other_permissions_keep_the_platform_default() {
        use tauri::webview::PermissionKind as K;
        for kind in [
            K::ClipboardRead,
            K::Midi,
            K::Autoplay,
            K::AutomaticDownloads,
            K::PointerLock,
            K::Other,
        ] {
            assert_eq!(
                permission_response(kind),
                PermissionResponse::Default,
                "{kind}"
            );
        }
    }

    #[test]
    fn can_open_external_http_enforces_nav_policy() {
        assert!(can_open_external_http(&u("https://example.com")));
        assert!(can_open_external_http(&u("http://example.org/path")));

        assert!(!can_open_external_http(&u("https://tauri.localhost/")));
        // Would leak the session token to a local web server.
        for url in [
            "http://jasper-vault.localhost/tok/pic.png",
            "http://JASPER-VAULT.localhost./tok/pic.png",
        ] {
            assert!(!can_open_external_http(&u(url)), "{url}");
            assert_eq!(classify_for_webview("wv-1", &u(url)), NavDecision::Deny);
        }
        assert!(!can_open_external_http(&u("javascript:alert(1)")));
        assert!(!can_open_external_http(&u("file:///etc/passwd")));
        assert!(!can_open_external_http(&u("mailto:a@b.com")));
        assert!(!can_open_external_http(&u("ftp://example.com")));
        let bidi = Url::parse("https://example.com/\u{202E}evil").unwrap();
        assert!(!can_open_external_http(&bidi));
    }
}
