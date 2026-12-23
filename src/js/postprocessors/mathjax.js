/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/mathjax.js
   MathJax TeX math renderer (§8 line 328, MathJax deferred follow-up).

   Registered at script-load time via registerPostProcessor (see
   postprocessors.js), same lazy-load contract as mermaid.js: a reading view
   with no `$...$`/`$$...$$` math never even calls into _processMathJax, so
   mathjax.min.js never loads.

   Backend contract: parse/render.rs turns on pulldown-cmark's ENABLE_MATH
   flag, which emits `<span class="math math-inline">TEX</span>` for
   `$...$` and `<span class="math math-display">TEX</span>` for `$$...$$`
   — note the `$`/`$$` delimiters themselves are STRIPPED, only the raw TeX
   source is left inside the span. The selector below is the registry's gate.

   Vendored bundle: src/vendor/mathjax.min.js (MathJax v3.2.2 `tex-chtml-full`
   es5 combined component: every TeX package preloaded, so nothing is
   lazy-fetched at typeset time). It does NOT inline its CHTML web fonts: the
   @font-face rules point at `<fontURL>/MathJax_*.woff`. Those 22 files are
   vendored in src/vendor/mathjax-fonts/woff-v2/ and `chtml.fontURL` below
   names that folder. Without them MathJax resolves its default
   `vendor/output/chtml/fonts/woff-v2/`, tauri://localhost answers a missing
   asset with index.html (not a 404), and every MJX face ends in `error` or
   stuck in `loading`: math falls back to system fonts and the page holds
   pending font loads. The CSP allows no remote `font-src`, so a CDN is not an
   option. Same "self-initializing IIFE, configure window.MathJax before the
   <script> loads" contract mermaid.js documents for its own bundle.

   §8 MathJax Protocol Lockdown: the `html` extension's macros — `\href`,
   `\class`, `\style`, `\cssId`, `\data` — can emit an attacker-controlled URL
   (`<a href>`) or inline CSS into the reading-view DOM, so untrusted note TeX
   must not reach their real implementations. `tex.autoload.html: []` does NOT
   achieve this: the vendored `tex-chtml-full` combined component PRELOADS
   `AllPackages` (the `html` package is already loaded at startup), and
   `autoload` only gates packages that would otherwise be lazily loaded on
   first use — a preloaded package is never routed through autoload, so the
   dangerous macros stay live. The effective lockdown is instead a set of
   USER MACRO OVERRIDES (`tex.macros` below): MathJax resolves a user-defined
   macro ahead of a package-defined command of the same name, so redefining
   `\href`/`\style`/`\class`/`\cssId`/`\data` to expand to only their content
   argument (`{#2}`) strips the attribute-injecting behavior while still
   rendering the visible text/math. Each of these html-package macros has the
   shape `\cmd{attr}{content}` (2 args, content = arg 2), so all map to
   `['{#2}', 2]`. The now-redundant `autoload.html: []` is kept as
   defence-in-depth (harmless, and correct if a future non-preloading bundle
   is vendored) but is NOT what closes the hole.
   ═══════════════════════════════════════════════════════ */

'use strict';

// The selector is the registry's gate: querySelectorAll returns 0 matches for
// reading views with no inline/display math, and runPostProcessors skips the
// processor entirely. `.math` alone would match both variants (pulldown-cmark
// always emits it alongside `math-inline`/`math-display`), but both classes
// are listed explicitly to document exactly what render.rs emits.
const _MATH_SELECTOR = '.math.math-inline, .math.math-display';

// Cached promise for the mathjax.min.js load. Null until the first
// _processMathJax call kicks off the <script> injection; subsequent calls
// await the same promise so concurrent reading-view injects coalesce on one
// load instead of injecting N <script> tags.
let _mathJaxLoadPromise = null;

// Register at load time. registerPostProcessor rejects duplicate names, so
// this file being loaded twice is a safe no-op rather than a
// double-registered processor.
registerPostProcessor({
  name: 'mathjax',
  selector: _MATH_SELECTOR,
  // sortOrder 100 = the default slot, same as mermaid — the two processors'
  // selectors never overlap (different fence/span shapes) so ordering
  // between them doesn't matter.
  sortOrder: 100,
  run: _processMathJax,
});

