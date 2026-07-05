// Jasper HTML→Markdown converter — turndown + GFM plugin wrapper.
//
// Used by the CM6 paste handler (cm-editor.js) to translate pasted HTML
// (e.g. a rich selection copied from a browser) into clean Markdown before
// inserting it into the editor buffer. GFM rules add strikethrough, tables,
// and task-list handling on top of turndown's base rules (EH-0011 §8).
//
// Bundled by esbuild into src/vendor/turndown-gfm.bundle.js (build-free at
// runtime). Exposes a single global `JasperTurndown` with one method,
// `htmlToMarkdown(html)` — the bundle's global-name flag maps the default
// export below onto window.JasperTurndown.
//
// The TurndownService is constructed lazily on first call (and cached), so
// loading this bundle at page start costs nothing beyond the parse; the GFM
// rules and the service itself only come into being when the user actually
// pastes HTML. This keeps the boot path free of work that most sessions never
// need.

import TurndownService from "turndown";
import * as turndownPluginGfm from "turndown-plugin-gfm";

// Lazily-constructed, module-scoped cache. turndown rule registration is
// idempotent but not free, so a single long-lived service per page is both
// cheaper and avoids double-registering GFM rules if htmlToMarkdown is called
// twice. Stays null until the first paste.
let _service = null;

function _getService() {
  if (_service) return _service;
  const svc = new TurndownService({
    headingStyle: "atx",
    codeBlockStyle: "fenced",
    bulletListMarker: "-",
    emDelimiter: "*",
    strongDelimiter: "**",
    linkStyle: "inlined",
  });
  // GFM adds tables, strikethrough, taskListItems, and a few minor fixes on
  // top of turndown's stock rules. Registered once; turndown-plugin-gfm is
  // safe to install repeatedly but we only do so on the first construction.
  svc.use(turndownPluginGfm.gfm);
  _service = svc;
  return svc;
}

/**
 * Convert an HTML fragment string to GitHub-flavoured Markdown.
 *
 * @param {string} html  HTML from `clipboardData.getData('text/html')`.
 * @returns {string} Markdown text suitable for editor insertion.
 */
function htmlToMarkdown(html) {
  if (!html) return "";
  return _getService().turndown(html);
}

export { htmlToMarkdown };
export default { htmlToMarkdown };
