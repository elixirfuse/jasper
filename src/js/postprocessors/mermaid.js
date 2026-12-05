/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/mermaid.js
   Mermaid diagram renderer (§8 line 328, first concrete post-processor).

   Registered at script-load time via registerPostProcessor (see
   postprocessors.js). The registry gates on the selector — if a reading view
   has no ```mermaid fence, _processMermaid is never even called, and
   pele.min.js never loads. That's the lazy-load contract.

   Renderer: Pele (src/vendor/pele.min.js, obsidianmd/pele 1.13.0 IIFE
   build, MIT), a synchronous zero-dependency Mermaid-syntax renderer. It
   replaced the 3.5 MB mermaid.js bundle: ~5x smaller, and its SVG reads
   colors/fonts from --pele-* CSS variables (mapped to Jasper tokens in
   reading-view CSS), so theme/scheme/accent switches restyle diagrams
   without a re-render. The bundle defines `var pele` (a global) once the
   <script> loads. Loaded on first mermaid-fence encounter by injecting a
   <script> tag into <head> and awaiting its onload.

   Security: the SVG is built client-side AFTER DOMPurify already ran on the
   reading-view HTML, so it is routed through DOMPurify again via Pele's
   `sanitize` hook (SVG profile). `links:false`/`images:false` keep diagram
   source from adding clickable hrefs or remote image loads (same posture
   as mermaid's old securityLevel:'strict' default). Pele escapes diagram
   text in labels and in its own error box. Pele renders synchronously on
   the UI thread; its default source/output/edge limits bound the work.
   ═══════════════════════════════════════════════════════ */

'use strict';

// The selector is the registry's gate: querySelectorAll returns 0 matches for
// reading views with no mermaid fence, and runPostProcessors skips the
// processor entirely. language-mermaid is the class pulldown-cmark emits for
// a ```mermaid info string (verified: ammonia keeps `class` on <code>, so it
// survives the backend sanitize; DOMPurify defaults don't strip classes).
const _MERMAID_SELECTOR = 'pre > code.language-mermaid';

// Cached promise for the pele.min.js load. Null until the first
// _processMermaid call kicks off the <script> injection; subsequent calls
// await the same promise so concurrent reading-view injects coalesce on one
// load instead of injecting N <script> tags.
let _mermaidLoadPromise = null;

// Per-container Pele mount handles so ResizeObservers / pan-zoom listeners
// are torn down before a reading-view re-render or exit.
const _mountedDiagrams = new WeakMap();

function _cleanupMermaidDiagrams(containerEl) {
  if (!containerEl) return;
  const handles = _mountedDiagrams.get(containerEl);
  if (!handles) return;
  _mountedDiagrams.delete(containerEl);
  for (const h of handles) {
    try {
      if (h && typeof h.destroy === 'function') h.destroy();
    } catch (_) {}
  }
}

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

// Pele hands its SVG string to this hook instead of setting innerHTML
// itself. SVG profile only; `role` is re-allowed because Pele uses it for
// accessibility (role="img") and DOMPurify's SVG profile drops it.
function _sanitizeDiagramSvg(svg) {
  return DOMPurify.sanitize(svg, {
    USE_PROFILES: { svg: true, svgFilters: true },
    ADD_ATTR: ['role'],
    RETURN_DOM_FRAGMENT: true,
  });
}

// Entry point. The registry has already confirmed at least one
// `pre > code.language-mermaid` exists inside `containerEl`, so the lazy-load
// cost is paid here. Defensive re-query inside (cheap: the matches are live
// in the same subtree) so the processor is also callable standalone in tests.
async function _processMermaid(containerEl) {
  try {
    await _ensureMermaidLoaded();
  } catch (err) {
    // Bundle failed to load (missing vendor file, CSP block). Leave the fence
    // as plain code: the user sees the diagram source, not a blank panel.
    return;
  }

  if (typeof window.pele !== 'object' || window.pele === null || typeof window.pele.mount !== 'function') {
    // Bundle loaded but the global contract is broken (corrupt download,
    // wrong file vendored). Same degradation: leave source visible.
    return;
  }
  // Without DOMPurify, refuse to render rather than insert unsanitized SVG.
  if (typeof DOMPurify === 'undefined') return;

  // Query the nodes AFTER the (up-to-10s first) load, not before: the reading
  // view may have re-rendered while we awaited, detaching any nodes captured
  // earlier. Bail if the container itself is no longer in the document, else
  // we would render SVGs into orphaned nodes the user never sees.
  if (!containerEl || !containerEl.isConnected) return;
  _cleanupMermaidDiagrams(containerEl);
  const nodes = containerEl.querySelectorAll(_MERMAID_SELECTOR);
  if (nodes.length === 0) return;

  const handles = [];
  for (const code of nodes) {
    const pre = code.parentElement;
    const host = document.createElement('div');
    host.className = 'mermaid-diagram';
    pre.replaceWith(host);
    // mount() is synchronous: it renders (or fails) before returning, and
    // keeps a resize observer so the layout adapts to the pane width.
    const handle = window.pele.mount(host, code.textContent, {
      links: false,
      images: false,
      sanitize: _sanitizeDiagramSvg,
      onError: () => {
        // Pele already drew its own escaped error box inside `host`. Put the
        // source back above it so the user can see what to fix.
        host.classList.add('mermaid-diagram-error');
        host.before(pre);
      },
    });
    if (handle) handles.push(handle);
  }
  if (handles.length > 0) _mountedDiagrams.set(containerEl, handles);
}

// Inject vendor/pele.min.js as a <script> in <head> the first time it's
// needed, and cache the in-flight promise so concurrent callers wait on the
// same load. Rejects on error/timeout so _processMermaid can degrade cleanly.
function _ensureMermaidLoaded() {
  // Fast path: a prior load succeeded, or the host page already had pele
  // (e.g. a test fixture stub).
  if (typeof window.pele === 'object' && window.pele !== null) {
    return Promise.resolve();
  }
  if (_mermaidLoadPromise) return _mermaidLoadPromise;

  _mermaidLoadPromise = new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = 'vendor/pele.min.js';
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
      ok ? resolve() : reject(new Error('pele.min.js failed to load'));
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
