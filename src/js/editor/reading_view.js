/* ═══════════════════════════════════════════════════════
   JASPER UI — reading_view.js
   Reading-view rendering and markdown toggle helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// DOMPurify config: the backend's ammonia allowlist (parse.rs) keeps the
// media tags embeds need (`audio`, `video`, `source`); the frontend sanitizer
// must agree, or DOMPurify strips what ammonia allowed and embeds vanish at
// the innerHTML sink. `img` is in DOMPurify's defaults already; the three
// media tags are not, so they're added here. ADD_TAGS (vs ALLOWED_TAGS)
// extends the defaults rather than replacing them — we still want <p>, <h1>,
// <a>, <table>, etc. Both sanitizers allowing the same tags is the
// defense-in-depth contract (§8): if one drifts, the other still holds.
const _DOMPURIFY_MEDIA_CONFIG = {
  ADD_TAGS: ['audio', 'video', 'source'],
  // Forbid autoplay so a synced note can't auto-play media on open. DOMPurify
  // already strips on* event handlers by default; this adds the one media
  // attribute that is both dangerous (noise/autoplay) and otherwise permitted.
  // Keeps the "both sanitizers agree" contract explicit about attributes, not
  // just tags (§8 defense-in-depth).
  FORBID_ATTR: ['autoplay'],
  // DOMPurify's default URI allowlist plus `jasper:`/`obsidian:` deep links
  // (the backend's ammonia pass allows the same two). Clicks on them are
  // intercepted and validated by deep_link.js -> handle_deep_link.
  ALLOWED_URI_REGEXP: /^(?:(?:(?:f|ht)tps?|mailto|tel|callto|sms|cid|xmpp|matrix|jasper|obsidian):|[^a-z]|[a-z+.\-]+(?:[^a-z+.\-:]|$))/i,
  // data-* allowlist — mirrors the backend's ammonia config (parse/render.rs).
  // The ONLY data-* attributes that survive are the five the renderer itself
  // emits. DOMPurify passes every data-* attribute by default and never looks
  // at the value ("it's always URI safe"), and the app's delegated
  // [data-action] click handler (events.js) turns a surviving data-action into
  // an app command — so a note's raw `<span data-action="create-base">` could
  // drive the app on click. That is the CVE-2026-104077 shape: an attribute the
  // sanitizer passes because it is "just data", promoted by a consumer into an
  // action. ALLOW_DATA_ATTR: false turns off the blanket pass, ADD_ATTR
  // re-admits the five by name, and ADD_URI_SAFE_ATTR keeps their values exempt
  // from the URI check, as they were before.
  // By NAME only: DOMPurify has no per-tag attribute form, so the five also
  // survive on other tags here (ammonia is the layer that scopes each to its
  // tag). That is fine: this pass only ever re-sanitizes output ammonia has
  // already tag-scoped, and nothing promotes these five into a URL, a frame or
  // a command (`data-wikilink` is a hover-preview lookup in page_preview.js;
  // the rest, `data-task` included, are CSS hooks). Do not add a consumer that does.
  ALLOW_DATA_ATTR: false,
  ADD_ATTR: ['data-wikilink', 'data-embed', 'data-callout', 'data-callout-fold', 'data-task'],
  ADD_URI_SAFE_ATTR: ['data-wikilink', 'data-embed', 'data-callout', 'data-callout-fold', 'data-task'],
};

// ── Reading-view helpers ──────────────────────────────────
// Show an inert reading-view div with the rendered HTML for `tab`.
// Creates the div on first use; subsequent calls just update its innerHTML.
// The editor body is hidden but kept in the DOM so raw content is preserved.
//
// XSS: the backend already runs ammonia over the rendered markdown (parse.rs);
// this re-sanitizes with DOMPurify right before the innerHTML assignment as
// defense-in-depth (§8). Cache stores the raw backend HTML so the sanitize
// pass runs on every inject — never trust a cached, pre-sanitized string.
//
// Media embeds (§3/§8): after sanitization, vault-relative `src`/`href`
// attributes on img/audio/video/source are rewritten to `jasper-vault://`
// URLs by _rewriteMediaSrcs (async — awaits the prefix cache). The rewrite
// runs on every inject from the RAW cached HTML, never bakes the rewritten
// URL back into the cache, so a session-token change or mtime update takes
// effect on the next toggle.
async function _showReadingView(tab, leafId) {
  const editorBody = _leafEl(leafId, 'editor-body');
  if (editorBody) editorBody.classList.add('hidden');
  // Reading view renders HTML, not an editable editor — tear down CM6.
  const saved = unmountEditor(leafId);

  const editorContent = _leafEl(leafId, 'editor-content');
  let rv = editorContent ? editorContent.querySelector('.reading-view-body') : null;
  if (!rv && editorContent) {
    rv = document.createElement('div');
    rv.className = 'reading-view-body';
    editorContent.appendChild(rv);
  }
  if (!rv) return;
  rv.classList.remove('hidden');
  // The pane's .reading-view-body is reused across its tabs, so isConnected
  // stays true after a switch to another note. A render still awaiting
  // transclusion / media rewrite then ran its post-processors (plugins get
  // `tab.path` as sourcePath) over the NEXT note's DOM. Each render takes a
  // token; any await it resumes from with a newer token stops there.
  const token = (rv._renderToken || 0) + 1;
  rv._renderToken = token;
  const current = () => rv._renderToken === token && rv.isConnected;
  const dir = window.JasperEditor?.noteDirection?.(tab.content || '', state.vaultConfig?.rtl_content);
  if (dir) rv.dir = dir;
  else rv.removeAttribute('dir');

  // Use cached rendered HTML when available; otherwise fetch from backend.
  if (tab._renderedHtml != null) {
    if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(rv);
    rv.innerHTML = _sanitizeHtml(tab._renderedHtml);
    await _transcludeNotes(rv);
    if (!current()) return;
    await _rewriteMediaSrcs(rv);
    // Post-processor sweep (§8 line 328): runs after sanitize + media-src
    // rewrite, on every inject from the RAW cached HTML — same contract as
    // _rewriteMediaSrcs. The registry gates on selectors; reading views with
    // no ```mermaid fence skip mermaid.js entirely (zero load cost).
    // Skip if another render took the pane during the awaits (tab switch).
    if (!current()) return;
    await runPostProcessors(rv, tab.path);
    if (current()) _scrollReadingSubpath(tab, leafId);
    return;
  }

  rv.innerHTML = '<p class="reading-view-loading">Rendering…</p>';
  try {
    // render_markdown reads the file, so the save unmountEditor just started
    // has to land first.
    await saved;
    if (!current()) return;
    // Still unsaved (that save failed or is held, or an earlier one is on its
    // way): render the tab's own text. Not cached, it is not the file's.
    const unsaved = tab.dirty && typeof tab.content === 'string';
    const html = unsaved
      ? await api.renderMarkdownFragment(tab.content, tab.path)
      : await api.renderMarkdown(tab.path);
    if (!unsaved) tab._renderedHtml = html;
    // Only inject if this tab is still that leaf's active reading tab.
    const leaf = findNodeById(state.workspace.root, leafId);
    const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    if (activeTab && activeTab.id === tab.id && activeTab.readingView && current()) {
      if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(rv);
      rv.innerHTML = _sanitizeHtml(html);
      await _transcludeNotes(rv);
      if (!current()) return;
      await _rewriteMediaSrcs(rv);
      if (!current()) return;
      // Post-processor sweep (§8 line 328) — fresh-fetch path. See the cached
      // path above for the rationale; both inject sites must run it so a
      // cache hit and a cache miss both render diagrams.
      await runPostProcessors(rv, tab.path);
      if (current()) _scrollReadingSubpath(tab, leafId);
    }
  } catch (err) {
    if (!current()) return;
    rv.innerHTML = `<p class="reading-view-error">Render failed: ${_escapeHtml(String(err.message || err.code))}</p>`;
  }
}

// `![[Note]]` arrives from the backend as an <img> pointing at a .md file.
// Swap each for the rendered note, or the heading/block named after `#`.
// One level only: an embed inside an embed becomes a link, so a cycle ends.
const _NOTE_SRC = /^([^#]+\.md)(?:#(.*))?$/i;
async function _transcludeNotes(container) {
  const embeds = Array.from(container.querySelectorAll('img'))
    .filter(img => _NOTE_SRC.test(img.getAttribute('src') || ''));
  await Promise.all(embeds.map(async img => {
    const src = img.getAttribute('src');
    const [, path, subpath] = src.match(_NOTE_SRC);
    if (!_isVaultRelativePath(path)) return;
    const box = document.createElement('div');
    box.className = 'markdown-embed';
    // Obsidian shows no title on an embed, only a corner icon that opens it.
    const open = document.createElement('a');
    open.className = 'markdown-embed-link';
    open.setAttribute('href', src);
    const label = typeof I18n !== 'undefined' ? I18n.t('reading_view.open_embed') : 'Open link';
    open.setAttribute('aria-label', label);
    open.setAttribute('title', label);
    const icon = typeof getIconElement === 'function' ? getIconElement('maximize-2') : null;
    if (icon) open.append(icon); else open.textContent = label;
    const body = document.createElement('div');
    img.replaceWith(box);
    box.append(open, body);
    try {
      body.innerHTML = _sanitizeHtml(await api.renderMarkdown(path, subpath || null));
    } catch (_) { return; }
    body.querySelectorAll('img').forEach(inner => {
      const nested = inner.getAttribute('src') || '';
      if (!_NOTE_SRC.test(nested)) return;
      const a = document.createElement('a');
      a.setAttribute('href', nested);
      a.textContent = inner.getAttribute('alt') || nested;
      inner.replaceWith(a);
    });
  }));
}

// Scroll `leafId`'s reading view to the heading or block a link asked for.
// A no-op (leaving the request pending) until the note has rendered.
function _scrollReadingSubpath(tab, leafId) {
  const subpath = tab._pendingSubpath;
  const rv = _leafEl(leafId, 'editor-content')?.querySelector('.reading-view-body');
  // Unsaved text is rendered without being cached (see _showReadingView).
  if (!subpath || !rv || (tab._renderedHtml == null && !tab.dirty)) return;
  const block = subpath.startsWith('^');
  const want = block ? subpath.toLowerCase() : _headingLinkKey(subpath.split('#').pop());
  const found = Array.from(rv.querySelectorAll(block ? 'p, li, blockquote' : 'h1, h2, h3, h4, h5, h6'))
    .find(el => {
      return block
        ? el.textContent.trim().toLowerCase().endsWith(want)
        : _headingLinkKey(el.textContent) === want;
    });
  if (!found) return;
  delete tab._pendingSubpath;
  found.scrollIntoView({ block: 'start' });
}

// Internal links in a reading view. External schemes are left to their own
// handlers (webviewer.js, deep_link.js, nav policy).
document.addEventListener('click', e => {
  const a = e.target && e.target.closest && e.target.closest('.reading-view-body a');
  if (!a || a.classList.contains('footnote-link') || a.classList.contains('footnote-backref')) return;
  if (a.classList.contains('tag')) return; // the tag handler below
  let href = a.getAttribute('data-wikilink') || a.getAttribute('href') || '';
  // Canonicalise before the scheme check: `java\tscript:` is still a scheme.
  const bare = href.replace(/[\u0000-\u0020]/g, '');
  if (!bare || bare === '#' || bare.startsWith('//') || /^[a-z][a-z0-9+.-]*:/i.test(bare)) return;
  e.preventDefault();
  try { href = decodeURIComponent(href); } catch (_) { /* a literal '%' in a name */ }
  if (typeof onEditorLinkClick === 'function') onEditorLinkClick(href);
});

