# Startup and memory benchmarks

These numbers come from the startup and memory work in the `claude/startup-index-leak-fixes` branch. Use them as the baseline for any later startup or memory change. Compare against a build made the same way, and say which table a number came from: the tables below were measured at different moments and are not comparable with each other.

## Commits

| Commit | Change | Effect |
|---|---|---|
| `4297fac` | Resolve links through a prebuilt `LinkIndex` (`crates/jasper-core/src/link_resolver.rs`) | Link recompute went from O(links x files) to linear. A 10,000-note index now finishes in about 0.9 s (it never finished before). Boot on a 1,000-note vault: about 1,070 ms to 420 ms. |
| `97a114c` | Remove the CM6 host click listener in `destroy()`; prune `_rootLeaves` for leaves that left the tree | Closed editors are freed. Page elements and listeners stay flat across tab open/close. |
| `fe51e38` | Fetch the plugin metadata snapshot only when a community plugin loads | 10,000-note vault: page memory 143 to 66 MB, app 151 to 108 MB. Boot no longer waits on the snapshot when no plugin is enabled. |
| `b1e5fb6` | Build CM6 themes once (module constants) | No new CSS rules per tab. Style modules stop growing (616 to 19 after 300 tab opens). |

## Setup

- Machine: Apple M4 Max, 14 cores, 36 GB, macOS 27.2.1.
- Build: `cargo tauri build --bundles app --no-sign` (release) with the livecheck identifier from [AGENTS.md](../AGENTS.md#live-check-real-webview-macos), so the real `jasper.json` is never touched.
- Vaults, generated with a fixed seed:
  - **1k**: 1,000 notes in 100 folders (10 areas x 10 topics). Each note has frontmatter, 1 to 4 tags, 2 to 8 wikilinks and 3 to 10 paragraphs; every 7th note has a code fence.
  - **10k**: the same layout with 10,000 notes (52 MB).
  - **plugins**: 6 notes and 11 trusted community plugins: Excalidraw, Dataview, Tasks, Kanban, Omnisearch, Templater, Calendar, Outliner, Style Settings, Periodic Notes, Reading Time.
- Startup timing: temporary `eprintln!` trace points in Rust plus `invoke`-forwarded marks from JS, all relative to the start of `lifecycle::run()`. The instrumentation was removed before commit; it does not ship.
- Memory: `footprint -p <pid>` for the app process and its `com.apple.WebKit.WebContent` process.
- Leaks and per-plugin cost: Chromium (Playwright) running the real `src/index.html` with a stubbed `__TAURI__` backend. These measure the frontend only, not WKWebView.
- Each startup row is 3 runs; cold means the startup snapshot and `.jasper/cache` were deleted first.

## Startup timeline (1k vault, cold, after `4297fac`)

The traced run below is the one closest to the median. The snapshot gate (`fe51e38`) shortens the `plugins` bar further for vaults without plugins; that build was not traced, so it is not shown.

```mermaid
gantt
    title Jasper cold start, 1,000-note vault (ms from process start)
    dateFormat x
    axisFormat %S.%L
    tickInterval 50millisecond

    section Rust
    Tauri builder, window + webview      :r1, 0, 149
    setup + reconcile + main.show        :r2, 149, 157
    open_vault (switch_to, warm)         :r3, 311, 316
    index build (1,000 files)            :crit, r4, 315, 384

    section Webview
    navigation until page load starts    :w1, 157, 192
    purify.min.js                        :w2, 201, 202
    cm-editor.bundle.js (820 KB)         :crit, w3, 202, 269
    turndown, moment, js-yaml, lucide    :w4, 269, 275
    app scripts until DOMContentLoaded   :w5, 275, 300

    section Boot (JS)
    startup snapshot check               :j1, 302, 311
    tree + config + workspace applied    :j2, 316, 328
    plugins (snapshot wait + enable)     :j3, 328, 417
    rest of boot handler                 :j4, 417, 428
```

Where the time goes before the vault opens, in every vault size:

| Phase | ms | Notes |
|---|---|---|
| `run()` start to `setup` | 135 to 149 | Tauri builder, plugins, window and WKWebView creation. |
| Navigation to first script | about 45 | WebContent process and page load. |
| Vendor scripts | 65 to 70 | `cm-editor.bundle.js` alone is 60 to 67 ms (already minified). |
| App scripts to `DOMContentLoaded` | about 25 | 157 classic `<script>` tags. |
| `open_vault` to `bootOpenVault` done | about 15 | Tree, vault config and workspace. |

## Boot critical path, before and after the `LinkIndex` fix

Before `4297fac`, `_bootPlugins` asked for the metadata snapshot, which waited behind `recompute_links` holding the cache write lock. So "boot done" tracked "index done".

```mermaid
gantt
    title Boot tail, 1,000-note vault, cold (ms from process start)
    dateFormat x
    axisFormat %S.%L
    tickInterval 100millisecond

    section Before 4297fac
    page + open_vault        :b1, 0, 312
    index build              :crit, b2, 300, 1024
    plugins (waits on index) :crit, b3, 312, 1053
    boot done                :milestone, b4, 1062, 1062

    section After 4297fac
    page + open_vault        :a1, 0, 328
    index build              :a2, 315, 384
    plugins                  :a3, 328, 417
    boot done                :milestone, a4, 428, 428
```

| Vault | Boot done, before | Boot done, after | Index ready, before | Index ready, after |
|---|---|---|---|---|
| 1k | 1,058 to 1,073 ms | 413 to 430 ms | 1,019 to 1,034 ms | 369 to 461 ms |
| 10k | 455 to 460 ms | 444 to 451 ms | never (stopped at 90 s, 99% CPU) | 932 to 941 ms (2.0 s on the first, file-cache-cold run) |
| plugins | 670 to 760 ms | 713 to 750 ms | 279 to 302 ms | 290 to 318 ms |

On the 10k vault the snapshot read slipped in between index chunks, so boot finished early with a partial snapshot. That is why its boot time did not change.

## Index scale (link recompute)

`MetadataCache::build` plus one `recompute_links`, scratch probe:

| Notes | Before (debug build) | After (release build) |
|---|---|---|
| 500 | 1.4 s | 85 ms |
| 1,000 | 5.1 s | 163 ms |
| 2,000 | 19.5 s | 327 ms |
| 4,000 | 75.4 s | 668 ms |

The two columns are different build profiles, so compare their shape, not the ratio: before quadruples per doubling (quadratic), after doubles (linear). `sample` of the before build showed `recompute_links`, then `resolve_target`, then `norm` / `to_nfc`, which normalized every vault path once per link.

## Vault engine: index, search, rename

Rerun it with (notes, then runs per operation; the vault is generated from a fixed seed in a temporary folder):

```bash
cargo run --release -p jasper --example vault_bench -- 4000 7
```

Measured on 2027-01-01, same machine as above, macOS 27.3.1. "Before" is the same benchmark on `17b6fa2`, "after" is `cdfa896`. The two ran in turns, twice each with 5 runs; the cells hold the medians in ms, which differed by less than 4% between the two rounds except for the one-note reindex.

| Operation | 1k before | 1k after | 4k before | 4k after | 10k before | 10k after |
|---|---|---|---|---|---|---|
| Full index | 37 | 15 | 157 | 59 | 410 | 151 |
| Search, common word | 27 | 8.8 | 114 | 32 | 301 | 79 |
| Search, rare word | 22 | 8.2 | 92 | 31 | 246 | 77 |
| Search, two words | 27 | 8.7 | 111 | 32 | 296 | 78 |
| Search, no match | 22 | 8.3 | 92 | 31 | 248 | 77 |
| Rename of a linked note | 37 | 42 | 146 | 167 | 384 | 427 |
| Reindex of one note | under 1 | under 1 | 1.9 | 1.9 | 4.6 to 6.2 | 4.7 |

- Index and search read the files on up to 8 threads now. Search also folds each word and each note once, not per line.
- The rename is 11 to 15% slower because it does more: it finds Markdown and relative links too, and compares each file with what it read before it writes.
- "Full index" includes Markdown links after the change, about twice as many links in this vault.
- The files were in the disk cache. A first search after a restart also waits for the disk.

## Memory

### Plugin metadata snapshot size

JSON size of `get_vault_metadata_snapshot`:

| Vault | Total | `files` | of which `sections` | of which `links` | `resolvedLinks` | `fileStats` |
|---|---|---|---|---|---|---|
| 1k | 3.0 MB | 2.7 MB | 1.2 MB | 0.86 MB | 0.19 MB | 0.09 MB |
| 10k | 30.4 MB | 27.5 MB | 12.2 MB | 8.7 MB | 2.0 MB | 0.89 MB |

### Process footprint, snapshot gate A/B (`fe51e38`)

Same commit, built twice: with and without the two JS gates. Measured 10 s after launch, 2 runs each.

| Vault | App before | App after | Page before | Page after |
|---|---|---|---|---|
| 1k | 49 to 59 MB | 41 to 42 MB | 72 MB | 63 MB |
| 10k | 151 to 152 MB | 108 to 109 MB | 143 to 144 MB | 66 MB |
| plugins | 50 to 51 MB | 50 MB | 171 to 172 MB | 171 to 172 MB |

The plugin vault is unchanged on purpose: its plugins need the snapshot.

### Process footprint across the `LinkIndex` fix

Measured 4 s after the index finished, or after boot when it never did:

| Vault | App before | App after | Page before | Page after |
|---|---|---|---|---|
| 1k | 59 to 61 MB | 51 to 60 MB | 95 to 96 MB | 91 to 92 MB |
| 10k | 99 to 104 MB | 151 to 152 MB | 70 to 81 MB | 138 to 165 MB |
| plugins | 50 to 52 MB | 49 to 51 MB | 227 to 240 MB | 228 to 239 MB |

The 10k rise after the fix is not a regression in `LinkIndex`. Before it, the index never finished, so the index-ready snapshot was never fetched. Once indexing worked, the 30 MB snapshot arrived, which `fe51e38` then gated.

### Page memory by vault size (Chromium, after boot)

| Vault | JS heap | DOM nodes | File tree elements |
|---|---|---|---|
| 1k | 5.3 MB | 2,949 | 60 |
| 10k | 7.3 MB | 2,949 | 60 |

The file tree renders collapsed folders only, so it is not a memory factor at 10k notes.

### Tab open/close leak harness (Chromium)

Each cycle opens 20 notes in new tabs and closes them; forced GC before each sample.

| Build | DOM nodes per cycle | Listeners per cycle | Heap per cycle |
|---|---|---|---|
| Before `97a114c` | +2,184 | +601 | +1.5 MB |
| Listener fix only | +455 | +30 | not recorded |
| `97a114c` (both fixes) | 0 (flat at 2,853) | 0 (flat at 87) | about +0.025 MB, steady |
| `b1e5fb6` | 0 | 0 | about +0.008 MB, levelling off |

Heap over 40 cycles: 7.50 to 8.52 MB before `b1e5fb6`, 7.56 to 7.88 MB after. The remainder is mostly compiled code (V8 caches). Before `b1e5fb6`, `document[styleSet].modules` held 616 style modules after 15 cycles, with about 360 CSS rule strings added per cycle. The `cm-lifecycle-headless` fixture measured 171 to 201 CSS rules over five editors before the fix, and no change after.

### Per-plugin cost (Chromium, each plugin loaded alone)

Load is the time from `read_trusted_plugin_main` to the loader's "loaded" log (eval plus `onload`). Measured before plugin code became a script (`prepare_trusted_plugin`). Heap is after forced GC; the no-plugin baseline is 5.1 MB.

| Plugin | Load | Heap added |
|---|---|---|
| Excalidraw | 62 to 67 ms | 45.6 MB |
| Omnisearch | 35 to 44 ms | 5.7 MB |
| Tasks | 24 to 27 ms | 8.4 MB |
| Dataview | 21 to 25 ms | 15.5 MB |
| Kanban | 18 to 22 ms | 7.0 MB |
| Templater | 8 to 17 ms | 2.2 MB |
| Calendar | 4 to 5 ms | 4.2 MB |
| Style Settings | 4 to 5 ms | 0.9 MB |
| Periodic Notes | 4 to 5 ms | 1.0 MB |
| Outliner | 2 to 3 ms | 2.1 MB |
| Reading Time | 0 to 1 ms | 0.1 MB |
| All 11 | 191 to 214 ms | 92.6 MB |

Most of this is the plugins' own data (Excalidraw unpacks a compressed library at load). The loader itself adds about 0.1 MB per plugin. The real app took about 370 ms for the same 11 plugins (WKWebView, not V8). A roughly 90 ms long task right after the plugins load was not traced.

## Not measured

- Hands-on click-through in the real app after these fixes. The display was asleep during the session, so the window could not be captured.
- Leak behaviour in WKWebView. The leak numbers are Chromium with a stubbed backend.
- Startup time after `fe51e38`.
- What happens before `lifecycle::run()` starts (dyld, process launch).
