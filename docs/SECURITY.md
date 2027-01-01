# Security

This page maps what Jasper trusts, where untrusted input enters, and which code
guards each place. Use it to check a change at any of those places against the
rule it must not break.

Reviewed 2026-12-06 against the eight CVEs published for Obsidian (see
[section 3](#3-the-eight-obsidian-cves)). None of them applied to Jasper as
filed. One live instance of the newest pattern was found and fixed, together
with a set of smaller hardening items.

Related pages: [VAULT.md §4](VAULT.md#4-security-comparison) (vault-settings
comparison), [THEME.md](THEME.md) (theme CSS), [PLUGIN-API.md](PLUGIN-API.md)
and [PLUGIN.md](PLUGIN.md) (plugin trust model),
[PLUGIN_PERMISSIONS.md](PLUGIN_PERMISSIONS.md) (plugin permission levels), [SYNC.md](SYNC.md) (cloud
sync and version history),
[RELEASE.md §8](RELEASE.md) (release checklist).

## 1. Trust boundaries

Jasper is a local-first desktop app whose webview holds full app privilege
through IPC. The security goal is narrow. **Nothing in the left column below
may ever become script running in the app origin.** Every other control follows
from that rule.

| Untrusted input | Why it is untrusted | Where it enters |
|---|---|---|
| Vault content: Markdown, raw HTML in notes, frontmatter, file and folder names | A vault is often a synced folder. Another device, another person, or a compromised sync account can write anything into it. | Markdown pipeline ([section 4](#4-sanitizer-contract)), file tree, metadata index |
| `.jasper/*.json` configuration | Same folder, same writers. | Each loader validates types and ranges (`vault_config.rs`, `workspace.rs`, `hotkeys.rs`) |
| `.base`, `.canvas` and formula / filter expressions | Same folder. | Hand-written parsers in [`bases/`](../src-tauri/src/bases/) and [`canvas_parser.js`](../src/js/canvas/canvas_parser.js); see [CANVAS.md](CANVAS.md) |
| Community themes and CSS snippets | CSS can exfiltrate through remote `url()` / `@import`. | [`commands/themes.rs`](../src-tauri/src/commands/themes.rs), [`core/themes.js`](../src/js/core/themes.js), [`core/snippets.js`](../src/js/core/snippets.js) |
| Community plugin folders | They contain executable code. | Plugin trust model ([section 2](#2-attack-surface-map)) |
| `jasper://` deep links | Any web page or local program can trigger a registered scheme. | [`deep_link.rs`](../src-tauri/src/deep_link.rs) |
| Files and command-line arguments | File associations, double-clicked files, the CLI. | [`cli_server/`](../src-tauri/src/cli_server/), path containment (`resolve_in_vault`) |
| Clipboard HTML | Copied from a browser or another app. | [`paste-handler.js`](../src/js/editor/paste-handler.js) |
| Data a plugin fetches through `plugin_request_url` | Remote server. | [`commands/plugin_permissions.rs`](../src-tauri/src/commands/plugin_permissions.rs), [`plugin_net.rs`](../src-tauri/src/plugin_net.rs) |
| The update manifest and artifacts | Release endpoint. | [`commands/updater.rs`](../src-tauri/src/commands/updater.rs) |
| A sync remote: a private git repository or a WebDAV share (only in a build with the `sync` feature) | Whoever can write to that storage, or a compromised account, can put any object there. | [`sync/cloud/`](../src-tauri/src/sync/cloud/): every object is size-capped, validated and hash-checked before it is used |

Trusted without checks: the app's own code, the libraries under
[`src/vendor/`](../src/vendor/), and plugins the user has consented to. A
consented plugin runs with the same privilege as the app itself. The plugin
gate protects the *decision*, not the plugin.

Other local users on the same machine are kept out of the CLI socket by file
permissions. Same-user processes are not told apart from the app.

## 2. Attack-surface map

| Surface | Code | Controls | Tests |
|---|---|---|---|
| Markdown to HTML | [`parse/render.rs`](../src-tauri/src/parse/render.rs) (ammonia), [`reading_view.js`](../src/js/editor/reading_view.js) (DOMPurify) | Two sanitizers that must agree; `data-*` allowlist; no `iframe`; link values HTML-escaped | `parse/render_tests.rs`, `reading-view-headless` |
| Click delegation on rendered content | [`core/events.js`](../src/js/core/events.js) | `[data-action]`, `[data-table-action]` and `.tab` never dispatch inside `.reading-view-body`, `.page-preview`, or `.canvas-node-markdown`. `.reading-view-body` has `contain: layout`, so a note that borrows an app class (`modal-overlay`) covers only its own box | `data-action-guard-headless`, `design-system-headless` |
| Canvas embeds & links | [`node_content.js`](../src/js/canvas/node_content.js), [`node_embeds.js`](../src/js/canvas/node_embeds.js), [`canvas_persistence.js`](../src/js/canvas/canvas_persistence.js) | `link` nodes restricted to `http(s):`; vault media/backgrounds validate vault-relative paths before `jasper-vault://`; `text`/`file` Markdown cards pass Rust `ammonia` + DOMPurify; `canvasLoadFailedTabs` blocks overwriting unreadable/corrupt `.canvas` files | `canvas-headless`, `canvas-renderer-headless`, `canvas-parity-headless` |
| Post-processors (MathJax, Pele, pdf.js, syntax highlight, genui) | [`postprocessors/`](../src/js/postprocessors/) | Run **after** DOMPurify; each neutralises its own output | `reading-view-headless`, `genui-headless` |
| `jasper-vault://` protocol | [`protocol.rs`](../src-tauri/src/protocol.rs), [`session.rs`](../src-tauri/src/session.rs) | Per-window token, path containment, size caps, response headers | response tests in `src-tauri/src/tests.rs`, `fs_integration` |
| Path handling | [`jasper-core/src/security.rs`](../crates/jasper-core/src/security.rs) | `resolve_in_vault`, Windows filename hazards (`CONIN$`, `COM¹` included); a path that does not name a hidden folder may not resolve into one (Windows 8.3 aliases such as `JASPER~1`, symlinks into `.jasper`); a vault whose `.jasper` leads outside it does not open; `.trash`, `.jasper/plugins` and the folders the app opens in the file manager are created and checked inside the vault. `create_attachment` (paste, drop, import) refuses hidden folders; that is not a limit on plugins, whose file API may write text and binary files there | `fs_integration`, `jasper-core` security tests |
| Navigation and egress | [`nav_policy.rs`](../src-tauri/src/nav_policy.rs) | One classifier for every webview; remote URLs go to the OS browser; unknown schemes ask first | `nav_policy` unit tests |
| Web permissions | [`nav_policy.rs`](../src-tauri/src/nav_policy.rs), [`lifecycle.rs`](../src-tauri/src/lifecycle.rs) | Camera, microphone, display capture, geolocation, notifications and sensors denied in every webview | `nav_policy` unit tests |
| Web viewer reader fetch | [`webviewer.rs`](../src-tauri/src/webviewer.rs) | `http(s)` only; loopback, private, link-local, benchmarking (198.18/15) and reserved (240/4) addresses refused at DNS resolution, including IPv4 inside NAT64 and 6to4 addresses, so redirects and rebinding are covered; 5 MB cap; output sanitized, relative URLs made absolute against the page (never the app origin) | `webviewer` unit tests |
| Deep links | [`deep_link.rs`](../src-tauri/src/deep_link.rs), [`commands/deep_link.rs`](../src-tauri/src/commands/deep_link.rs), [`core/deep_link.js`](../src/js/core/deep_link.js) | Four actions (`open`, `new`, `search`, and periodic `daily`/`weekly`/`monthly`/`quarterly`); writes, including creating a note with `new` and a missing periodic note, need confirmation; dot-prefixed paths unreachable; an absolute `path=` that names a network location (`\\\\host`, `//host`, `file:`) is refused before the filesystem is touched | `deep_link` unit tests, `deep-link-headless` |
| Plugins | [`plugins/`](../src-tauri/src/plugins/), [`commands/plugins.rs`](../src-tauri/src/commands/plugins.rs), [`commands/plugin_trust.rs`](../src-tauri/src/commands/plugin_trust.rs), [`plugin_catalog/permissions.rs`](../src-tauri/src/plugin_catalog/permissions.rs), [`plugin_loader.js`](../src/js/plugins/plugin_loader.js) | [Restricted Mode](../src-tauri/src/commands/restricted.rs) defaults on. Each plugin and change of code, runtime or permissions requires isolated approval. The folder name must equal id, real directories only | `restricted`, `plugins`, `plugin_catalog::permissions`, `plugin_trust`, `nav_policy` unit tests, `plugin-consent-headless`, `plugin-trust-prompt-headless` |
| Plugin secrets (`app.secretStorage`) | [`keychain/plugin_secrets.rs`](../src-tauri/src/keychain/plugin_secrets.rs), [`commands/keychain.rs`](../src-tauri/src/commands/keychain.rs), [`obsidian/app.js`](../src/js/obsidian/app.js) | The only command that returns stored keychain values, `plugin_secrets_load`. The vault id comes from the calling window's Rust `Session`, and every name read is rebuilt as `plugin-secret.<vault id>.<id>` with `id` matching `[a-z0-9-]{1,64}`, so it cannot reach `import.*` or `sync.*` tokens, user-added Keychain entries or another vault's secrets. `keychain_set` refuses the `plugin-secret.` prefix (no cross-vault writes). Read only when a community plugin is about to load | `keychain::plugin_secrets` unit tests, `plugins-app-apis-headless` |
| Theme and snippet CSS | see table in [section 1](#1-trust-boundaries) | `@import`, off-origin `url()` and `image-set()` targets rejected; names and targets are read as the CSS and URL parsers read them, escapes included ([`css/scan.rs`](../crates/jasper-ui/src/css/scan.rs), [`core/css_guard.js`](../src/js/core/css_guard.js)); CSP admits no remote style, image or font origin | `themes` unit tests, `themes-headless`, `css-guard` |
| Paste and drag-drop | [`paste-handler.js`](../src/js/editor/paste-handler.js) | HTML becomes Markdown; vault URLs lose their token | `editor-headless` |
| Structured parsers | [`bases/`](../src-tauri/src/bases/) | Nesting depth cap (shared across `formula.x` references), token cap, 1 MiB formula value cap, regex step budget that also charges quantifier scans | `bases` unit tests |
| Default app | [`default_app.rs`](../src-tauri/src/default_app.rs), [`commands/default_app.rs`](../src-tauri/src/commands/default_app.rs) | Neither command takes an argument: the file types are fixed in Rust and the app is the running one, so a plugin sharing the webview IPC can at most make Jasper the default for Jasper's own types, never another program. There is no Jasper dialog: macOS 26.4 and later asks the user itself; older macOS and Linux do not. Windows only gets its Settings page opened; `UserChoice` is never written | `default_app` unit tests, `default-app-headless` |
| CLI daemon | [`cli_server/daemon/`](../src-tauri/src/cli_server/daemon/) | Socket restricted to the owner; connection cap | `cli_integration` |
| Updater | [`commands/updater.rs`](../src-tauri/src/commands/updater.rs) | Signature verified against the embedded public key | `updater_integrity` |
| Importers | [`jasper-import`](../crates/jasper-import/), [`import_bridge/`](../src-tauri/src/import_bridge/) | Source path chosen by a native picker opened in Rust (never from JS); per-file and per-entry size caps, depth and step budgets in the crate; writes go through the mutation worker, refuse `..`, symlinks and dot-prefixed paths (`.jasper/`), and stop when the window's vault changes. Airtable and Notion API: token written once via `keychain_set`, read only in Rust by `import_run`, and spent only after a native OK/Cancel dialog (script in the window, plugins included, can call `import_run` but cannot click it); https-only `ureq` transport, no auth header on redirect, 200 MB response cap. OneNote Graph is not offered | crate tests, `import_bridge_integration` |
| Exporters | [`jasper-export`](../crates/jasper-export/), [`export_bridge.rs`](../src-tauri/src/export_bridge.rs), [`commands/export.rs`](../src-tauri/src/commands/export.rs) | Destination chosen via native Rust dialog; `validate_export_dest` rejects symlinks, the vault root, and paths inside the active vault; `ExportSlots::reset` cancels active exports on vault teardown; `transfer_save_text_export` caps payloads at `MAX_TEXT_FILE_SIZE` | `jasper-export` crate tests, `export_bridge` tests, `export-headless` |
| Dependency advisories | [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) `audit` job | `cargo audit` and `npm audit`, advisory only | CI |
| Cloud sync and version history | [`sync/cloud/`](../src-tauri/src/sync/cloud/), [`commands/sync.rs`](../src-tauri/src/commands/sync.rs), [`sync_ui.js`](../src/js/ui/sync_ui.js), [`version_history.js`](../src/js/ui/version_history.js) | Absent unless built with the `sync` feature. One unreadable remote document fails the cycle. So does a folder the vault scan cannot read. `.jasper/` and dot-prefixed paths never sync in either direction. Empty-vault and mass-deletion pauses stop a cycle before anything changes. Downloads go through the mutation queue. Connecting, and storing or replacing a password, is confirmed in a native dialog. The WebDAV password lives in the keychain and no command returns it. `git` runs with hooks and prompts off, and only the `https`, `ssh` and `file` transports. WebDAV is https-only except loopback and follows no redirects. See [SYNC.md](SYNC.md) | `sync::cloud` unit tests (git over local bare repositories, WebDAV against an in-test server), `sync-headless` |

## 3. The eight Obsidian CVEs

| CVE | What went wrong in Obsidian | Jasper's control | The rule it teaches |
|---|---|---|---|
| CVE-2021-38148 | Non-`http` URLs opened other apps with no confirmation | `classify` routes unknown schemes through a confirm dialog; remembered per scheme | Every egress goes through one classifier and asks first |
| CVE-2021-42057 | Dataview ran note text as code | Nothing evaluates note content. Bases formulas use a tree-walking interpreter. The only `eval` is the plugin loader, behind consent and a pinned hash | Note text is data, never code |
| CVE-2022-36450 | A URI-handler parameter reached `window.open` unvalidated | Deep links accept a fixed set of actions; no parameter is ever used as a URL; the app does not use `window.open` | Never hand external input to an open-URL call |
| CVE-2023-2110 | `app://local/<absolute path>` served any local file; exfiltration through remote frames and a paste vector | Protocol requires the window's token; paths are contained to the vault; sizes are capped; `X-Frame-Options: DENY` and `CSP: sandbox` are set; `file:` is hard-denied; the CSP admits no remote frame or fetch origin | A file protocol needs a secret, containment and headers |
| CVE-2023-33244, CVE-2023-27035 | An unsandboxed iframe reached microphone, camera and notifications | No `iframe` survives either sanitizer; `frame-src` has no remote origin; device permissions are denied in every webview | Remote pages do not get rendered, and would not get device access if they were |
| CVE-2026-104077 | `data-background-iframe` passed DOMPurify because `data-*` is "just data"; Reveal.js promoted it to an iframe `src` | `data-*` is allowlisted by name; the one consumer that turns an attribute into an action ignores rendered content | A sanitizer cannot know which attribute a consumer will promote |
| CVE-2026-104078 | `java<TAB>script:` passed a filter that checked the raw string | Scheme checks run on a string with control characters removed; MathJax URL macros are overridden and their output swept | Canonicalise before every scheme check |

**The 2026-104077 pattern was live in Jasper.** Both sanitizers passed every
`data-*` attribute. The app's delegated click handler runs any `[data-action]`
element as an app command. A note containing `<span data-action="create-base">`
therefore ran app commands when clicked: file creation, vault-manager flows,
pane operations. No code execution and no deletion were reachable. It is closed
at three layers:

1. [`parse/render.rs`](../src-tauri/src/parse/render.rs) admits four `data-*`
   attributes, each on the one tag the renderer emits it on.
2. [`reading_view.js`](../src/js/editor/reading_view.js) turns DOMPurify's
   blanket `data-*` pass off and re-admits the same four names.
3. [`core/events.js`](../src/js/core/events.js) refuses to dispatch
   `data-action` and `data-table-action` for elements inside rendered note
   content. This layer holds even if a sanitizer regresses.

## 4. Sanitizer contract

Rendered Markdown passes two sanitizers: ammonia in Rust, then DOMPurify in
the webview before `innerHTML`. Either one alone is sufficient for the current
tag set. Both are kept so that a mistake in one is caught by the other.

**Attributes.** Ammonia allows `class` everywhere, plus exactly five `data-*`
attributes by name and tag: `data-wikilink` on `<a>`, `data-embed` on
`<span>`, `data-callout` and `data-callout-fold` on `<div>`, `data-task` (a
task's status character) on `<li>` and `<input>`. DOMPurify allows the same
five **names only**. It has no per-tag attribute form, so the names also
survive on other tags there. That is acceptable for two reasons. DOMPurify
only ever re-sanitizes output ammonia has already scoped. And nothing turns
those five values into a URL, a frame or a command. `data-wikilink` is a
hover-preview lookup in [`page_preview.js`](../src/js/ui/page_preview.js); the
rest are CSS hooks.

**Callout and tag clicks.** Rendered `#tag`s are `<a class="tag">`. Their
click handler (`reading_view.js`) reads the tag from the link's text, checks
it against the scanner's tag charset and runs a vault tag search; it never
reads `href` or a `data-*` value. The callout fold toggle
([`postprocessors/callouts.js`](../src/js/postprocessors/callouts.js)) only
flips two classes. The callout icon comes from a constant type-to-icon map,
built through `getIconElement` and the DOMPurify SVG profile.

**Task checkboxes and table alignment.** Ammonia adds `<input>` (absent from
its defaults) but keeps only `checked` from the source and overwrites `type`,
`disabled` and `class` (plus `data-task`, above). Every `<input>`, raw HTML included, comes out as
`<input type="checkbox" disabled class="task-list-item-checkbox">`, so a note
cannot plant a text, file or image input. A `style` survives only on `<th>` and
`<td>`, and only as `text-align: left`, `center` or `right` exactly
(`keep_table_alignment`), the values pulldown-cmark writes for column
alignment. DOMPurify passes both by default (`reading-view-headless` pins it).

**Do not add a consumer that promotes a `data-*` value into a URL, a frame
source or an app command.** If a feature needs one, add the attribute by name
and tag in `render.rs` and in `_DOMPURIFY_MEDIA_CONFIG`. Add a test. Expect it
to be questioned.

**Post-processors run after DOMPurify.** Their output is never sanitized again,
so each one is responsible for its own output:

- MathJax: the `html` package macros (`\href`, `\style`, `\class`, `\cssId`,
  `\data`) are overridden to render only their content argument. The typeset
  subtree is then swept for `on*` attributes and for `href`, `src` and
  `xlink:href` values outside `https?:`, `mailto:`, `tel:`, `#` and same-origin
  paths. Protocol-relative `//host` is rejected.
- pdf.js: scripting, forms and external navigation are disabled.
- Pele (Mermaid): its SVG passes a DOMPurify profile, with links and images
  off.
- Syntax highlight: emits `<span>` elements containing escaped text only.
- genui (```openui blocks, `genui` core plugin, off by default): Rust parses
  the block with `genui-lang` (no I/O; source, statements, nesting and
  evaluation steps all capped; Jasper adds a 64 KiB block cap) against a
  display-only component library in
  [`src-tauri/src/genui/library.json`](../src-tauri/src/genui/library.json):
  no component takes an action, binding or tool, so a block cannot ask Jasper
  to do anything. Only error codes cross IPC, never genui's model-facing
  `message`/`hint`. The JS side draws with `createElement` and `textContent`
  only, maps enum props to classes through allowlists, drops unknown types
  (prototype keys included), and caps depth and node count. Its one link,
  `NoteLink`, emits the same `a[data-wikilink]` the markdown renderer does.
  Adding a component means adding it to `library.json`, a builder in
  `genui.js` and a hostile case in `genui-headless`.

**Adding a post-processor:** treat its input as hostile note text and its
output as live DOM in the app origin. Sanitize the output, or use a library
that cannot emit a URL or an event handler. Add a case to
`reading-view-headless.html`.

**Escaping elsewhere.** One HTML escaper exists: `_escapeHtml` in
[`file_tree.js`](../src/js/ui/file_tree.js), which escapes `& < > " '`. Use it
for every untrusted string entering `innerHTML` or a double-quoted attribute.
Sinks that escape internally take raw text, such as context-menu labels in
[`modals_common.js`](../src/js/ui/modals_common.js) and toasts.

## 5. The `jasper-vault://` protocol

The webview cannot read files directly. Every file reaches it through this
custom protocol, so the properties below are what make that safe:

| Property | Where | Why |
|---|---|---|
| Request token must equal the requesting window's session token, compared in constant time | [`protocol.rs`](../src-tauri/src/protocol.rs) `build_vault_response` | The token is the only secret separating the app from any other page that happens to be rendered |
| One token per window session, generated by the OS CSPRNG | [`session.rs`](../src-tauri/src/session.rs), `new_session_token` | A second vault window cannot repoint the first window's reads |
| Path resolved through `resolve_in_vault` | [`security.rs`](../crates/jasper-core/src/security.rs) | No absolute paths, no `..`, canonical containment, Windows filename hazards |
| `X-Frame-Options: DENY` and `Content-Security-Policy: sandbox` on every response | `protocol.rs` | A vault file that is itself a document (SVG, HTML, PDF) must not run script. Its own URL contains the token |
| `X-Content-Type-Options: nosniff`, unknown extensions served as `application/octet-stream` | `protocol.rs` `mime_for_ext` | No MIME confusion |
| 100 MB file cap, 16 MB per range request | `protocol.rs` | No unbounded read into memory |
| `Access-Control-Allow-Origin: tauri://localhost` | `protocol.rs` | Only the app origin may read responses |

A Tauri fact makes the two framing headers essential. Tauri treats every
app-registered custom scheme as a **local** origin for IPC access
(`is_local_url`, tauri 2.13.0). A script running on `jasper-vault://` would
hold full IPC. Nothing may ever weaken `CSP: sandbox` on that scheme.

### Plugin code: `jasper-plugin://`

Approved plugin code reaches the page as a `<script>` from a second scheme,
[`plugin_script.rs`](../src-tauri/src/commands/plugin_script.rs), so the loader
needs no `eval`. It is separate from `jasper-vault://` on purpose: that scheme
serves whatever is in the vault and must never be allowed in `script-src`.

| Property | Why |
|---|---|
| `prepare_trusted_plugin` checks the pin, wraps those bytes and keeps them in memory. The scheme serves only them | The code that runs is the code that was hashed. A sync client cannot swap the file in between |
| The URL is a random ticket, used once, held by the window that asked | Another window, a pop-out or a Web Viewer page gets nothing |
| Approval, Restricted Mode and the open vault are checked again when the script is fetched. Tickets are dropped on a vault switch | Revoking wins over a load already under way |
| A worker plugin gets its code as text and never a ticket | An approval for isolated code cannot become page execution |
| `CSP: sandbox`, `X-Frame-Options: DENY`, `nosniff`, `no-store`, CORS for the app origin only. `classify` refuses to navigate to it in every webview | The scheme counts as local for IPC too, so it must never be a document |

## 6. Navigation, egress and web permissions

[`nav_policy.rs`](../src-tauri/src/nav_policy.rs) holds one pure function,
`classify`. The app's navigation hook consults it for **every** webview,
including windows created from script. All policy changes go there.

| URL | Decision |
|---|---|
| `tauri://localhost` with no path, `/` or `/index.html` (and the Windows form on `http(s)://tauri.localhost`) | Allow: the app's entry document. The bare form matters because `tauri` is not a special scheme, so its empty path does not normalise to `/` |
| Any other path or host on the app origin | Deny. A relative link that falls through to navigation must not replace the app. The app origin is never handed to the browser |
| `jasper-vault://`, `about:`, webview-internal schemes | Allow |
| `http://jasper-vault.localhost` (the form vault media URLs take on Windows, `protocol::resource_prefix`) | Deny: it carries the session token, so the OS browser must not get it |
| `jasper-plugin://` and `http://jasper-plugin.localhost` | Deny in every webview: plugin code is a script, never a page |
| Loopback hosts | Allow in debug builds only (dev server); release sends them to the browser |
| `http`, `https`, `mailto`, `tel`, `sms` | Never loaded in-app; handed to the OS browser |
| `javascript:`, `vbscript:`, `file:`, `data:` | Deny, no escalation |
| `smb:`, `cifs:`, `afp:`, `nfs:`, `search-ms:`, `search:` | Deny. Handing one to the OS makes it connect to a share and offer the user's credentials (an NTLM hash on Windows) |
| A one-letter scheme (`c:/Windows/...` is a drive path; ShellExecute would run it) | Deny |
| Anything else, or a URL with control or bidirectional-override characters | Confirm dialog first; an OK is remembered per scheme, except in a Web Viewer child (`wv-*`), which neither uses nor records remembered schemes |

Rules that keep this surface closed:

- `classify` is the only egress path. Do not call the opener plugin anywhere
  else. Do not add a second navigation handler. The opener's Rust `open_url`
  does no scheme validation of its own.
- The app never calls `window.open`. New windows come from
  `open_floating_leaf`, which carries content, not a URL.
- Camera, microphone, display capture, geolocation, notifications and sensors
  are denied through the app-level `on_permission_request` hook in
  [`lifecycle.rs`](../src-tauri/src/lifecycle.rs). Without it, wry's macOS
  delegate **grants** camera and microphone to any script with no prompt
  (wry 0.58.2). A feature that needs one of these must allow it in
  `permission_response`, explicitly.
- Deep links accept `open`, `new` and `search` only. A path is rejected if it
  is absolute, or contains control characters or `:`. A component that is
  `..`, `.` or dot-prefixed is rejected too, so `.jasper/plugins/…` is
  unreachable. `new` targets `.md` only, with fixed size caps, and the frontend
  confirms before it writes. An absolute `path=` is honoured only when the OS
  delivered the link, not when a note link is clicked.

The framework statements in this section and in
[section 5](#5-the-jaspervault-protocol) come from reading the source of
tauri 2.13.0 and wry 0.58.2. Re-check them when either is upgraded. They are
not covered by tests.

## 7. CSP and capabilities

From [`tauri.conf.json`](../src-tauri/tauri.conf.json):

```
default-src 'self'; img-src 'self' asset: http://asset.localhost data: jasper-vault: http://jasper-vault.localhost; media-src 'self' blob: jasper-vault: http://jasper-vault.localhost; font-src 'self' data:; frame-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-eval' jasper-plugin: http://jasper-plugin.localhost; worker-src 'self' blob:; connect-src 'self' ipc: http://ipc.localhost; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'none'
```

| Directive | Why it is what it is |
|---|---|
| `script-src 'self' 'unsafe-eval' jasper-plugin: …` | No `'unsafe-inline'` for scripts, so an injected `javascript:` URL or `on*` handler cannot run. `jasper-plugin:` serves approved plugin code only (section 5). `'unsafe-eval'` is the one deliberate relaxation. Jasper itself no longer needs it, and neither does the plugin loader (`plugin-csp.spec.js` runs both without it). It stays for plugins that generate code themselves, such as Templater and dataviewjs. Removing it does not contain a plugin: approved page plugins have full IPC either way |
| `worker-src 'self' blob:` | `'self'` for pdf.js. `blob:` because plugins (Dataview) build their Web Workers at run time. A blob worker inherits this policy, so it gets no remote origin. It grants nothing that `'unsafe-eval'` had not already |
| `connect-src 'self' ipc: http://ipc.localhost` | `fetch` and XHR reach only the app and IPC. No remote origin, ever |
| `img-src`, `media-src`, `font-src` | Only app assets, `data:` images and fonts, and vault files. No remote origin. This is what makes theme CSS unable to exfiltrate. `font-src` gained `data:` (and only that) for plugins that inline their fonts (Excalidraw's `data:font/woff2` faces): an inline font is bytes already in the page, so it opens no request to anywhere. Pinned by `csp-font-src-headless` |
| `frame-src 'self'` | No sanitizer emits an `iframe`, and the app creates none (canvas PDF nodes use pdf.js like the reading view). Vault responses are unframeable. Never add `jasper-vault:`, `http:` or `https:` |
| `style-src 'self' 'unsafe-inline'` | Layout writes inline styles; community themes and snippets are injected as style elements. CSS cannot execute script under the rest of this policy |
| `object-src 'none'`, `base-uri 'self'`, `frame-ancestors 'none'`, `form-action 'none'` | No plugins, no `<base>` redirect, the app cannot be framed, no form submission (the app uses no `<form>`) |

Tauri applies this CSP to the HTML it serves itself, which is the app document.
Custom-protocol responses set their own headers in `protocol.rs`.

The capability file ([`capabilities/default.json`](../src-tauri/capabilities/default.json))
grants `core:default`, `dialog:default`, window close, destroy and drag,
`core:webview:allow-print` (PDF export on macOS, where Tauri turns
`window.print` into an IPC call; it opens the system print dialog), and
`core:webview:allow-create-webview-window`. The last one lets app script open
a window on an `http(s)` URL. Such a page gets no IPC unless a capability lists
it under `remote.urls`. The navigation policy also refuses to load it. Do not
add `remote.urls`. Do not grant the opener plugin's permissions.

## 8. Bundled third-party libraries

The JavaScript libraries below are vendored under
[`src/vendor/`](../src/vendor/) and tracked in git. **They are not in
`package-lock.json`, so `npm audit` cannot see them.** A known vulnerability in
one of them stays invisible to CI until someone bumps the file by hand.

| Library | Version | Loaded | Lockdown |
|---|---|---|---|
| DOMPurify | 3.4.10 | Eager | Config in `reading_view.js` ([section 4](#4-sanitizer-contract)) |
| MathJax (`tex-chtml-full`) | 3.2.2 | Lazy, on first math span | URL macros overridden, `autoload.html` off, output swept, context menu off |
| MathJax CHTML fonts (`mathjax-fonts/woff-v2/`) | 3.2.2 | Lazy, by MathJax's `@font-face` rules | Font data only; served from `'self'` via `chtml.fontURL` |
| pdf.js | 6.1.200 | Lazy, on first PDF embed | Scripting, forms and external navigation disabled; `isEvalSupported: false` |
| Pele (Mermaid syntax) | 1.13.0, one local patch | Lazy, on first mermaid fence | SVG passes a DOMPurify profile; links and images off |
| CodeMirror 6 | `@codemirror/view` 6.44.3 | Eager (built bundle) | Editor only; never renders note HTML |
| highlight bundle (`@lezer/highlight` 1.2.5 and grammars) | built | Eager | Emits class names only |
| Turndown | 7.2.5 | Eager (built bundle) | HTML to Markdown conversion on paste |
| Moment.js (`moment.min.js`) | 2.31.0 | Eager | Pure date/time utility for Obsidian plugin compatibility |
| `js-yaml` (`js-yaml.bundle.js`) | 4.3.3 | Eager (built bundle) | YAML parsing with the core schema (no timestamp type, so frontmatter dates stay strings) and dumping (`parseYaml`/`stringifyYaml`); `__proto__`/`constructor` stripped |
| Lucide (`lucide-icons.bundle.js`) | 1.94.0 | Eager (built icon data) | Bundled SVG paths (`2,199` icons); rendered via `DOMPurify` SVG profile in `setIcon()` / `getIcon()` |
| D3 (`d3.min.js`) | 7.9.2 | Lazy, only when the Smart Connections plugin loads | Unchanged from the npm tarball (sha512 checked against the registry). Replaces that plugin's CDN import, which the CSP refuses. Its CSV row parser (`d3-dsv`) uses `new Function`; the graph never calls it |
| Transformers.js (`embeddings/transformers.min.js`) | 4.2.0 | Lazy, only in the Smart Connections plugin's own worker | Unchanged from the npm tarball (sha512 checked). `js/plugins/local_embeddings.mjs` replaces its `fetch`: only the four files of the bundled model are served, every other address is an error. Browser caches off |
| ONNX Runtime Web (`embeddings/ort-wasm-simd-threaded.{mjs,wasm}`) | 1.26.0-dev.20260416-b7804b056c | With Transformers.js | Unchanged from the npm tarball (sha512 checked), the version Transformers.js 4.2.0 asks for. CPU only, one thread. Needs WebAssembly: `'wasm-unsafe-eval'` is enough once `'unsafe-eval'` goes |
| bge-micro-v2 (`embeddings/bge-micro-v2/`) | revision `3edf6d7de0faa426b09780416fe61009f26ae589` | With Transformers.js | Data, not code. `model_quantized.onnx` SHA-256 `ed65e36025aa94cb74207dab863c85452919ec0ab7df3512092932aa22c9a33a`, as Hugging Face lists it |

The MathJax fonts are the 22 `woff-v2` files `mathjax.min.js` references,
copied unchanged from `es5/output/chtml/fonts/woff-v2/` in the npm tarball
`mathjax-3.2.2.tgz` (sha512 checked against the registry; its
`tex-chtml-full.js` is byte-identical to `mathjax.min.js`, and its LICENSE to
`mathjax.LICENSE`). The bundle does not inline them. `chtml.fontURL` in
`postprocessors/mathjax.js` points at the folder explicitly: MathJax's default
path (`vendor/output/chtml/fonts/woff-v2/`) does not exist, and Tauri answers a
missing asset with `index.html`, so every MathJax face failed or stayed
`loading`. Do not point `fontURL` at a CDN: `font-src` has no remote origin
(it is `'self' data:`), and that stays. Re-copy the folder
when bumping MathJax (`mathjax-fonts-headless` fails if a referenced file is
missing).

Pele carries one local patch, marked `jasper patch` in `pele.min.js`: its font
wait (`settled()` in upstream `src/mount.ts`) yields to a 100 ms timer when
`document.fonts.ready` has resolved but `status` still says `loading`. WebKit
reports that state while MathJax's web fonts load, and without the timer the
wait-redraw-wait loop ran only in microtasks, so the fonts never finished and
the editor hung. Re-apply it when bumping Pele unless upstream has fixed it
(`pele-fonts-headless` fails without it).

On the Rust side: tauri 2.13.0, wry 0.58.2, tauri-plugin-opener 2.7.3,
tauri-plugin-dialog 2.9.0, ammonia 4.2.7, pulldown-cmark 0.12.2, url 2.5.9.
The note importer (`jasper-import`) adds zip 9.9.0, rusqlite 0.43.0 (bundled
SQLite), csv 1.4.0, html5ever 0.40.1 and encoding_rs 0.8.44.

When bumping any of these, re-run the `reading-view` spec and record the new
version here. The `audit` CI job runs `cargo audit` and `npm audit` on every
change. It never fails the build, so read its output.

## 9. Accepted risks and open items

None of these can be exploited on its own. Each one matters only if untrusted
content first gains code execution. That is why the controls above matter.

- **App-origin script is fully trusted.** `connect-src` does not stop such
  script from sending data out by other means, for example an opened URL.
  `plugin_request_url` is the one outbound HTTP path offered to plugins. It
  enforces `http(s)`, timeouts, a redirect limit and a 5 MB response cap. Its
  destinations are listed and blockable, and local addresses ask first
  (`plugin_net.rs`, [PLUGIN_PERMISSIONS.md](PLUGIN_PERMISSIONS.md) section 4).
  That keeps plugins from reaching services on your own network unseen; it does
  not stop a hostile plugin from sending data out.
- **Plugins run with app privilege once consented.** Trust is pinned to a hash
  of `main.js`. Every new plugin, code change or permission change requires approval
  in an isolated Rust-owned `plugin-trust-*` window (`commands/plugin_trust.rs`,
  `trust-prompt.html`, locked by `nav_policy.rs`, dedicated capability, CSPRNG
  token): an enabled plugin can call `trust_plugin`, but cannot answer for the
  user. A plugin that fetches remote code at runtime defeats the pin.
  The loader's `require` is a compatibility layer, not a sandbox: it refuses
  `child_process`, `electron`, `net`, `http(s)`, `tls` and `vm`, gives `crypto`
  only a Web Crypto equivalent (below), and scopes `fs` to the vault, but
  app-origin script has IPC either way. For Electron-style bundles,
  `window.require` is that plugin's own restricted `require` during the
  synchronous run of its `main.js` only, restored in a `finally`
  (`plugin_loader.js::_runPluginFactory`). Never make it a lasting global
  and never point it at an unrestricted `require`: a global `require` is the
  usual "running in Electron" test, so it would also switch other plugins and
  user scripts onto Node code paths (`plugin-load-errors.spec.js`).
  `globalThis.process` (the frozen process object) follows the same rule.
  Load-only stand-ins for `child_process`, `net`, `readline` and
  `async_hooks` (`node_standins.js`) are given only to named plugins and
  throw on every call that would run, connect or read anything
  (`node-standins.spec.js`). The one lasting `window.require` (Copilot,
  user decision 2026-12-18) lives on a Proxy over the page's `window` that
  only that plugin's `main.js` is given (`__jasperPluginWindow`); the page's
  own `window` is never changed. It returns only the same inert stand-ins (an
  `electron` whose `ipcRenderer` sends nothing), never a real module. It is a
  compatibility shim, not a boundary: the plugin still shares the page.
- **Plugin `crypto` adds no privilege** (`node_crypto.js`). Randomness is the
  page's own `crypto.getRandomValues`, `webcrypto`/`subtle` are the page's own
  objects, and digests, RFC 2104 `createHmac`, and `timingSafeEqual` are pure JS
  computation: nothing any app-origin script cannot already do. No member
  reaches IPC or native code or stores a key. Ciphers, signing, key objects,
  KDFs, and Diffie-Hellman throw `ERR_NOT_SUPPORTED`.
- **Plugin `stream`, `zlib`, `http(s)`, `child_process`, `electron`, and `jasper` API:**
  - `node_stream.js` and `node_zlib.js` are zero-privilege pure-JS / Web
    `CompressionStream` shims; `zlib` enforces a 32 MiB default (64 MiB hard)
    output cap against zip bombs.
  - `plugin_request_url_stream` / `node_http.js` reuse `GateResolver` (every
    redirect hop and resolved IP checked, local/LAN native dialog, global host
    blocks), capped at 32 MiB / 120 s / 32 concurrent streams. `createServer`
    throws `ERR_NOT_SUPPORTED`.
  - `plugin_exec.rs` / `node_child_process.js` enforce native Level 3/4 consent
    dialogs, outside-vault canonical binary checks, vault-confined `cwd`,
    `env_clear()` + allowlist (dropping `LD_*`, `DYLD_*`, `NODE_OPTIONS`,
    `PYTHON*`, `GIT_SSH_COMMAND`), caps (8 procs, 256 args, 16 MiB output,
    600 s max timeout), and process-group kill on disable/revoke/close/quit.
  - `plugin_fs_handles.rs` / `commands/plugin_fs.rs` mint opaque 32-hex handles
    only via native picker dialogs (confirming write access explicitly), reject
    sensitive locations (`~/.ssh`, `~/.gnupg`, `~/.aws`, app config dir, OS
    dirs) and every folder that contains one (`~`, `~/.config`, `/Library`),
    re-verify canonical containment on every op, and clear on teardown.
  - `plugin_tokens.rs` / `worker_host.js` run `manifest.jasper.runtime === "worker"`
    plugins inside a `blob:` Web Worker with no `window`, `document`, or
    `__TAURI__`. The host-side capability token is validated in Rust and
    enforces `manifest.jasper.permissions` as a hard default-deny ceiling. The
    runtime and those permissions are pinned with the code
    (`commands/plugin_pin.rs`), so an edited `manifest.json` cannot raise the
    ceiling or leave the worker without a new approval.
  - `node_standins.js::__jasperSafeElectron` exposes only `http(s)`-validated
    `shell.openExternal` (via `webviewer_open_external` / `nav_policy`) and Web
    Clipboard; `remote`, `webFrame`, `app`, and `dialog` are absent.
- **Plugin secrets are shared by the vault's trusted plugins.** Obsidian's
  `app.secretStorage` is vault-scoped on purpose (the user names a secret once
  and several plugins link to it), and plugins share one webview origin, so
  per-plugin isolation could not be enforced anyway. Once a community plugin
  loads, that vault's plugin secret values stay in webview memory until every
  plugin unloads, readable by every trusted plugin in the vault. Values of the
  global Keychain entries, import tokens and sync passwords are never sent.
- **Restricted Mode defaults on.** Only the native prompt for the active
  vault can turn it off. This pauses community plugins and custom CSS.
  It does not sandbox code you approve after leaving Restricted Mode.
  See [Plugin permissions](PLUGIN_PERMISSIONS.md#restricted-mode).
- **The CLI daemon has no authentication token.** Any process running as the
  same user can drive the app. The Unix socket is set to `0600` just after
  bind. The Windows named pipe refuses remote clients and otherwise relies on
  its default security descriptor (other local users get read access only,
  which cannot send a request). An explicit DACL needs Windows FFI that has
  not been written or tested.
- **The updater public key in `tauri.conf.json` is a placeholder.** Key custody
  and the update endpoint are not finalised ([RELEASE.md §8](RELEASE.md)).
- **An import walks the whole picked folder into memory first.** The source
  tree listing (`SourceRoot::from_disk_paths`) has no entry-count cap. The
  folder is one the user picked in the native dialog, so this is a
  self-inflicted slowdown, not an attack path. File contents are read later
  under the crate's caps ([README](../crates/jasper-import/README.md)).
- **`Cargo.lock` is committed** and CI and release builds use `--locked`, so a
  release ships the dependency versions CI tested and the audit job checked.
  Run `cargo update` deliberately and commit the result to move them.
- **Path validation followed by open is a time-of-check to time-of-use race.**
  This is accepted for a local single-user app and documented in `security.rs`.
- **`build_vault_response` reads up to 100 MB into memory.** Streaming is the
  proper fix.
- **The protocol's `Access-Control-Allow-Origin` is hard-coded to
  `tauri://localhost`.** The Windows app origin is `http://tauri.localhost`.
  Whether media embedding works there has not been checked on Windows.
- **Internal links in the reading view have no click handler.** Clicking a
  resolved `[[Note]]` now does nothing. It used to replace the app with an
  error page. This is a functional gap, not a security one.
- **No download handler is registered.** A click on an `<a download>` link never
  reaches the navigation policy: wry answers it with *download* when the webview
  has a download handler and *cancel* otherwise (wry 0.58.2, macOS). The canvas
  and base exports use such links, so they are most likely silent no-ops on
  macOS. This is read from source, not checked in a running app. If a handler is
  added, it becomes a file-write surface: confirm each destination with a save
  dialog.
- **Planned features that embed web pages** (`web-viewer`, `slides`) must not
  load remote content into an unsandboxed frame. That is exactly
  CVE-2023-33244, CVE-2023-27035 and CVE-2026-104077.
- **The frontend does not normalise Unicode in paths** (see
  [VAULT.md](VAULT.md)).
- **Synced content is readable by the storage provider.** There is no
  end-to-end encryption yet ([SYNC.md §9](SYNC.md#9-not-in-this-version)).
  Anyone who can read the private repository or the WebDAV share can read the
  vault. That includes every earlier version and every deleted file kept for
  the retention period. The native dialog on connect says so before anything
  is sent.
- **The `sync` feature adds network and process surface, and only when
  compiled in.** The app then runs the user's own `git` against a remote they
  typed, and speaks HTTPS to a WebDAV share. Git credentials come from the
  user's own setup (a credential helper, an ssh agent), which Jasper neither
  reads nor controls.
- **Connecting a vault to a remote is confirmed in a native dialog, not in
  the page.** A plugin, or any script in the window, can call `sync_connect`
  and `sync_set_config` over the IPC they share. The dialog is the one thing
  such a script cannot click. Keep it Rust-side, as with an API import.
- **Sync has not been run against a real remote in a real app.** The two
  backends are tested over local bare repositories and an in-test WebDAV
  server, and once against `rclone serve webdav`. A real private repository, a
  real WebDAV share with stored credentials, and the keychain write are still
  to be checked in `cargo tauri dev --features sync`.

## 10. Reporting

Report suspected vulnerabilities privately to the maintainer, not in a public
issue. Allow reasonable time for a fix before disclosure. Include the Jasper
version, the operating system, and a minimal vault or link that reproduces the
problem.

When fixing one, add a regression test beside the control that failed. Add a
line to the relevant table above so the next reader finds it.
