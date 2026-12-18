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

const _rvPluginChildren = new WeakMap();

function _unloadPluginPostProcessorChildren(containerEl) {
  const children = _rvPluginChildren.get(containerEl);
  if (!children) return;
  _rvPluginChildren.delete(containerEl);
  for (const child of children.reverse()) {
    try { child?.unload?.(); } catch (_) {}
  }
}

function _lookupSectionText(sourcePath, containerEl) {
  if (typeof containerEl?._sourceText === 'string') return containerEl._sourceText;
  if (typeof state !== 'undefined' && state?.workspace?.root && typeof getAllLeafIds === 'function') {
    for (const lid of getAllLeafIds(state.workspace.root)) {
      const leaf = findNodeById(state.workspace.root, lid);
      const tab = leaf?.tabs?.find(t => t.path === sourcePath && typeof t.content === 'string');
      if (tab) return tab.content;
    }
  }
  return null;
}

// Community-plugin processors (Plugin.registerMarkdownPostProcessor /
// registerMarkdownCodeBlockProcessor) run last, on the same sanitized DOM the
// built-ins saw. Plugins are per-device trusted code, so they get the live
// container like in Obsidian. Same failure isolation as the built-ins.
// opts.codeBlockLanguage: run only the code-block processor(s) for that
// language (a Live Preview widget renders one fence, not a whole note).
// opts.sectionInfo: () => {text, lineStart, lineEnd} for that one block.
async function _runPluginPostProcessors(containerEl, sourcePath, opts) {
  _unloadPluginPostProcessorChildren(containerEl);
  let list = window.__pluginApp?.markdownPostProcessors;
  if (!Array.isArray(list) || list.length === 0) return;
  const onlyLang = opts?.codeBlockLanguage;
  if (onlyLang != null) list = list.filter(fn => fn && fn.codeBlockLanguage === onlyLang);

  const path = sourcePath || containerEl.dataset?.path || '';
  const cache = path ? window.__pluginApp?.metadataCache?.getCache?.(path) : null;
  const rawText = _lookupSectionText(path, containerEl);
  const trackedChildren = [];
  _rvPluginChildren.set(containerEl, trackedChildren);

  const ordered = list
    .map((entry, idx) => (typeof entry === 'function'
      ? { fn: entry, sortOrder: typeof entry.sortOrder === 'number' ? entry.sortOrder : 0, idx }
      : { fn: entry?.fn, sortOrder: typeof entry?.sortOrder === 'number' ? entry.sortOrder : 0, idx }))
    .filter(e => typeof e.fn === 'function')
    .sort((a, b) => a.sortOrder - b.sortOrder || a.idx - b.idx);

  const ctx = {
    sourcePath: path,
    docId: '',
    frontmatter: cache?.frontmatter || null,
    addChild(child) {
      if (child) {
        trackedChildren.push(child);
        try { child.load?.(); } catch (_) {}
      }
      return child;
    },
    getSectionInfo(el) {
      if (typeof opts?.sectionInfo === 'function') return opts.sectionInfo(el);
      const sections = (cache?.sections || []).filter(s => s.type !== 'yaml');
      if (!sections.length || rawText == null) return null;
      let sec = null;
      if (el && el.className && /\bblock-language-/.test(el.className)) {
        const codeSecs = sections.filter(s => s.type === 'code');
        const domBlocks = Array.from(containerEl.querySelectorAll('pre, div[class*="block-language-"]'));
        const idx = domBlocks.indexOf(el);
        if (idx >= 0 && codeSecs[idx]) sec = codeSecs[idx];
      }
      if (!sec && el) {
        let top = el;
        while (top && top.parentElement && top.parentElement !== containerEl) {
          top = top.parentElement;
        }
        const idx = Array.from(containerEl.children).indexOf(top);
        if (idx >= 0 && sections[idx]) sec = sections[idx];
      }
      if (!sec) return null;
      return {
        text: rawText,
        lineStart: sec.position.start.line,
        lineEnd: sec.position.end.line,
      };
    },
  };
  for (const item of ordered) {
    try {
      await item.fn(containerEl, ctx);
    } catch (err) {
      console.warn('[postprocessors] plugin post-processor threw:', err);
    }
  }
}

// Languages that have a plugin code-block processor (plugins.js tags each
// registerMarkdownCodeBlockProcessor wrapper with codeBlockLanguage).
window._pluginCodeBlockLanguages = function _pluginCodeBlockLanguages() {
  const out = new Set();
  for (const fn of window.__pluginApp?.markdownPostProcessors || []) {
    if (fn && typeof fn.codeBlockLanguage === 'string') out.add(fn.codeBlockLanguage);
  }
  return out;
};

// Live Preview widget body (editor/live-preview PluginCodeBlockWidget). The
// fence source goes in as text, exactly as the reading view's sanitized
// <pre><code class="language-x"> arrives, and the same processor wrapper
// replaces it. Plugin output is trusted plugin code, as in the reading view;
// `.cm-lp-plugin-block` is in the rendered-content guard (core/events.js).
window._renderPluginCodeBlock = function _renderPluginCodeBlock(host, lang, code, sourcePath, sectionInfo) {
  if (!host) return Promise.resolve();
  const pre = document.createElement('pre');
  const codeEl = document.createElement('code');
  codeEl.className = 'language-' + lang;
  codeEl.textContent = String(code ?? '');
  pre.appendChild(codeEl);
  host.replaceChildren(pre);
  return _runPluginPostProcessors(host, sourcePath || '', { codeBlockLanguage: lang, sectionInfo });
};

// Widget destroyed (cursor entered the block, block deleted, editor closed):
// unload the MarkdownRenderChild components the processor added.
window._unloadPluginCodeBlock = function _unloadPluginCodeBlock(host) {
  if (host) _unloadPluginPostProcessorChildren(host);
};

// Test-only hook: clear the registry so headless assertions can register
// fresh stubs without interference from mermaid.js's at-load registration.
// Underscore-prefixed to signal "not part of the public surface" — the
// underscore isn't enforced, it's a convention.
function _resetPostProcessors() {
  _postProcessors.length = 0;
}
