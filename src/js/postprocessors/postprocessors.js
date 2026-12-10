/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors.js
   Lazy-loaded embed post-processor registry (§8 line 328).

   The reading view renders backend-sanitized HTML into the DOM, then mutates
   it in place (see _rewriteMediaSrcs in reading_view.js). This module is the
   same shape of hook: a sweep that runs after every reading-view inject and
   gives registered processors a chance to transform fenced code / embeds
   client-side — e.g. mermaid turns <pre><code class="language-mermaid"> into
   inline <svg> diagrams. Each processor owns its own selector + lazy-load
   behaviour; the registry is intentionally dumb.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Sorted registry of { name, selector, sortOrder, run }. sortOrder is ascending
// (lower runs first); default 100 leaves room for both pre-render (e.g. a
// future code-highlighter that needs the original text) and post-render (e.g.
// a processor that rewrites mermaid SVG attributes) without renumbering.
//
// The array is mutated in place by registerPostProcessor; callers must never
// hold a reference to it.
const _postProcessors = [];

// Register a post-processor. Called by feature modules at script-load time
// (e.g. src/js/postprocessors/mermaid.js). Duplicate `name`s are rejected so a
// script loaded twice can't double-register — defensive against a future
// settings-panel "enable mermaid" toggle that re-runs registration.
function registerPostProcessor(proc) {
  if (!proc || typeof proc.run !== 'function') return;
  if (typeof proc.selector !== 'string' || proc.selector.length === 0) return;
  const name = proc.name || '(anonymous)';
  if (_postProcessors.some(p => p.name === name)) return;
  _postProcessors.push({
    name,
    selector: proc.selector,
    sortOrder: typeof proc.sortOrder === 'number' ? proc.sortOrder : 100,
    run: proc.run,
  });
  // Keep the array sorted by sortOrder so runPostProcessors can iterate in
  // registration-and-order without re-sorting on every reading-view inject.
  _postProcessors.sort((a, b) => a.sortOrder - b.sortOrder);
}

// Run every registered processor whose selector matches anything inside
// `containerEl`. Each processor's run() is called ONCE per container with the
// whole subtree — the processor decides how to fan out across its own matches
// (e.g. mermaid.js loads its bundle once, then renders every match in one
// pass). Returns a Promise; reading_view.js awaits it after
// _rewriteMediaSrcs so the post-processor sweep sees the same sanitized DOM.
//
// Failure isolation: a throw inside one processor's run() is logged to console
// but does NOT abort the rest of the sweep — a broken mermaid diagram must not
// prevent a future code-highlighter from running, nor blank the reading view.
async function runPostProcessors(containerEl, sourcePath) {
  if (!containerEl) return;
  // Snapshot the array so a processor registering another mid-flight can't
  // mutate the iteration (no processor does this today, but the headless
  // test's _resetPostProcessors hook is the same concern inverted).
  const snapshot = _postProcessors.slice();
  for (const proc of snapshot) {
    // Skip the whole processor if nothing matches — this is the lazy-load
    // gate. A reading view with no ```mermaid fence never even calls into
    // mermaid.js's _processMermaid, so pele.min.js never loads.
    let matches;
    try {
      matches = containerEl.querySelectorAll(proc.selector);
    } catch (_e) {
      // An invalid selector (future processor bug) skips just that processor.
      continue;
    }
    if (matches.length === 0) continue;
    try {
      await proc.run(containerEl);
    } catch (err) {
      // console.warn rather than console.error so a flaky third-party
      // processor doesn't look like a Jasper bug in DevTools. The reading
      // view is already in the DOM with its pre-transform content, so the
      // user sees raw fence text — degraded but not blank.
      console.warn('[postprocessors] ' + proc.name + ' threw:', err);
    }
  }
  await _runPluginPostProcessors(containerEl, sourcePath);
}

// Community-plugin processors (Plugin.registerMarkdownPostProcessor /
// registerMarkdownCodeBlockProcessor) run last, on the same sanitized DOM the
// built-ins saw. Plugins are per-device trusted code, so they get the live
// container like in Obsidian. Same failure isolation as the built-ins.
async function _runPluginPostProcessors(containerEl, sourcePath) {
  const list = window.__pluginApp?.markdownPostProcessors;
  if (!Array.isArray(list) || list.length === 0) return;
  const ctx = {
    sourcePath: sourcePath || containerEl.dataset?.path || '',
    docId: '',
    frontmatter: null,
    addChild() {},
    getSectionInfo() { return null; },
  };
  for (const fn of list.slice()) {
    try {
      await fn(containerEl, ctx);
    } catch (err) {
      console.warn('[postprocessors] plugin post-processor threw:', err);
    }
  }
}

// Test-only hook: clear the registry so headless assertions can register
// fresh stubs without interference from mermaid.js's at-load registration.
// Underscore-prefixed to signal "not part of the public surface" — the
// underscore isn't enforced, it's a convention.
function _resetPostProcessors() {
  _postProcessors.length = 0;
}