// `#tag` pills (render.rs emits `a.tag`): run the same tag search the editor
// runs on a tag click. The query comes from the visible text, checked against
// the scanner's tag charset (jasper-core scanner.rs `tag_name_len`), never
// from `href` or a data-* value, so a note's raw `<a class="tag">` can at
// most start a search.
const _READING_TAG_TEXT = /^#[\p{Alphabetic}\p{N}\p{M}\u200c\u200d_\/-]+$/u;
document.addEventListener('click', e => {
  const a = e.target && e.target.closest && e.target.closest('.reading-view-body a.tag');
  if (!a) return;
  e.preventDefault();
  const text = (a.textContent || '').trim();
  if (!_READING_TAG_TEXT.test(text) || /^#[\p{N}\/]+$/u.test(text)) return;
  if (typeof _runVaultSearch === 'function') _runVaultSearch('tag:' + text);
});

// Rewrite every media element's vault-relative `src` (or `href` on <source>)
// to a `jasper-vault://<token>/<path>` URL the protocol handler will serve.
// Called after _sanitizeHtml so the rewrite sees only DOMPurify-vetted tags.
//
// Security gate: only vault-relative paths are rewritten. Any `src` that
// carries a scheme (`http://`, `https://`, `data:`, `javascript:`), an
// absolute path (`/foo`), or parent traversal (`../`) is left untouched —
// DOMPurify/ammonia already stripped the dangerous ones, and absolute/pathed
// ones aren't vault files so the protocol handler can't serve them anyway.
// Leaving them as-is means a legit `https://upload.wikimedia.org/…` hotlink
// keeps working, and a stripped `javascript:` stays stripped.
//
// mtime cache-busting: TODO — the rewrite currently doesn't append `?mtime=`
// because the reading-view DOM doesn't have per-file mtimes cheaply. The
// protocol handler ignores unknown query strings, so adding `?mtime=<file's
// mtime>` later is a strict improvement (forces image refresh when bytes
// change without a rename); deferred until the file-tree carries mtimes or
// we add a metadata lookup. The URL still resolves without it.
async function _rewriteMediaSrcs(container) {
  if (!container) return;
  const mediaEls = container.querySelectorAll('img, audio, video, source');
  if (mediaEls.length === 0) return;
  // One prefix fetch for the whole batch (the cache makes subsequent calls
  // sync-fast). Each element's rewrite is independent; if one fails the rest
  // still get rewritten.
  for (const el of mediaEls) {
    // <source> uses `src` per HTML spec; some embedders use `href`. Check
    // both to be forgiving of how the backend/pulldown-cmark emitted it.
    const raw = el.getAttribute('src') || el.getAttribute('href');
    if (!raw || !_isVaultRelativePath(raw)) continue;
    const path = _mediaSrcToPath(raw);
    if (!_isVaultRelativePath(path)) continue; // `..%2F` is one once decoded
    try {
      const url = await api.getResourceUrl(path);
      if (el.hasAttribute('src')) el.setAttribute('src', url);
      else el.setAttribute('href', url);
    } catch (_e) {
      // getResourceUrl only throws on a backend error (NoVault outside the
      // runtime). Leave the original vault-relative src in place — degrades
      // to a broken-image icon, not a crash.
    }
  }
}

// The file a media `src` names. `![](my%20pic.png)` arrives percent-encoded and
// `![[my%20pic.png]]` as the bare name, both as the same <img src>, so a file
// that really has that name wins.
function _mediaSrcToPath(src) {
  if (!src.includes('%')) return src;
  if (typeof VAULT !== 'undefined' && VAULT.some(n => n.rel_path === src)) return src;
  return src.split('/').map(seg => {
    try { return decodeURIComponent(seg); } catch (_e) { return seg; }
  }).join('/');
}

// Decide whether `path` is a vault-relative path safe to rewrite to a
// jasper-vault:// URL. True only for plain relative paths with no scheme,
// no leading slash, no backslash (Windows path leakage), and no `..`
// traversal. Matches the protocol handler's containment backstop
// (security::resolve_in_vault) — but checked here too so we never feed an
// attacker-controlled absolute/traversal URL through getResourceUrl in the
// first place (defense-in-depth before the backstop).
function _isVaultRelativePath(path) {
  if (typeof path !== 'string' || path.length === 0) return false;
  // A scheme (`foo://` or `foo:`) means it's absolute — leave it.
  if (/^[a-z][a-z0-9+.-]*:/i.test(path)) return false;
  // Absolute path (Unix or Windows) — not vault-relative.
  if (path.startsWith('/') || path.startsWith('\\')) return false;
  // Parent traversal segment — reject (resolve_in_vault would too).
  // Segment-wise check (not a substring `includes`): a legit filename like
  // `v1..final.png` (double-dot inside a leaf name) must NOT be rejected —
  // only an actual `..` path segment is a traversal. Safety is unchanged
  // since the backend's resolve_in_vault still backstops this.
  if (path.split('/').includes('..')) return false;
  // A Windows drive-relative `C:\foo` or `C:/foo` — the scheme regex above
  // catches `C:` only if followed by nothing or `/`; `C:\` slips through
  // because `\` isn't a scheme separator. Reject any backslash outright: a
  // vault-relative path is forward-slashed by fsio.rs on every platform.
  if (path.includes('\\')) return false;
  return true;
}

// Defense-in-depth sanitize before innerHTML. DOMPurify is loaded from
// vendor/purify.min.js in index.html; if it's somehow missing (misconfigured
// serve, stripped vendor dir), fall back to escaping the whole string so the
// reading view degrades to visible-but-inert text rather than an uncaught
// ReferenceError leaving a blank panel.
//
// The media config (ADD_TAGS audio/video/source) is passed on every call so
// media embeds survive the frontend sanitize pass the same way they survive
// the backend ammonia pass — both sanitizers must agree on the tag set or
// one strips what the other allows.
function _sanitizeHtml(html) {
  if (typeof DOMPurify !== 'undefined' && DOMPurify && DOMPurify.sanitize) {
    return DOMPurify.sanitize(html, _DOMPURIFY_MEDIA_CONFIG);
  }
  return _escapeHtml(html);
}

// Restore the normal editable editor body for `leafId`; hide the reading-view overlay.
function _exitReadingView(leafId) {
  const editorBody = _leafEl(leafId, 'editor-body');
  if (editorBody) editorBody.classList.remove('hidden');

  const editorContent = _leafEl(leafId, 'editor-content');
  const rv = editorContent ? editorContent.querySelector('.reading-view-body') : null;
  if (rv) {
    if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(rv);
    if (typeof _unloadPluginPostProcessorChildren === 'function') _unloadPluginPostProcessorChildren(rv);
    rv.classList.add('hidden');
  }
}

let _rerenderRvTimer = null;
window._rerenderOpenReadingViews = function _rerenderOpenReadingViews() {
  clearTimeout(_rerenderRvTimer);
  _rerenderRvTimer = setTimeout(() => {
    // Same trigger for the editing view: a new code-block processor turns
    // its fences into Live Preview widgets.
    window._refreshLivePreviewPluginBlocks?.();
    if (typeof state === 'undefined' || !state?.workspace?.root || typeof getAllLeafIds !== 'function') return;
    for (const leafId of getAllLeafIds(state.workspace.root)) {
      const leaf = findNodeById(state.workspace.root, leafId);
      const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
      if (tab && tab.readingView && tab.path != null) {
        _showReadingView(tab, leafId);
      }
    }
  }, 30);
};

// Toggle reading view for the active tab and re-render. Called by the
// 'Toggle reading view' command (⌘E) in actions.js.
function toggleReadingView() {
  const tab = _activeTab();
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty') return;
  if (tab.path == null) return; // pathless tabs (e.g. Welcome) are not vault files

  tab.readingView = !tab.readingView;
  // Invalidate cached HTML so edits since last toggle are picked up.
  if (tab.readingView) tab._renderedHtml = null;
  renderEditorForActiveTab();
}

// _escapeHtml is defined once in file_tree.js (loads before this file).

// Footnote ref/backref clicks (parse/inline.rs emits `#user-content-fn-N` /
// `#user-content-fnref-N`). Handled in-pane instead of by default hash
// navigation: split panes can show the same note twice, so ids repeat in the
// document and a global hash jump would land in the wrong pane.
document.addEventListener('click', e => {
  const a = e.target && e.target.closest
    && e.target.closest('.reading-view-body a.footnote-link, .reading-view-body a.footnote-backref');
  if (!a) return;
  const id = (a.getAttribute('href') || '').slice(1);
  if (!id.startsWith('user-content-fn')) return;
  e.preventDefault();
  const pane = a.closest('.reading-view-body');
  const target = pane && Array.from(pane.querySelectorAll('[id]')).find(el => el.id === id);
  if (target) target.scrollIntoView({ block: 'center' });
});

// Plugin API bridge (obsidian/markdown.js -> MarkdownRenderer.renderMarkdown).
// Renders a markdown fragment via the backend pulldown-cmark + ammonia
// pipeline when running in Tauri, then re-sanitizes, rewrites vault media
// URLs, and runs post-processors; falls back to inert plain text if Tauri
// IPC is unavailable or fails.
window._renderMarkdown = async function _renderMarkdownForPlugin(markdown, el, sourcePath, _component) {
  if (!el) return;
  const md = String(markdown ?? '');
  if (window.__TAURI__ && typeof api !== 'undefined' && typeof api.renderMarkdownFragment === 'function') {
    try {
      const html = await api.renderMarkdownFragment(md, sourcePath);
      // Obsidian appends to `el`. When it already has content, render into a
      // wrapper so post-processors never run twice over what was there.
      const target = el.firstChild ? el.appendChild(document.createElement('div')) : el;
      target.innerHTML = _sanitizeHtml(html);
      // The backend ends each block with "\n". Obsidian's renderer leaves no
      // whitespace text between blocks, and plugins rely on it: Dataview
      // unwraps a lone <p> into an inline span, which then started with that
      // newline and broke onto its own line under `white-space: pre-line`.
      for (const node of Array.from(target.childNodes)) {
        if (node.nodeType === Node.TEXT_NODE && !node.nodeValue.trim()) node.remove();
      }
      await _rewriteMediaSrcs(target);
      if (target.isConnected && typeof runPostProcessors === 'function') {
        await runPostProcessors(target, sourcePath || '');
      }
      return;
    } catch (_) {
      // Fall back to inert plain text below on IPC failure.
    }
  }
  el.textContent = md;
};
