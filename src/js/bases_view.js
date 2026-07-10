/* ═══════════════════════════════════════════════════════
   JASPER UI — bases_view.js
   Renders a .base file's selected view as a filtered table (EH-0008 bite 5:
   frontend consumer of the backend query_base command). Mirrors canvas.js's
   _loadCanvasTab pattern: async load, re-resolve the active tab before
   rendering (the leaf/tab may have changed by the time the backend call
   resolves), and fall back to an empty/error state rather than a blank pane.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Loads and renders `tab`'s (.base file) selected view into leaf `leafId`'s
// data-role="view-base" region. `.base` tabs are always vault-backed (no
// pathless case, unlike canvas's Welcome-style tabs), so this always calls
// the backend — there is no cached-content fast path to mirror
// _loadCanvasTab's `tab.content != null` branch.
function _loadBaseTab(leafId, tab) {
  const container = _leafEl(leafId, 'base-table-container');
  const empty = _leafEl(leafId, 'base-empty');
  if (!container || !empty) return;

  container.innerHTML = '';
  empty.classList.add('hidden');
  container.classList.remove('hidden');
  container.textContent = I18n.t('bases.loading');

  // The async queryBase call below can resolve after the user switched
  // tabs/leaves or closed this one — bail rather than paint a stale result
  // into a pane that has moved on (same guard style as _loadCanvasTab).
  const isStillActive = () => {
    const leaf = findNodeById(state.workspace.root, leafId);
    const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    return !!activeTab && activeTab.id === tab.id && activeTab.type === 'base';
  };

  api.queryBase(tab.path, null)
    .then(result => {
      if (!isStillActive()) return;
      _renderBaseTable(container, empty, result);
    })
    .catch(err => {
      if (!isStillActive()) return;
      container.classList.add('hidden');
      empty.classList.remove('hidden');
      empty.textContent = I18n.t('bases.parse_error', {
        message: (err && (err.message || err.code)) || String(err),
      });
    });
}

// Builds the <table> (or empty-state message) from a query_base response
// shaped `{ view_name, columns, rows }`. Uses textContent/DOM nodes
// throughout rather than innerHTML string-building — every cell's value
// comes from untrusted vault frontmatter, and textContent needs no escaping
// pass to stay safe.
function _renderBaseTable(container, empty, result) {
  const rows = (result && result.rows) || [];
  const columns = (result && result.columns) || [];

  if (rows.length === 0) {
    container.classList.add('hidden');
    empty.classList.remove('hidden');
    empty.textContent = I18n.t('bases.no_results');
    return;
  }

  container.innerHTML = '';
  empty.classList.add('hidden');
  container.classList.remove('hidden');

  const table = document.createElement('table');
  table.className = 'base-table';

  // The backend projects `file.name` (extension-stripped, e.g. "Foo") as the
  // documented default first column when `view.order` lists it, and fills it
  // into each row's frontmatter (bases.rs::project_file_columns). Prepend a
  // local "Name" column ONLY when no name-like column is already present, so
  // we never render two name columns (the local basename "Foo.md" alongside
  // the backend's "Foo"). A bare `name` frontmatter key counts too.
  const hasNameColumn = columns.includes('file.name') || columns.includes('name');

  const thead = document.createElement('thead');
  const headRow = document.createElement('tr');
  if (!hasNameColumn) {
    const nameTh = document.createElement('th');
    nameTh.textContent = I18n.t('bases.column_name');
    headRow.appendChild(nameTh);
  }
  columns.forEach(col => {
    const th = document.createElement('th');
    th.textContent = col;
    headRow.appendChild(th);
  });
  thead.appendChild(headRow);
  table.appendChild(thead);

  const tbody = document.createElement('tbody');
  rows.forEach(row => {
    const tr = document.createElement('tr');
    tr.className = 'base-table-row';
    tr.dataset.path = row.path;
    tr.tabIndex = 0;

    if (!hasNameColumn) {
      const nameTd = document.createElement('td');
      nameTd.className = 'base-table-name';
      nameTd.textContent = _basenameOf(row.path);
      tr.appendChild(nameTd);
    }

    columns.forEach(col => {
      const td = document.createElement('td');
      td.textContent = (row.frontmatter && row.frontmatter[col]) || '';
      tr.appendChild(td);
    });

    // Row click opens the matched note in the editor — the whole point of a
    // database view is to jump into the underlying file. The row is keyboard
    // focusable (tabIndex=0), so also activate on Enter/Space for a11y.
    const activate = () => openFileInEditor(_basenameOf(row.path), row.path);
    tr.addEventListener('click', activate);
    tr.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault(); // Space otherwise scrolls the page
        activate();
      }
    });
    tbody.appendChild(tr);
  });
  table.appendChild(tbody);
  container.appendChild(table);
}
