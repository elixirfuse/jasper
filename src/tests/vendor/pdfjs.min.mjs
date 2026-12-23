/* ═══════════════════════════════════════════════════════
   JASPER — src/tests/vendor/pdfjs.min.mjs
   Headless-test-only STUB of pdfjs-dist's core ESM entry point.

   This is NOT the real pdfjs-dist bundle — the real one lives at
   src/vendor/pdfjs.min.mjs (vendored for the live app, see EH-0004 card
   bite 2) and is several hundred KB. This file exists purely so
   reading-view-headless.spec.js can drive
   src/js/postprocessors/pdf.js's dynamic import() + <canvas> render path
   without fetching a real PDF's bytes or shipping the real bundle into the
   test fixture tree. Mirrors how the mathjax test intercepts the vendor
   <script> injection — same "stub the vendor surface, exercise the real
   glue code" contract, just via ESM import() instead of a <script> tag.

   Import resolution: pdf.js's _ensurePdfjsLoaded() resolves the specifier
   'vendor/pdfjs.min.mjs' against `document.baseURI` (the *importing
   document's* URL, not the importing script's), which for this test page
   (served at .../tests/reading-view-headless.html by playwright.config.cjs's
   `--directory src` static server) lands on .../tests/vendor/pdfjs.min.mjs —
   this file, not src/vendor/pdfjs.min.mjs.
   ═══════════════════════════════════════════════════════ */

'use strict';

export const GlobalWorkerOptions = { workerSrc: '' };

// Exposed on window so the headless test can assert the postprocessor
// actually drove the pdf.js API surface (not merely that a <canvas>
// happened to appear for some unrelated reason).
if (typeof window !== 'undefined') {
  window.__pdfStub = window.__pdfStub || { getDocumentCalls: 0, lastUrl: null };
}

// Minimal fake of pdfjs's getDocument({url}).promise -> doc.getPage(1) ->
// page.getViewport/page.render chain that src/js/postprocessors/pdf.js
// actually calls. Resolves immediately (no real network fetch, no real PDF
// parsing) and marks the target <canvas> so the test can confirm
// page.render() was reached.
export function getDocument(opts) {
  if (typeof window !== 'undefined') {
    window.__pdfStub.getDocumentCalls++;
    window.__pdfStub.lastUrl = opts && opts.url;
  }
  return {
    promise: Promise.resolve({
      getPage() {
        return Promise.resolve({
          getViewport({ scale }) {
            const s = scale || 1;
            return { width: 120 * s, height: 160 * s };
          },
          render({ canvasContext }) {
            if (window.__pdfStub.failRender) return { promise: Promise.reject(new Error('bad page')) };
            if (canvasContext && canvasContext.canvas) {
              canvasContext.canvas.setAttribute('data-test-pdf-rendered', 'true');
            }
            return { promise: Promise.resolve() };
          },
        });
      },
    }),
    // Ends the document's worker in the real library.
    destroy() {
      window.__pdfStub.destroyCalls = (window.__pdfStub.destroyCalls || 0) + 1;
      return Promise.resolve();
    },
  };
}