// Entry point. The registry has already confirmed at least one
// `.math.math-inline`/`.math.math-display` span exists inside `containerEl`,
// so the lazy-load cost is paid here. Defensive re-query inside (cheap: the
// matches are live in the same subtree) so the processor is also callable
// standalone in tests.
async function _processMathJax(containerEl) {
  try {
    await _ensureMathJaxLoaded();
  } catch (err) {
    // Bundle failed to load (missing vendor file, CSP block). Leave the
    // span as plain text — the user sees the raw TeX source, not a blank
    // panel. Logged once via the load promise's rejection, no need to
    // re-log per span.
    return;
  }

  if (typeof window.MathJax !== 'object' || typeof window.MathJax.typesetPromise !== 'function') {
    // Bundle loaded but the global contract is broken (corrupt download,
    // wrong file vendored, or startup hasn't finished registering the
    // convenience API yet). Same degradation: leave source visible.
    return;
  }

  // Query the nodes AFTER the (up-to-10s first) load, not before: the reading
  // view may have re-rendered while we awaited, detaching any nodes captured
  // earlier. Bail if the container itself is no longer in the document.
  if (!containerEl || !containerEl.isConnected) return;
  const nodes = containerEl.querySelectorAll(_MATH_SELECTOR);
  if (nodes.length === 0) return;

  // MathJax's typesetPromise scans its target elements for TEXT matching its
  // configured delimiters — it does not treat an element's existing
  // textContent as already-extracted TeX. render.rs stripped the `$`/`$$`
  // delimiters, so they're re-added here (MathJax's default TeX config:
  // inline = `\( \)`, display = `\[ \]`) immediately before typesetting.
  // MathJax replaces the delimited text with its rendered `<mjx-container>`
  // in place, so the wrapping `<span class="math ...">` survives untouched.
  const toTypeset = [];
  for (const node of nodes) {
    const tex = node.textContent;
    const display = node.classList.contains('math-display');
    node.textContent = display ? '\\[' + tex + '\\]' : '\\(' + tex + '\\)';
    toTypeset.push(node);
  }

  // Per-span errors (bad TeX) are rendered as MathJax's own inline error
  // node (MathJax catches TeX parse errors internally) — only an unexpected
  // throw from typesetPromise itself lands in the registry's outer
  // try/catch (registered in postprocessors.js, logged via console.warn).
  await window.MathJax.typesetPromise(toTypeset);
  // Drop MathJax's list of these formulas (it serves the menu, which is off);
  // it kept every node ever rendered. The rendered output stays.
  window.MathJax.typesetClear?.(toTypeset);

  // Belt-and-suspenders over the §8 macro-override lockdown above. MathJax
  // injects its rendered nodes AFTER _sanitizeHtml already ran on the reading
  // view (reading_view.js sanitizes, THEN runs post-processors), so this
  // output never passes back through DOMPurify. If the macro overrides ever
  // fail to take precedence on a MathJax version bump, a `\href{javascript:…}`
  // would emit a live `<a href>` in the tauri://localhost origin (full IPC).
  // Sweep the just-typeset subtrees and neutralize the JS-execution vectors
  // directly. We can't blanket-DOMPurify here (it would strip MathJax's own
  // <mjx-*> custom elements and CHTML inline styles), so target only the
  // dangerous constructs: event-handler attrs and non-safe-scheme URL attrs.
  for (const node of toTypeset) {
    _neutralizeMathJaxOutput(node);
  }
}

// Only these schemes are allowed on href/src/xlink:href inside typeset math.
// Anything else (javascript:, data:, vbscript:, …) is stripped. Kept in sync
// with the reading view's link posture: real math links are rare and always
// http(s)/mailto; the lockdown's intent is that `\href` produces no anchor at
// all, so stripping an unexpected one is correct, not lossy.
//
// A bare `/` is a same-origin path, but `//host/…` is protocol-relative: it
// resolves against the app origin's scheme (`tauri://host/…`), so the lookahead
// rejects the second slash.
const _MATH_SAFE_URL = /^(?:https?:|mailto:|tel:|#|(?!\/\/)\/)/i;

// Strip `on*` handlers and dangerous-scheme URL attributes from a typeset
// MathJax subtree. Does NOT remove elements or touch `style`/`class`/`id`
// (CHTML positioning relies on inline styles; class/id/data injection is
// inert without a JS-execution sink). Defense-in-depth for the macro lockdown.
function _neutralizeMathJaxOutput(rootNode) {
  if (!rootNode || typeof rootNode.querySelectorAll !== 'function') return;
  const els = [rootNode, ...rootNode.querySelectorAll('*')];
  for (const el of els) {
    if (!el.attributes) continue;
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (name.startsWith('on')) {
        el.removeAttribute(attr.name);
        continue;
      }
      if (name === 'href' || name === 'src' || name === 'xlink:href') {
        const val = (attr.value || '').replace(/[\u0000-\u0020]+/g, '');
        if (val && !_MATH_SAFE_URL.test(val)) {
          el.removeAttribute(attr.name);
        }
      }
    }
  }
}

