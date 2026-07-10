/* ═══════════════════════════════════════════════════════
   JASPER UI — bases_view.js
   Renders a .base file's selected view as a table, card grid, or list
   (dispatched by result.view_type). Supports grouped rows and per-group
   summaries. Includes data export (CSV, TSV, Markdown, JSON).
   ═══════════════════════════════════════════════════════ */

'use strict';

function _loadBaseTab(leafId, tab) {
  const container = _leafEl(leafId, 'base-table-container');
  const empty = _leafEl(leafId, 'base-empty');
  if (!container || !empty) return;

  container.innerHTML = '';
  empty.classList.add('hidden');
  container.classList.remove('hidden');
  container.textContent = I18n.t('bases.loading');

  const isStillActive = () => {
    const leaf = findNodeById(state.workspace.root, leafId);
    const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    return !!activeTab && activeTab.id === tab.id && activeTab.type === 'base';
  };

  api.queryBase(tab.path, null)
    .then(result => {
      if (!isStillActive()) return;
      _renderBaseResult(container, empty, result, leafId);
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

function _renderBaseResult(container, empty, result, leafId) {
  const rows = (result && result.rows) || [];
  const groups = (result && result.groups) || [];
  const columns = (result && result.columns) || [];
  const viewType = (result && result.view_type) || 'table';

  const hasData = rows.length > 0 || groups.length > 0;
  if (!hasData) {
    container.classList.add('hidden');
    empty.classList.remove('hidden');
    empty.textContent = I18n.t('bases.no_results');
    return;
  }

  container.innerHTML = '';
  empty.classList.add('hidden');
  container.classList.remove('hidden');

  // Toolbar with export button.
  _renderBaseToolbar(container, columns, rows, groups, leafId);

  if (groups.length > 0) {
    // Grouped data: render group sections.
    _renderGrouped(container, columns, groups, viewType);
  } else {
    switch (viewType) {
      case 'card': _renderCardLayout(container, columns, rows); break;
      case 'list': _renderListLayout(container, columns, rows); break;
      default: _renderTableLayout(container, columns, rows); break;
    }
  }
}

// ── Toolbar with export ──────────────────────────────────────

function _renderBaseToolbar(container, columns, rows, groups, leafId) {
  const toolbar = document.createElement('div');
  toolbar.className = 'base-toolbar';
  const btn = document.createElement('button');
  btn.className = 'settings-btn';
  btn.textContent = I18n.t('bases.export') || 'Export';
  btn.addEventListener('click', () => _showExportMenu(btn, columns, rows, groups));
  toolbar.appendChild(btn);
  container.appendChild(toolbar);
}

function _showExportMenu(anchor, columns, rows, groups) {
  const flatRows = groups.length > 0
    ? groups.flatMap(g => g.rows)
    : rows;
  const menu = document.createElement('div');
  menu.className = 'base-export-menu';
  menu.style.position = 'absolute';
  const rect = anchor.getBoundingClientRect();
  menu.style.top = (rect.bottom + 4) + 'px';
  menu.style.left = rect.left + 'px';

  ['CSV', 'TSV', 'Markdown', 'JSON'].forEach(fmt => {
    const item = document.createElement('div');
    item.className = 'base-export-item';
    item.textContent = fmt;
    item.addEventListener('click', () => {
      _exportData(fmt, columns, flatRows);
      menu.remove();
    });
    menu.appendChild(item);
  });

  document.body.appendChild(menu);
  const close = (e) => {
    if (!menu.contains(e.target)) { menu.remove(); document.removeEventListener('click', close); }
  };
  setTimeout(() => document.addEventListener('click', close), 0);
}

function _exportData(format, columns, rows) {
  let content, mime, ext;
  switch (format) {
    case 'CSV':
      content = _toCsv(columns, rows);
      mime = 'text/csv';
      ext = 'csv';
      break;
    case 'TSV':
      content = _toTsv(columns, rows);
      mime = 'text/tab-separated-values';
      ext = 'tsv';
      break;
    case 'Markdown':
      content = _toMarkdownTable(columns, rows);
      mime = 'text/markdown';
      ext = 'md';
      break;
    case 'JSON':
      content = _toJson(columns, rows);
      mime = 'application/json';
      ext = 'json';
      break;
    default: return;
  }
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = `export.${ext}`;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}

function _toCsv(cols, rows) {
  const header = cols.map(c => _csvEscape(c)).join(',');
  const body = rows.map(r => cols.map(c => _csvEscape(r.frontmatter[c] || '')).join(','));
  return [header, ...body].join('\n');
}
function _csvEscape(s) {
  if (s.includes(',') || s.includes('"') || s.includes('\n')) {
    return '"' + s.replace(/"/g, '""') + '"';
  }
  return s;
}
function _toTsv(cols, rows) {
  const header = cols.join('\t');
  const body = rows.map(r => cols.map(c => (r.frontmatter[c] || '').replace(/\t/g, ' ')).join('\t'));
  return [header, ...body].join('\n');
}
function _toMarkdownTable(cols, rows) {
  const header = '| ' + cols.join(' | ') + ' |';
  const sep = '| ' + cols.map(() => '---').join(' | ') + ' |';
  const body = rows.map(r => '| ' + cols.map(c => (r.frontmatter[c] || '').replace(/\|/g, '\\|')).join(' | ') + ' |');
  return [header, sep, ...body].join('\n');
}
function _toJson(cols, rows) {
  return JSON.stringify(rows.map(r => {
    const obj = {};
    cols.forEach(c => { obj[c] = r.frontmatter[c] || ''; });
    return obj;
  }), null, 2);
}

// ── Table layout ──────────────────────────────────────────────

function _renderTableLayout(container, columns, rows) {
  const hasNameColumn = columns.includes('file.name') || columns.includes('name');
  const table = document.createElement('table');
  table.className = 'base-table';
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
    const tr = _makeRow(columns, row, hasNameColumn);
    tbody.appendChild(tr);
  });
  table.appendChild(tbody);
  container.appendChild(table);
}

// ── Card layout ────────────────────────────────────────────────

function _renderCardLayout(container, columns, rows) {
  const grid = document.createElement('div');
  grid.className = 'base-card-grid';
  rows.forEach(row => {
    const card = document.createElement('div');
    card.className = 'base-card';
    card.dataset.path = row.path;
    card.tabIndex = 0;
    const title = _basenameOf(row.path);
    const titleEl = document.createElement('div');
    titleEl.className = 'base-card-title';
    titleEl.textContent = title;
    card.appendChild(titleEl);
    columns.forEach(col => {
      const prop = document.createElement('div');
      prop.className = 'base-card-prop';
      const key = document.createElement('span');
      key.className = 'base-card-prop-key';
      key.textContent = col + ': ';
      const val = document.createElement('span');
      val.className = 'base-card-prop-val';
      val.textContent = row.frontmatter[col] || '';
      prop.appendChild(key);
      prop.appendChild(val);
      card.appendChild(prop);
    });
    const activate = () => openFileInEditor(title, row.path);
    card.addEventListener('click', activate);
    card.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); activate(); }
    });
    grid.appendChild(card);
  });
  container.appendChild(grid);
}

