/* ═══════════════════════════════════════════════════════
   JASPER UI — advanced_tables.js
   Advanced Tables toolbar: markdown table formatting actions
   that operate on the CodeMirror 6 editor's current table.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Cells of one table row, untrimmed. The pipe after the last cell is optional,
// and `\|` (as in `[[note\|alias]]`) belongs to its cell: the same rule the
// renderer uses (pulldown-cmark).
function _splitTableRow(line) {
  const row = line.trim();
  const cells = [];
  let start = row[0] === '|' ? 1 : 0;
  for (let i = start; i < row.length; i++) {
    if (row[i] === '|' && row[i - 1] !== '\\') {
      cells.push(row.slice(start, i));
      start = i + 1;
    }
  }
  if (start < row.length) cells.push(row.slice(start));
  return cells;
}

// ── Table detection ─────────────────────────────────────
// Returns { from, to, headerRow, rows } for the table at the cursor,
// or null if no table is found. Each row is an array of cell strings.

function _findTableAtCursor(view) {
  const pos = view.state.selection.main.head;
  const doc = view.state.doc.toString();

  // Find the table boundaries by searching for pipe-delimited lines
  const lines = doc.split('\n');
  let lineIdx = view.state.doc.lineAt(pos).number - 1;

  // Walk up to find the table start (first line with |)
  let startLine = lineIdx;
  while (startLine > 0) {
    const prev = lines[startLine - 1].trim();
    if (!prev.startsWith('|')) break;
    startLine--;
  }
  // Ensure the start line actually starts with |
  if (startLine < 0 || !lines[startLine].trim().startsWith('|')) return null;

  // Walk down to find table end
  let endLine = lineIdx;
  while (endLine < lines.length - 1) {
    const next = lines[endLine + 1].trim();
    if (!next.startsWith('|')) break;
    endLine++;
  }

  // We need at least 2 lines (header + separator)
  if (endLine - startLine < 1) return null;

  // Parse rows
  const rows = [];
  for (let i = startLine; i <= endLine; i++) {
    const trimmed = lines[i].trim();
    if (!trimmed.startsWith('|')) return null;
    rows.push(_splitTableRow(trimmed).map(c => c.trim()));
  }

  // Check for separator row (second row with dashes)
  if (rows.length < 2) return null;
  const sepRow = rows[1];
  const isSep = sepRow.every(c => /^:?-{3,}:?$/.test(c));
  if (!isSep) return null;

  // Compute byte offsets
  let from = 0;
  for (let i = 0; i < startLine; i++) from += lines[i].length + 1; // +1 for \n
  let to = from;
  for (let i = startLine; i <= endLine; i++) to += lines[i].length + 1;
  to -= 1; // remove trailing \n from last line

  // Alignments from separator row
  const alignments = sepRow.map(c => {
    if (c.startsWith(':') && c.endsWith(':')) return 'center';
    if (c.endsWith(':')) return 'right';
    return 'left';
  });

  return { from, to, startLine, endLine, rows, alignments, lines };
}

// ── Format table (auto-align columns) ───────────────────

function _formatTable(view) {
  const table = _findTableAtCursor(view);
  if (!table) return false;

  const { rows, alignments } = table;
  const colCount = rows[0].length;

  // Compute max width per column
  const widths = new Array(colCount).fill(0);
  for (const row of rows) {
    for (let i = 0; i < Math.min(row.length, colCount); i++) {
      widths[i] = Math.max(widths[i], row[i].length);
    }
  }

  // Build formatted rows
  const formatted = [];
  for (let r = 0; r < rows.length; r++) {
    if (r === 1) {
      // Separator row
      const sep = alignments.map((a, i) => {
        const w = Math.max(3, widths[i]);
        const dashes = '-'.repeat(w);
        if (a === 'center') return `:${dashes.slice(0, -1)}:`;
        if (a === 'right') return `${dashes.slice(0, -1)}:`;
        return dashes;
      });
      formatted.push(`| ${sep.join(' | ')} |`);
    } else {
      const cells = rows[r].map((c, i) => c.padEnd(widths[i] || 0));
      formatted.push(`| ${cells.join(' | ')} |`);
    }
  }

  // Apply change
  view.dispatch({
    changes: { from: table.from, to: table.to, insert: formatted.join('\n') }
  });

  return true;
}

// ── Add/delete rows/columns ─────────────────────────────

function _addRow(view, position) {
  const table = _findTableAtCursor(view);
  if (!table) return false;

  const { rows } = table;
  const colCount = rows[0].length;
  const newRow = '| ' + new Array(colCount).fill('   ').join(' | ') + ' |';

  // Find the line to insert after (before/after current row)
  const pos = view.state.selection.main.head;
  const doc = view.state.doc.toString();
  const lines = doc.split('\n');
  let currentLine = view.state.doc.lineAt(pos).number - 1;

  // position: 'before' inserts above current row, 'after' inserts below.
  // Both clamp to below the separator so we never split header/separator.
  let insertLine;
  if (position === 'before') {
    insertLine = Math.max(table.startLine + 2, currentLine); // never above separator
    if (insertLine <= table.startLine + 1) insertLine = table.startLine + 2;
  } else {
    insertLine = Math.max(currentLine + 1, table.startLine + 2);
  }

  const docLen = view.state.doc.length;
  let offset = 0;
  for (let i = 0; i < insertLine && i < lines.length; i++) offset += lines[i].length + 1;

  if (offset > docLen) {
    // Inserting after the last line, which has no trailing newline: append the
    // row on a fresh line at EOF instead of overrunning the document.
    view.dispatch({ changes: { from: docLen, insert: '\n' + newRow } });
  } else {
    view.dispatch({ changes: { from: offset, insert: newRow + '\n' } });
  }

  return true;
}

function _deleteRow(view) {
  const table = _findTableAtCursor(view);
  if (!table || table.rows.length <= 2) return false; // keep at least header+sep

  const doc = view.state.doc.toString();
  const lines = doc.split('\n');
  const pos = view.state.selection.main.head;
  let lineIdx = view.state.doc.lineAt(pos).number - 1;

  // Don't delete header or separator
  if (lineIdx <= table.startLine + 1) return false;

  let from = 0;
  for (let i = 0; i < lineIdx; i++) from += lines[i].length + 1;
  let to = from + lines[lineIdx].length + 1; // +1 for \n
  if (lineIdx === table.endLine) to -= 1; // last line, no trailing \n

  view.dispatch({
    changes: { from, to }
  });

  return true;
}

function _addColumn(view, position) {
  const table = _findTableAtCursor(view);
  if (!table) return false;

  const pos = view.state.selection.main.head;
  const doc = view.state.doc.toString();
  const lines = doc.split('\n');

  // Find which column the cursor is in
  const currentLine = doc.slice(
    view.state.doc.lineAt(pos).from,
    view.state.doc.lineAt(pos).to
  );
  const colIdx = _cursorColumn(currentLine, pos - view.state.doc.lineAt(pos).from);

  let result = '';
  for (let i = table.startLine; i <= table.endLine; i++) {
    const cells = _splitTableRow(lines[i]);
    const insertIdx = position === 'before' ? colIdx : colIdx + 1;

    if (i === table.startLine + 1) {
      // Separator row: insert dashes
      cells.splice(insertIdx, 0, '---');
    } else {
      cells.splice(insertIdx, 0, '   ');
    }
    result += '| ' + cells.map(c => c.trim()).join(' | ') + ' |';
    if (i < table.endLine) result += '\n';
  }

  let from = 0;
  for (let i = 0; i < table.startLine; i++) from += lines[i].length + 1;
  let to = from;
  for (let i = table.startLine; i <= table.endLine; i++) to += lines[i].length + 1;
  to -= 1;

  view.dispatch({
    changes: { from, to, insert: result }
  });

  return true;
}

function _deleteColumn(view) {
  const table = _findTableAtCursor(view);
  if (!table || table.rows[0].length <= 2) return false; // keep at least 1 data col

  const pos = view.state.selection.main.head;
  const doc = view.state.doc.toString();
  const lines = doc.split('\n');

  const currentLine = doc.slice(
    view.state.doc.lineAt(pos).from,
    view.state.doc.lineAt(pos).to
  );
  const colIdx = _cursorColumn(currentLine, pos - view.state.doc.lineAt(pos).from);

  let result = '';
  for (let i = table.startLine; i <= table.endLine; i++) {
    const cells = _splitTableRow(lines[i]);
    if (colIdx >= 0 && colIdx < cells.length) cells.splice(colIdx, 1);
    result += '| ' + cells.map(c => c.trim()).join(' | ') + ' |';
    if (i < table.endLine) result += '\n';
  }

  let from = 0;
  for (let i = 0; i < table.startLine; i++) from += lines[i].length + 1;
  let to = from;
  for (let i = table.startLine; i <= table.endLine; i++) to += lines[i].length + 1;
  to -= 1;

  view.dispatch({
    changes: { from, to, insert: result }
  });

  return true;
}

// ── Set column alignment ────────────────────────────────

function _setAlignment(view, alignment) {
  const table = _findTableAtCursor(view);
  if (!table) return false;

  const pos = view.state.selection.main.head;
  const doc = view.state.doc.toString();
  const lines = doc.split('\n');

  const currentLine = doc.slice(
    view.state.doc.lineAt(pos).from,
    view.state.doc.lineAt(pos).to
  );
  const colIdx = _cursorColumn(currentLine, pos - view.state.doc.lineAt(pos).from);

  // Update the separator row
  const sepLine = table.startLine + 1;
  let sepFrom = 0;
  for (let i = 0; i < sepLine; i++) sepFrom += lines[i].length + 1;
  let sepTo = sepFrom + lines[sepLine].length;

  const sepCells = _splitTableRow(lines[sepLine]);
  if (colIdx >= 0 && colIdx < sepCells.length) {
    const w = sepCells[colIdx].replace(/^:/, '').replace(/:$/, '').length;
    let dashes = '-'.repeat(Math.max(3, w));
    if (alignment === 'center') dashes = `:${dashes.slice(0, -1)}:`;
    else if (alignment === 'right') dashes = `${dashes.slice(0, -1)}:`;
    sepCells[colIdx] = dashes;
  }

  const newSep = '| ' + sepCells.join(' | ') + ' |';

  view.dispatch({
    changes: { from: sepFrom, to: sepTo, insert: newSep }
  });

  return true;
}

// ── Sort rows ───────────────────────────────────────────

function _sortRows(view, direction) {
  const table = _findTableAtCursor(view);
  if (!table || table.rows.length <= 3) return false; // need data rows

  const pos = view.state.selection.main.head;
  const doc = view.state.doc.toString();
  const lines = doc.split('\n');

  const currentLine = doc.slice(
    view.state.doc.lineAt(pos).from,
    view.state.doc.lineAt(pos).to
  );
  const colIdx = _cursorColumn(currentLine, pos - view.state.doc.lineAt(pos).from);

  const header = table.rows[0];
  const sep = table.rows[1];
  const data = table.rows.slice(2);

  // Sort data rows by the target column
  data.sort((a, b) => {
    const va = (a[colIdx] || '').toLowerCase();
    const vb = (b[colIdx] || '').toLowerCase();
    const cmp = va.localeCompare(vb, undefined, { numeric: true, sensitivity: 'base' });
    return direction === 'desc' ? -cmp : cmp;
  });

  // Reassemble
  const allRows = [header, sep, ...data];
  const formatted = [];
  const colCount = allRows[0].length;

  // Compute max widths
  const widths = new Array(colCount).fill(0);
  for (const row of allRows) {
    for (let i = 0; i < Math.min(row.length, colCount); i++) {
      widths[i] = Math.max(widths[i], row[i].length);
    }
  }

  for (let r = 0; r < allRows.length; r++) {
    if (r === 1) {
      const sepCells = allRows[1].map((c, i) => {
        const w = Math.max(3, widths[i]);
        const dashes = '-'.repeat(w);
        const isCenter = c.startsWith(':') && c.endsWith(':');
        const isRight = c.endsWith(':') && !c.startsWith(':');
        if (isCenter) return `:${dashes.slice(0, -1)}:`;
        if (isRight) return `${dashes.slice(0, -1)}:`;
        return dashes;
      });
      formatted.push(`| ${sepCells.join(' | ')} |`);
    } else {
      const cells = allRows[r].map((c, i) => c.padEnd(widths[i] || 0));
      formatted.push(`| ${cells.join(' | ')} |`);
    }
  }

  let from = 0;
  for (let i = 0; i < table.startLine; i++) from += lines[i].length + 1;
  let to = from;
  for (let i = table.startLine; i <= table.endLine; i++) to += lines[i].length + 1;
  to -= 1;

  view.dispatch({
    changes: { from, to, insert: formatted.join('\n') }
  });

  return true;
}

// ── Column detection from cursor position ───────────────

function _cursorColumn(lineText, colPos) {
  // _findTableAtCursor detects table lines with .trim(), so tolerate leading
  // indentation here too — otherwise an indented table always resolves to
  // column 0 and column ops (add/delete/sort/align) hit the wrong column.
  const lead = lineText.length - lineText.trimStart().length;
  if (lineText[lead] !== '|') return 0;
  let col = 0;
  let inCell = false;
  for (let i = lead; i < Math.min(colPos, lineText.length); i++) {
    if (lineText[i - 1] === '\\') continue; // `\|` is text, not a cell border
    if (lineText[i] === '|' && !inCell) {
      inCell = true;
    } else if (lineText[i] === '|' && inCell) {
      col++;
      inCell = true; // stay true for next cell start
    }
  }
  return col;
}

// ── Action dispatcher ───────────────────────────────────

function _handleTableAction(action) {
  const leaf = _activeLeaf();
  if (!leaf) return;

  const handle = getEditorHandle(leaf.id);
  if (!handle) {
    showToast(I18n.t('advanced_tables.no_editor') || 'Open a note with a table first');
    return;
  }

  const view = handle._view();
  if (!view) return;

  let ok = false;
  switch (action) {
    case 'format-table': ok = _formatTable(view); break;
    case 'align-left':   ok = _setAlignment(view, 'left'); break;
    case 'align-center': ok = _setAlignment(view, 'center'); break;
    case 'align-right':  ok = _setAlignment(view, 'right'); break;
    case 'add-row-before': ok = _addRow(view, 'before'); break;
    case 'add-row-after':  ok = _addRow(view, 'after'); break;
    case 'delete-row':   ok = _deleteRow(view); break;
    case 'add-col-before': ok = _addColumn(view, 'before'); break;
    case 'add-col-after':  ok = _addColumn(view, 'after'); break;
    case 'delete-col':   ok = _deleteColumn(view); break;
    case 'sort-asc':     ok = _sortRows(view, 'asc'); break;
    case 'sort-desc':    ok = _sortRows(view, 'desc'); break;
  }

  if (!ok && action !== 'format-table') {
    showToast(I18n.t('advanced_tables.no_table') || 'No table found at cursor');
  }
}
