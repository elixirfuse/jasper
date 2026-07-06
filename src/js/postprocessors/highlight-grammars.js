/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/highlight-grammars.js
   esbuild entry for src/vendor/highlight.bundle.js (§8 line 333).

   This file exists ONLY to be bundled. It imports the ESM-only @lezer
   grammars + classHighlighter and hangs them off a single global
   (window.__JasperHighlight) that the eager stub (postprocessors/highlight.js)
   reads. The stub lazy-injects this bundle as a <script> on the first
   non-mermaid code fence — mirroring how mermaid.js injects mermaid.min.js —
   so users who never open a code fence pay zero parse cost at boot.

   Build: `npm run build:highlight`. The bundle's only side effect is
   assigning the global; it registers no post-processor and touches no DOM.
   ═══════════════════════════════════════════════════════ */

'use strict';

import { parser as jsParser } from '@lezer/javascript';
import { parser as cssParser } from '@lezer/css';
import { parser as htmlParser } from '@lezer/html';
import { classHighlighter, highlightTree } from '@lezer/highlight';

// `classHighlighter` is itself the Highlighter (the return value of
// tagHighlighter(...)), NOT a factory — assign it, never call it.
// `parsers` is keyed by canonical grammar name; the stub folds language
// aliases (ts→javascript, scss→css, svg→html, …) onto these three.
globalThis.__JasperHighlight = {
  parsers: {
    javascript: jsParser,
    css: cssParser,
    html: htmlParser,
  },
  classHighlighter,
  highlightTree,
};
