/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/highlight.js
   Reading-view code-fence syntax highlighting (§8 line 333).

   The second concrete post-processor (after mermaid.js). Targets
   `pre > code[class*="language-"]` blocks left by pulldown-cmark and wraps
   token runs in `<span class="tok-*">` using @lezer/highlight's canonical
   `classHighlighter`, which emits the same stable class set CodeMirror's
   default theme uses (tok-keyword, tok-string, …). The CSS in
   styles/layout.css paints those classes; no HighlightStyle.define needed.

   Lazy-load (mirrors mermaid.js): this plain <script> is loaded eagerly at
   boot and does nothing but register the processor. The heavy part — the
   ESM-only @lezer grammars — lives in src/vendor/highlight.bundle.js
   (built from highlight-grammars.js via `npm run build:highlight`), injected
   as a <script> on the FIRST non-mermaid code fence. Users who never open a
   code fence pay zero grammar-parse cost at boot. The bundle exposes its
   grammars on window.__JasperHighlight.

   Security: this reads the <code>'s textContent (already entity-escaped by
   ammonia/DOMPurify upstream), runs a Lezer parser over it, and re-inserts
   token runs as <span> children via innerHTML. Each slice is re-escaped with
   _escapeHtml before wrapping so a fence containing a literal "<" cannot
   break out of its span. The <code> is never given attacker-controlled
   innerHTML verbatim — only escaped token text.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Selector is the registry's lazy-load gate: querySelectorAll returns 0
// matches for reading views with no fenced code, and runPostProcessors skips
// the processor entirely. `*=` (not `^=`) because pulldown-cmark may emit
// multiple classes on the <code>; ammonia keeps `class` so the `language-X`
// token survives both sanitizers (verified for mermaid). `:not(.language-mermaid)`
// keeps the gate honest: without it a mermaid-only reading view matches
// (`language-mermaid` contains `language-`) and needlessly injects the grammar
// bundle, defeating the "zero cost unless a non-mermaid fence is opened"
// contract. mermaid.js owns that fence; the in-loop guard below is belt-and-
// suspenders for a fence that carries both language-mermaid and another class.
const _HIGHLIGHT_SELECTOR = 'pre > code[class*="language-"]:not(.language-mermaid)';

// Language alias → canonical grammar key in __JasperHighlight.parsers. Capped
// to the three grammars the bundle ships (js/css/html) — adding python/rust
// means adding those @lezer/* packages to highlight-grammars.js. Aliases fold
// common info-string variants onto the same parser. `mermaid` is intentionally
// absent: mermaid.js owns that fence.
const _LANG_ALIAS = {
  javascript: 'javascript',
  js: 'javascript',
  jsx: 'javascript',
  typescript: 'javascript',
  ts: 'javascript',
  tsx: 'javascript',
  json: 'javascript',
  css: 'css',
  scss: 'css',
  less: 'css',
  html: 'html',
  htm: 'html',
  xml: 'html',
  svg: 'html',
  vue: 'html',
};

// Cached promise for the grammar-bundle load. Null until the first fence kicks
// off the <script> injection; subsequent calls await the same promise so
// concurrent reading-view injects coalesce on one load.
let _highlightLoadPromise = null;

// Register at load time. sortOrder 50 < mermaid's 100 so this runs first; the
// selector's :not(.language-mermaid) excludes the mermaid fence, so the two
// never touch the same node — the ordering is convention, not load-bearing.
registerPostProcessor({
  name: 'highlight',
  selector: _HIGHLIGHT_SELECTOR,
  sortOrder: 50,
  run: _processHighlight,
});

// Inject vendor/highlight.bundle.js as a <script> in <head> the first time a
// code fence needs it, caching the in-flight promise so concurrent callers
// wait on the same load. Rejects on error/timeout so _processHighlight can
// degrade cleanly (fence stays plain text). Mirrors mermaid's
// _ensureMermaidLoaded, including the fast path for a pre-installed global
// (used by the headless fixture, which loads the real bundle up front).
function _ensureHighlightLoaded() {
  if (window.__JasperHighlight) return Promise.resolve();
  if (_highlightLoadPromise) return _highlightLoadPromise;

  _highlightLoadPromise = new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = 'vendor/highlight.bundle.js';
    script.async = false;
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      // Clear the cache on failure so a later fence can re-attempt.
      if (!ok) _highlightLoadPromise = null;
      ok ? resolve() : reject(new Error('highlight.bundle.js failed to load'));
    };
    script.onload = () => finish(true);
    script.onerror = () => finish(false);
    setTimeout(() => finish(false), 10000);
    document.head.appendChild(script);
  });
  return _highlightLoadPromise;
}