// ── List layout ─────────────────────────────────────────────────

function _renderListLayout(container, columns, rows) {
  const list = document.createElement('div');
  list.className = 'base-list';
  rows.forEach(row => {
    const item = document.createElement('div');
    item.className = 'base-list-item';
    item.dataset.path = row.path;
    item.tabIndex = 0;
    const title = _basenameOf(row.path);
    const text = columns.map(c => row.frontmatter[c] || '').filter(Boolean).join(' · ');
    item.textContent = title + (text ? ' — ' + text : '');
    const activate = () => openFileInEditor(title, row.path);
    item.addEventListener('click', activate);
    item.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); activate(); }
    });
    list.appendChild(item);
  });
  container.appendChild(list);
}

// ── Grouped rendering ──────────────────────────────────────────

function _renderGrouped(container, columns, groups, viewType) {
  groups.forEach(group => {
    const section = document.createElement('div');
    section.className = 'base-group';
    const header = document.createElement('div');
    header.className = 'base-group-header';
    header.textContent = group.key + ' (' + group.rows.length + ')';
    // Show summary values inline.
    if (group.summaries && Object.keys(group.summaries).length > 0) {
      const summary = document.createElement('span');
      summary.className = 'base-group-summary';
      summary.textContent = ' — ' + Object.entries(group.summaries)
        .map(([k, v]) => k + ': ' + v).join(', ');
      header.appendChild(summary);
    }
    section.appendChild(header);
    // Recurse into layout-specific render for the group's rows.
    const body = document.createElement('div');
    body.className = 'base-group-body';
    switch (viewType) {
      case 'card': _renderCardLayout(body, columns, group.rows); break;
      case 'list': _renderListLayout(body, columns, group.rows); break;
      default: {
        const table = document.createElement('table');
        table.className = 'base-table';
        const thead = document.createElement('thead');
        const hr = document.createElement('tr');
        columns.forEach(c => { const th = document.createElement('th'); th.textContent = c; hr.appendChild(th); });
        thead.appendChild(hr);
        table.appendChild(thead);
        const tbody = document.createElement('tbody');
        group.rows.forEach(r => tbody.appendChild(_makeRow(columns, r, true)));
        table.appendChild(tbody);
        body.appendChild(table);
      }
    }
    section.appendChild(body);
    container.appendChild(section);
  });
}

// ── Shared row builder ─────────────────────────────────────────

function _makeRow(columns, row, skipName) {
  const tr = document.createElement('tr');
  tr.className = 'base-table-row';
  tr.dataset.path = row.path;
  tr.tabIndex = 0;
  if (!skipName) {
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
  const title = _basenameOf(row.path);
  const activate = () => openFileInEditor(title, row.path);
  tr.addEventListener('click', activate);
  tr.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); activate(); }
  });
  return tr;
}

// ── Helpers ─────────────────────────────────────────────────────

function _basenameOf(path) {
  if (!path) return '';
  const parts = String(path).split('/');
  return parts[parts.length - 1] || path;
}
