/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/pdf.js
   PDF embed renderer (§8 line 328 / EH-0004; TODO.md §8 PDF.js Sandboxing).

   Registered at script-load time via registerPostProcessor (see
   postprocessors.js), same contract as mermaid.js/highlight.js/mathjax.js:
   the registry gates on the selector, so a reading view with no PDF embed
   never even calls into this file's run(), and pdfjs.min.mjs never loads.

   Selector: `![[file.pdf]]` embeds render through the SAME generic
   `<img src="…">` path every embed uses (parse/render.rs::emit_link — there
   is no per-extension branch there), so a resolved PDF embed reaches the DOM
   as `<img src="…jasper-vault://…/file.pdf">` after reading_view.js's
   _rewriteMediaSrcs rewrite. Matching on the `.pdf` file extension (not a
   dedicated tag/class) works today without a backend change and keeps
   working if the backend later swaps in a more specific wrapper element, as
   long as the `src` extension is preserved.

   Vendored bundle: src/vendor/pdfjs.min.mjs + pdfjs.worker.min.mjs (pdfjs-dist
   "legacy"-free core build — build/pdf.mjs + build/pdf.worker.mjs, NOT the
   web/pdf_viewer.mjs interactive viewer). Unlike pele.min.js (an IIFE
   global-exposing bundle injected as a classic <script>), the vendored pdfjs
   files are genuine ES modules (`export{...}` — see pdfjs.min.mjs's tail), so
   they're loaded via dynamic `import()` of an absolute URL rather than a
   <script> tag; GlobalWorkerOptions.workerSrc is likewise set to an absolute
   URL so pdf.js's internal `new Worker(workerSrc, {type:"module"})` resolves
   it regardless of the importing module's own location.

   Security (§8 PDF.js sandboxing — scripting/forms/external-nav disabled):
   only the core pdfjs library is vendored, never web/pdf_viewer.mjs. The core
   library has no PDFScriptingManager/AnnotationLayer of its own — embedded
   PDF JavaScript is never evaluated (there's nothing here that would invoke
   it), AcroForm fields are never made interactive (renderInteractiveForms is
   a viewer-only concept), and `/URI` link-annotation click handlers are never
   wired up (that's the viewer's AnnotationLayer too). This file renders each
   page by rasterizing its content stream straight to a plain <canvas> via
   `page.render({canvasContext, viewport})` and stops there — no annotation
   layer, no text layer, no interactivity of any kind. `isEvalSupported:
   false` is passed to getDocument as an additional defensive default (it
   disables an internal eval() micro-optimization pdf.js otherwise uses for
   certain font/glyph paths — unrelated to embedded-PDF JavaScript, which was
   already inert per the above).

   Known limitation (flag for the live-runtime manual check, EH-0004 card):
   getDocument({ url }) fetches PDF bytes via the page's fetch/XHR stack,
   which is subject to the CSP `connect-src` directive. `connect-src` in
   tauri.conf.json is deliberately `'self' ipc: http://ipc.localhost` — it
   does NOT include `jasper-vault:` (see reading_view.js's _rewriteMediaSrcs
   doc comment: that scheme is scoped to img-src/media-src, i.e.
   native resource loads, not JS-initiated fetch). If that turns out to block
   the byte fetch in the live Tauri webview, the failure degrades gracefully
   (see the catch block below — the original <img> is left in place, same
   contract as mermaid's failed-load path) rather than crashing the reading
   view; fixing it for real would mean adding a byte-returning Tauri command
   the frontend reaches over IPC (already CSP-allowed) instead of fetch, which
   is a backend change outside this file's scope.
   ═══════════════════════════════════════════════════════ */

'use strict';

// The selector is the registry's lazy-load gate (see postprocessors.js):
// querySelectorAll returns 0 matches for reading views with no PDF embed, and
// runPostProcessors skips this processor (and its dynamic import) entirely.
// Case-insensitive `i` flag so `FILE.PDF`/`file.Pdf` embeds still match.
const _PDF_SELECTOR = 'img[src$=".pdf" i]';

// Cached promise for the pdfjs.min.mjs dynamic import. Null until the first
// _processPdfEmbeds call kicks it off; concurrent/subsequent calls await the
// same promise so multiple reading-view injects coalesce on one module load
// instead of importing it N times (dynamic import() itself already caches by
// URL, but caching the promise here also lets us configure
// GlobalWorkerOptions exactly once).
let _pdfjsLoadPromise = null;

// Register at load time. registerPostProcessor rejects duplicate names, so
// this file being loaded twice is a safe no-op rather than a double
// registration.
registerPostProcessor({
  name: 'pdf',
  selector: _PDF_SELECTOR,
  // sortOrder 100 = the default slot, matching mermaid/highlight/mathjax.
  sortOrder: 100,
  run: _processPdfEmbeds,
});

// Entry point. The registry has already confirmed at least one PDF embed
// exists inside `containerEl`. Defensive re-query inside (cheap: the matches
// are live in the same subtree) so the processor is also callable standalone
// in tests, mirroring mermaid.js's _processMermaid.
async function _processPdfEmbeds(containerEl) {
  if (!containerEl || !containerEl.isConnected) return;
  const nodes = Array.from(containerEl.querySelectorAll(_PDF_SELECTOR));
  if (nodes.length === 0) return;

  let pdfjsLib;
  try {
    pdfjsLib = await _ensurePdfjsLoaded();
  } catch (_err) {
    // Bundle failed to load (missing vendor file, CSP block, network error).
    // Leave every matched <img> as-is — the user sees a broken-image icon,
    // not a blank/crashed reading view. Same degradation contract as
    // mermaid's _ensureMermaidLoaded rejection path.
    return;
  }

  for (const node of nodes) {
    // Re-check liveness per node: the reading view may have re-rendered
    // while we awaited the (up-to-10s first) load, detaching nodes captured
    // before the await.
    if (!node.isConnected) continue;
    await _renderPdfEmbed(node, pdfjsLib);
  }
}

// Render `imgEl`'s target PDF's first page into a <canvas>, replacing the
// <img> node in place on success. Failures of any kind (missing file, fetch
// blocked, corrupt PDF, render error) leave the original <img> untouched —
// degraded but not crashed, matching every other post-processor's contract.
async function _renderPdfEmbed(imgEl, pdfjsLib) {
  const src = imgEl.getAttribute('src');
  if (!src) return;
  const canvas = await _pdfFirstPageCanvas(src, pdfjsLib);
  if (canvas && imgEl.isConnected) imgEl.replaceWith(canvas);
}

// Rasterize page 1 of the PDF at `src` into a detached <canvas>, or resolve
// null on any failure. Shared by the reading-view sweep above and the editing
// view's PDF embed widget (live-preview/widgets_media.js via
// window._renderPdfPreview), so both get the same sandboxing.
async function _pdfFirstPageCanvas(src, pdfjsLib) {
  let loadingTask = null;
  try {
    // See the module doc comment: `url` fetches bytes via the page's
    // fetch/XHR stack, which the CSP connect-src directive governs. This is
    // the one part of the pipeline that can't be exercised headless (no
    // network/CSP-enforcing runtime here) — flagged as the EH-0004 card's
    // manual live-runtime residual.
    loadingTask = pdfjsLib.getDocument({ url: src, isEvalSupported: false });
    const doc = await loadingTask.promise;
    const page = await doc.getPage(1);
    const MAX_PDF_DIM = 4096;
    const MAX_PDF_PIXELS = 16 * 1024 * 1024;
    const baseVp = page.getViewport({ scale: 1 });
    if (!(baseVp.width > 0) || !(baseVp.height > 0)) return null;
    const maxDimScale = Math.min(1.5, MAX_PDF_DIM / baseVp.width, MAX_PDF_DIM / baseVp.height);
    const maxAreaScale = Math.sqrt(MAX_PDF_PIXELS / (baseVp.width * baseVp.height));
    const scale = Math.min(maxDimScale, maxAreaScale);
    if (!(scale > 0) || !Number.isFinite(scale)) return null;
    const viewport = page.getViewport({ scale });

    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.min(MAX_PDF_DIM, Math.floor(viewport.width)));
    canvas.height = Math.max(1, Math.min(MAX_PDF_DIM, Math.floor(viewport.height)));
    canvas.className = 'pdf-embed-canvas';
    // Sensible default so a full-resolution page canvas never overflows a
    // narrow reading pane; proportional scaling comes for free since only
    // the CSS box shrinks, not the canvas's intrinsic pixel dimensions.
    canvas.style.maxWidth = '100%';
    canvas.style.height = 'auto';

    const ctx = canvas.getContext('2d');
    if (!ctx) return null; // canvas 2D context unavailable
    // No annotationMode/renderInteractiveForms option is passed: this call
    // rasterizes page content only. There is no AnnotationLayer step here at
    // all, which is what keeps forms non-interactive and hyperlinks
    // non-navigable (see the module doc comment's Security section).
    await page.render({ canvasContext: ctx, viewport }).promise;
    return canvas;
  } catch (_err) {
    // Degrade: callers keep their fallback rather than throwing.
    return null;
  } finally {
    // Ends the document's web worker, which otherwise runs (and keeps the
    // parsed file) until the app quits. Not awaited: destroy() waits for the
    // worker to answer, and a crashed one would hold back the drawn page.
    try { Promise.resolve(loadingTask?.destroy?.()).catch(() => {}); } catch (_) { /* already gone */ }
  }
}

// Editing-view entry point: lazy-loads pdf.js on first use, then renders.
window._renderPdfPreview = async function _renderPdfPreview(src) {
  if (typeof src !== 'string' || !src) return null;
  let pdfjsLib;
  try {
    pdfjsLib = await _ensurePdfjsLoaded();
  } catch (_err) {
    return null;
  }
  return _pdfFirstPageCanvas(src, pdfjsLib);
};

// Dynamically import vendor/pdfjs.min.mjs the first time it's needed, and
// cache the in-flight promise so concurrent callers await the same load.
// Resolves relative to document.baseURI (not this script's own URL) up
// front into an absolute URL string — dynamic import()'s relative-specifier
// resolution is otherwise anchored to the IMPORTING SCRIPT's location (this
// file, src/js/postprocessors/pdf.js), not the document, which would
// resolve a bare 'vendor/pdfjs.min.mjs' to the wrong directory. Passing an
// already-absolute URL sidesteps that ambiguity entirely.
function _ensurePdfjsLoaded() {
  if (_pdfjsLoadPromise) return _pdfjsLoadPromise;

  const moduleUrl = new URL('vendor/pdfjs.min.mjs', document.baseURI).href;
  const workerUrl = new URL('vendor/pdfjs.worker.min.mjs', document.baseURI).href;

  _pdfjsLoadPromise = import(moduleUrl)
    .then((mod) => {
      // pdf.js's PDFWorker constructs `new Worker(workerSrc, {type:
      // "module"})` internally when GlobalWorkerOptions.workerSrc is set —
      // same-origin ('self') script/worker load, unaffected by the
      // connect-src caveat above (that only governs JS-initiated
      // fetch/XHR, not native Worker construction).
      mod.GlobalWorkerOptions.workerSrc = workerUrl;
      return mod;
    })
    .catch((err) => {
      // Clear the cache so a future PDF-embed encounter (e.g. after a
      // transient failure) retries the import rather than staying rejected
      // forever, mirroring mermaid's _ensureMermaidLoaded cache-clear.
      _pdfjsLoadPromise = null;
      throw err;
    });
  return _pdfjsLoadPromise;
}
