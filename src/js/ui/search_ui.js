/* ═══════════════════════════════════════════════════════
   JASPER UI — search_ui.js
   Search panel UI functions.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Search panel (EH-0010) ──────────────────────────────
// Debounce delay (ms) before firing the backend search.
const SEARCH_DEBOUNCE_MS = 200;
let _searchTimer = null;
// Bumped by every new query. Answers can arrive out of order, and one that is
// no longer the newest must not replace the panel.
let _searchSeq = 0;

// Result sort (Obsidian parity). 'relevance' keeps the backend order, which
// is already ranked by search/rank.rs; the others regroup by file.
let _searchSort = 'relevance';
let _lastSearch = null; // { hits, total, query } of the last successful search

// Reorder hits by file per `mode`, keeping each file's lines together and in
// document order. Unknown modes / 'relevance' return `hits` unchanged.
function sortSearchHits(hits, mode) {
  const groups = new Map();
  for (const h of hits) {
    if (!groups.has(h.rel_path)) groups.set(h.rel_path, []);
    groups.get(h.rel_path).push(h);
  }
  const name = p => foldText(p.slice(p.lastIndexOf('/') + 1));
  const mtime = p => groups.get(p)[0].mtime || 0;
  const cmp = {
    'name-asc':   (a, b) => name(a).localeCompare(name(b)) || a.localeCompare(b),
    'name-desc':  (a, b) => name(b).localeCompare(name(a)) || b.localeCompare(a),
    'mtime-desc': (a, b) => mtime(b) - mtime(a),
    'mtime-asc':  (a, b) => mtime(a) - mtime(b),
  }[mode];
  if (!cmp) return hits;
  return [...groups.keys()].sort(cmp).flatMap(k => groups.get(k));
}

// Bare terms of a search query (operators like `tag:x` / `[prop]` dropped),
// used only to highlight matches in rendered results.
function _searchHighlightTerms(query) {
  return String(query || '').split(/\s+/)
    .filter(t => t && !t.includes(':') && !t.startsWith('['))
    .map(t => t.replace(/"/g, ''))
    .join(' ');
}

// Render a SearchHit[] (or a plain string message) into #search-results.
// Clicking a result calls openFileInEditor and scrolls to the matched line.
// `query` (optional) highlights accent-folded term matches. `total` (optional)
// is how many hits the vault has: the backend sends only the best ones.
function renderSearchResults(hitsOrMsg, query, total) {
  const container = $('search-results');
  if (!container) return;

  if (typeof hitsOrMsg === 'string') {
    container.innerHTML = '';
    container.className = 'empty-state';
    
    const keyMap = {
      'Type to search': 'search.type_to_search',
      'No results': 'search.no_results',
      'Search requires the Tauri runtime.': 'search.requires_tauri'
    };
    const key = keyMap[hitsOrMsg];
    if (key) {
      container.setAttribute('data-i18n-text', key);
      container.textContent = I18n.t(key);
    } else {
      container.removeAttribute('data-i18n-text');
      container.textContent = hitsOrMsg;
    }
    return;
  }

  const hits = sortSearchHits(hitsOrMsg, _searchSort);
  const terms = _searchHighlightTerms(query);
  const fmt = text => terms ? highlightFoldedHtml(text, terms) : _escapeHtml(text);
  if (hits.length === 0) {
    container.innerHTML = '';
    container.className = 'empty-state';
    container.setAttribute('data-i18n-text', 'search.no_results');
    container.textContent = I18n.t('search.no_results');
    return;
  }

  container.className = 'search-results-list';
  // translateDOMTree would write the old "Type to search" over the hits.
  container.removeAttribute('data-i18n-text');
  container.innerHTML = '';
  hits.forEach(hit => {
    const el = document.createElement('div');
    el.className = 'search-result-item';
    el.dataset.path = hit.rel_path;
    el.dataset.lineNo = String(hit.line_no);

    // Display: short filename + path context + snippet
    const parts = hit.rel_path.split('/');
    const fname = parts[parts.length - 1].replace(/\.md$/, '');
    const dir   = parts.length > 1 ? parts.slice(0, -1).join('/') : '';

    el.innerHTML =
      `<div class="sr-file">${fmt(fname)}` +
      (dir ? `<span class="sr-dir"> ${_escapeHtml(dir)}</span>` : '') +
      `</div>` +
      (hit.snippet ? `<div class="sr-snippet">${fmt(hit.snippet)}</div>` : '');

    el.addEventListener('click', () => {
      openFileInEditor(fname, hit.rel_path, hit.line_no);
    });
    container.appendChild(el);
  });
  if (total > hits.length) {
    const note = document.createElement('div');
    note.className = 'sr-limit';
    note.textContent = I18n.t('search.limited', { shown: hits.length, total });
    container.prepend(note);
  }
}

// Bind the search panel input and wire debounced backend calls.
// Also wires the search-filter button toggle.
function _bindSearchInput() {
  const input = $('panel-search-input');
  if (!input) return;

  input.addEventListener('input', () => {
    clearTimeout(_searchTimer);
    _searchSeq++; // before the empty check: clearing the box counts too
    const q = input.value.trim();
    if (!q) {
      _lastSearch = null;
      renderSearchResults('Type to search');
      return;
    }
    _searchTimer = setTimeout(() => _runSearch(q), SEARCH_DEBOUNCE_MS);
  });

  const sortSel = $('search-sort-select');
  if (sortSel) {
    sortSel.value = _searchSort;
    sortSel.addEventListener('change', () => {
      _searchSort = sortSel.value;
      if (_lastSearch) renderSearchResults(_lastSearch.hits, _lastSearch.query, _lastSearch.total);
    });
  }

  // Toggle the options panel when the filter button is clicked.
  document.addEventListener('click', e => {
    const btn = e.target.closest('.search-filter-btn');
    if (!btn) return;
    const panel = $('search-options-panel');
    if (panel) panel.classList.toggle('visible');
  });
}

// Fire the backend search and render results or an error message.
async function _runSearch(query) {
  const seq = ++_searchSeq;
  // Guard: outside Tauri runtime the api wrapper will throw.
  if (!window.__TAURI__) {
    renderSearchResults('Search requires the Tauri runtime.');
    return;
  }
  try {
    const { hits, total, cancelled } = await api.searchVault(query);
    if (seq !== _searchSeq) return;
    // Commands can start out of order: an older search then stopped this one.
    if (cancelled) return _runSearch(query);
    _lastSearch = { hits, total, query };
    renderSearchResults(hits, query, total);
  } catch (err) {
    if (seq !== _searchSeq) return;
    renderSearchResults('Search failed: ' + (err.message || err.code || String(err)));
  }
}