// Entry point. The registry has already confirmed at least one matched <code>
// exists inside `containerEl`. Loads the grammar bundle (once), then wraps
// tokens. Per-node try/catch so a malformed fence leaves that fence as plain
// text and the rest of the sweep continues.
async function _processHighlight(containerEl) {
  if (!containerEl || !containerEl.isConnected) return;
  try {
    await _ensureHighlightLoaded();
  } catch (_e) {
    // Bundle failed to load (missing vendor file, CSP block). Leave fences as
    // plain code — the registry's outer catch logs; degraded, not blank.
    return;
  }
  const hl = window.__JasperHighlight;
  if (!hl || typeof hl.highlightTree !== 'function') return;
  // The reading view may have re-rendered while we awaited the load, detaching
  // the container. Bail rather than wrap tokens into orphaned nodes.
  if (!containerEl.isConnected) return;

  const nodes = Array.from(containerEl.querySelectorAll(_HIGHLIGHT_SELECTOR));
  for (const code of nodes) {
    // Belt-and-suspenders: never touch a fence mermaid already claimed.
    if (code.classList.contains('language-mermaid')) continue;

    const parser = _parserFor(code, hl);
    if (!parser) continue; // unknown language → leave as plain text

    // Idempotency guard: a previous sweep may have wrapped tokens already
    // (e.g. toggleReadingView ran twice). Re-parsing span-wrapped textContent
    // would mangle it. Skip any <code> with a tok-* descendant.
    if (code.querySelector('span[class*="tok-"]')) continue;

    try {
      _highlightNode(code, parser, hl);
    } catch (_e) {
      // Parser threw (malformed input, grammar bug). Leave the fence as plain
      // text — degraded but not blank, same shape as mermaid's fail path.
    }
  }
}

// Resolve the Lezer parser for a <code> based on its `language-X` class.
// Returns undefined for unknown languages (caller leaves them untouched).
// pulldown-cmark emits lowercase info strings verbatim; lowercase the lookup.
function _parserFor(code, hl) {
  for (const cls of code.classList) {
    if (cls.startsWith('language-')) {
      const lang = cls.slice('language-'.length).toLowerCase();
      if (lang === 'mermaid') return null; // never claim mermaid
      const key = _LANG_ALIAS[lang];
      if (key && hl.parsers[key]) return hl.parsers[key];
    }
  }
  return null;
}

// Parse the <code>'s text and rewrite its innerHTML with token spans.
// `highlightTree` calls emit(from, to, classes) in position order; ranges with
// no class are gap-filled below as plain (escaped) text.
function _highlightNode(code, parser, hl) {
  // textContent already reflects post-sanitize text (ammonia/DOMPurify turned
  // any literal "<" into "&lt;", read back as "<"). Parsing that is correct.
  const text = code.textContent;
  if (!text) return;

  const tree = parser.parse(text);
  let out = '';
  let pos = 0;
  // `classes` is a space-separated string of tok-* names; empty means "no
  // styling for this range" → emit as plain text.
  hl.highlightTree(tree, hl.classHighlighter, (from, to, classes) => {
    if (from > pos) {
      out += _escapeHtml(text.slice(pos, from));
    }
    const piece = _escapeHtml(text.slice(from, to));
    out += classes ? '<span class="' + classes + '">' + piece + '</span>' : piece;
    pos = to;
  });
  if (pos < text.length) {
    out += _escapeHtml(text.slice(pos));
  }
  if (out) code.innerHTML = out;
}

// _escapeHtml is defined in file_tree.js, which loads before this file in both
// index.html and the headless fixtures. Mirroring the same global dependency
// reading_view.js / properties.js already rely on keeps one escaper for all
// untrusted vault text (AGENTS.md).
