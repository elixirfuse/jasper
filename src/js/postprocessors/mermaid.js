/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/mermaid.js
   Mermaid diagram renderer (§8 line 328, first concrete post-processor).

   Registered at script-load time via registerPostProcessor (see
   postprocessors.js). The registry gates on the selector — if a reading view
   has no ```mermaid fence, _processMermaid is never even called, and
   mermaid.min.js never loads. That's the lazy-load contract.

   Vendored bundle: src/vendor/mermaid.min.js (mermaid 11.x IIFE build). The
   bundle ends with `globalThis["mermaid"] = ...default`, so it exposes
   `window.mermaid.run` / `.initialize` as globals once the <script> loads.
   Loaded on first mermaid-fence encounter by injecting a <script> tag into
   <head> and awaiting its onload — matches the "lazy-constructed" precedent
   turndown-gfm.bundle.js already uses (constructed on first paste, not at
   page load).

   Security: mermaid generates inline <svg> client-side into the LIVE DOM,
   AFTER DOMPurify already ran at innerHTML time. The SVG never passes
   through either sanitizer as a string — it's the same DOM-mutation-after-
   sanitize pattern _rewriteMediaSrcs uses. Mermaid's own renderer is the
   trust boundary here; it doesn't execute arbitrary JS from diagram source
   (graph LR / sequenceDiagram etc. are parsed DSLs, not eval'd).
   ═══════════════════════════════════════════════════════ */

'use strict';

// The selector is the registry's gate: querySelectorAll returns 0 matches for
// reading views with no mermaid fence, and runPostProcessors skips the
// processor entirely. language-mermaid is the class pulldown-cmark emits for
// a ```mermaid info string (verified: ammonia keeps `class` on <code>, so it
// survives the backend sanitize; DOMPurify defaults don't strip classes).
const _MERMAID_SELECTOR = 'pre > code.language-mermaid';

// Cached promise for the mermaid.min.js load. Null until the first
// _processMermaid call kicks off the <script> injection; subsequent calls
// await the same promise so concurrent reading-view injects coalesce on one
// load instead of injecting N <script> tags.
let _mermaidLoadPromise = null;

// Module-scope flag so initialize() is called exactly once per page load
// after the bundle finishes. Mermaid's defaults are fine for now (default
// theme); a future appearance-settings card can read state.vaultConfig and
// call mermaid.initialize again with a theme override.
let _mermaidInitialized = false;

// Register at load time. registerPostProcessor rejects duplicate names, so
// this file being loaded twice (e.g. by a settings toggle that re-injects
// scripts) is a safe no-op rather than a double-registered processor.
registerPostProcessor({
  name: 'mermaid',
  selector: _MERMAID_SELECTOR,
  // sortOrder 100 = the default slot. Lower-priority processors (e.g. a future
  // raw-text rewriter) would use < 100; post-mermaid processors (e.g. an
  // SVG-attribute sanitizer) would use > 100.
  sortOrder: 100,
  run: _processMermaid,
});

// Entry point. The registry has already confirmed at least one
// `pre > code.language-mermaid` exists inside `containerEl`, so the lazy-load
// cost is paid here. Defensive re-query inside (cheap: the matches are live
// in the same subtree) so the processor is also callable standalone in tests.
async function _processMermaid(containerEl) {
  try {
    await _ensureMermaidLoaded();
  } catch (err) {
    // Bundle failed to load (missing vendor file, CSP block, network error
    // for a future CDN build). Leave the fence as plain code — the user sees
    // the diagram source, not a blank panel. Logged once via the load
    // promise's rejection, no need to re-log per fence.
    return;
  }

  if (typeof window.mermaid !== 'object' || typeof window.mermaid.run !== 'function') {
    // Bundle loaded but the global contract is broken (corrupt download,
    // wrong file vendored). Same degradation: leave source visible.
    return;
  }

  // Query the nodes AFTER the (up-to-10s first) load, not before: the reading
  // view may have re-rendered while we awaited, detaching any nodes captured
  // earlier. Bail if the container itself is no longer in the document, else
  // mermaid.run would render SVGs into orphaned nodes the user never sees.
  if (!containerEl || !containerEl.isConnected) return;
  const nodes = containerEl.querySelectorAll(_MERMAID_SELECTOR);
  if (nodes.length === 0) return;

  if (!_mermaidInitialized) {
    try {
      // startOnLoad:false — we call run() explicitly with the matched nodes
      // so mermaid doesn't double-scan the whole document on initialize.
      window.mermaid.initialize({ startOnLoad: false });
      _mermaidInitialized = true;
    } catch (_e) {
      // initialize throwing shouldn't block run(); some mermaid builds
      // no-op initialize() and only honour options passed to run().
    }
  }

  // Mermaid 11's run({ nodes }) reads each <code>'s textContent, parses it as
  // a diagram DSL, and replaces the <pre><code> in place with an <svg>.
  // Per-fence errors are rendered as mermaid's own error placeholder inside
  // that fence (mermaid catches syntax errors internally) — only an
  // unexpected throw from run() itself lands in the registry's outer
  // try/catch (registered in postprocessors.js, logged via console.warn).
  await window.mermaid.run({ nodes: Array.from(nodes) });
}

// Inject vendor/mermaid.min.js as a <script> in <head> the first time it's
// needed, and cache the in-flight promise so concurrent callers wait on the
// same load. Rejects on error/timeout so _processMermaid can degrade cleanly.
function _ensureMermaidLoaded() {
  // Fast path: a prior load succeeded, or the host page already had mermaid
  // (e.g. a future build that puts it in index.html unconditionally).
  if (typeof window.mermaid === 'object' && window.mermaid !== null) {
    return Promise.resolve();
  }
  if (_mermaidLoadPromise) return _mermaidLoadPromise;

  _mermaidLoadPromise = new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = 'vendor/mermaid.min.js';
    // async=false so document order is deterministic if another vendor
    // script is ever injected alongside; the load is already deferred (this
    // function only runs on first mermaid-fence encounter, well after page
    // load), so synchronous-feeling execution here is fine.
    script.async = false;
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      // Cache cleanup so a future reload attempt isn't blocked by a stale
      // promise after a transient failure.
      if (!ok) _mermaidLoadPromise = null;
      ok ? resolve() : reject(new Error('mermaid.min.js failed to load'));
    };
    script.onload = () => finish(true);
    script.onerror = () => finish(false);
    // 10s timeout — a slow disk or a future CDN fetch shouldn't hang the
    // reading view forever. On timeout the promise rejects, the load
    // promise clears, and a subsequent fence encounter re-attempts.
    setTimeout(() => finish(false), 10000);
    document.head.appendChild(script);
  });
  return _mermaidLoadPromise;
}