// Inject vendor/mathjax.min.js as a <script> in <head> the first time it's
// needed, and cache the in-flight promise so concurrent callers wait on the
// same load. Rejects on error/timeout so _processMathJax can degrade cleanly.
function _ensureMathJaxLoaded() {
  // Fast path: a prior load succeeded, or the host page already had MathJax.
  if (typeof window.MathJax === 'object' && window.MathJax !== null && window.MathJax.typesetPromise) {
    return Promise.resolve();
  }
  if (_mathJaxLoadPromise) return _mathJaxLoadPromise;

  // window.MathJax must be assigned BEFORE the bundle's <script> loads: the
  // vendored `tex-chtml-full` build is a self-initializing IIFE that reads
  // this object as its config the moment it finishes executing (same
  // ordering constraint mermaid.js's initialize() call follows, just at
  // script-load time instead of first-run time). Only set it if nothing else
  // has already configured MathJax (defensive against a future
  // settings-panel override landing before this runs).
  if (typeof window.MathJax !== 'object' || window.MathJax === null) {
    window.MathJax = {
      tex: {
        // §8 Protocol Lockdown — the REAL guard. tex-chtml-full preloads
        // AllPackages, so autoload cannot disable the already-loaded `html`
        // package; user macros DO take precedence over package commands, so
        // override the five attribute-injecting html macros to expand to only
        // their content argument (`{#2}`, arg 2 of the `\cmd{attr}{content}`
        // shape). This drops the `<a href>`/inline-CSS emission while still
        // rendering the visible content. See the module doc comment above.
        macros: {
          href: ['{#2}', 2], // \href{url}{text}   -> text
          style: ['{#2}', 2], // \style{css}{math}  -> math
          class: ['{#2}', 2], // \class{name}{math} -> math
          cssId: ['{#2}', 2], // \cssId{id}{math}   -> math
          data: ['{#2}', 2], // \data{attrs}{math} -> math
          // `bbox` is preloaded in tex-chtml-full and accepts arbitrary CSS
          // declarations in its optional `[...]` argument; strip the options.
          bbox: ['{#2}', 2, ''], // \bbox[css]{math} -> math
        },
        // Redundant defence-in-depth (autoload can't gate a preloaded
        // package); kept in case a future non-preloading bundle is vendored.
        autoload: { html: [] },
        // MathJax keeps every \label for the whole session, so the second
        // render of a note was a "multiply defined" error.
        ignoreDuplicateLabels: true,
      },
      chtml: {
        // Local woff-v2 fonts (see the module doc comment). Resolved against
        // the document URL, the app root, for the main and floating windows.
        fontURL: 'vendor/mathjax-fonts/woff-v2',
      },
      options: {
        // No page-wide context menu on rendered formulas — this is a
        // read-only reading view, not an interactive math document.
        enableMenu: false,
      },
      startup: {
        // We call typesetPromise explicitly on just the matched nodes;
        // disable MathJax's own default whole-document typeset on load so
        // it doesn't redundantly re-scan (and doesn't run before our nodes
        // have their delimiters re-added).
        typeset: false,
      },
    };
  }

  _mathJaxLoadPromise = new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = 'vendor/mathjax.min.js';
    // async=false — same rationale as mermaid.js: deterministic document
    // order if another vendor script is ever injected alongside, and this
    // only runs well after page load so synchronous-feeling execution here
    // costs nothing.
    script.async = false;
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      // Cache cleanup so a future reload attempt isn't blocked by a stale
      // promise after a transient failure.
      if (!ok) _mathJaxLoadPromise = null;
      ok ? resolve() : reject(new Error('mathjax.min.js failed to load'));
    };
    script.onload = () => finish(true);
    script.onerror = () => finish(false);
    // 10s timeout — a slow disk shouldn't hang the reading view forever. On
    // timeout the promise rejects, the load promise clears, and a
    // subsequent math-fence encounter re-attempts.
    setTimeout(() => finish(false), 10000);
    document.head.appendChild(script);
  });
  return _mathJaxLoadPromise;
}
