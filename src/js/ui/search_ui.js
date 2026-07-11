/* ═══════════════════════════════════════════════════════
   JASPER UI — search_ui.js
   Search panel UI functions.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Search panel (EH-0010) ──────────────────────────────
// Debounce delay (ms) before firing the backend search.
const SEARCH_DEBOUNCE_MS = 200;
let _searchTimer = null;

// Render a SearchHit[] (or a plain string message) into #search-results.
// Clicking a result calls openFileInEditor and scrolls to the matched line.
function renderSearchResults(hitsOrMsg) {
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

  const hits = hitsOrMsg;
  if (hits.length === 0) {
    container.innerHTML = '';
    container.className = 'empty-state';
    container.setAttribute('data-i18n-text', 'search.no_results');
    container.textContent = I18n.t('search.no_results');
    return;
  }

  container.className = 'search-results-list';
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
      `<div class="sr-file">${_escapeHtml(fname)}` +
      (dir ? `<span class="sr-dir"> ${_escapeHtml(dir)}</span>` : '') +
      `</div>` +
      (hit.snippet ? `<div class="sr-snippet">${_escapeHtml(hit.snippet)}</div>` : '');

    el.addEventListener('click', () => {
      openFileInEditor(fname, hit.rel_path, hit.line_no);
    });
    container.appendChild(el);
  });
}

// Bind the search panel input and wire debounced backend calls.
// Also wires the search-filter button toggle.
function _bindSearchInput() {
  const input = $('panel-search-input');
  if (!input) return;

  input.addEventListener('input', () => {
    clearTimeout(_searchTimer);
    const q = input.value.trim();
    if (!q) {
      renderSearchResults('Type to search');
      return;
    }
    _searchTimer = setTimeout(() => _runSearch(q), SEARCH_DEBOUNCE_MS);
  });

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
  // Guard: outside Tauri runtime the api wrapper will throw.
  if (!window.__TAURI__) {
    renderSearchResults('Search requires the Tauri runtime.');
    return;
  }
  try {
    const hits = await api.searchVault(query);
    renderSearchResults(hits);
  } catch (err) {
    renderSearchResults('Search failed: ' + (err.message || err.code || String(err)));
  }
}
