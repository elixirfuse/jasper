/* ═══════════════════════════════════════════════════════
   JASPER EDITOR — editor_commands.js
   Obsidian-style editor formatting and block insertion commands
   exposed to the command palette and slash commands.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _activeEditorView() {
  if (typeof getEditorHandle !== 'function' || typeof _activeLeaf !== 'function') return null;
  const leaf = _activeLeaf();
  if (!leaf) return null;
  const handle = getEditorHandle(leaf.id);
  if (!handle || typeof handle._view !== 'function') return null;
  const view = handle._view();
  return view && view.dom && view.dom.isConnected ? view : null;
}

function _editorSelectionFactory(editorState) {
  return (window.JasperEditor && window.JasperEditor.EditorSelection) || editorState.selection.constructor;
}

function _selectedLines(doc, selection) {
  const fromLine = doc.lineAt(selection.from).number;
  const toPos = selection.to > selection.from && selection.to === doc.lineAt(selection.to).from
    ? selection.to - 1
    : selection.to;
  const toLine = doc.lineAt(Math.max(selection.from, toPos)).number;
  const lines = [];
  for (let n = fromLine; n <= toLine; n++) lines.push(doc.line(n));
  return lines;
}

function _toggleBlockquote(view) {
  const { state: st } = view;
  const lines = _selectedLines(st.doc, st.selection.main);
  const allQuoted = lines.every(l => /^>\s?/.test(l.text));
  const changes = lines.map(l => {
    if (allQuoted) {
      const m = l.text.match(/^>\s?/);
      return m ? { from: l.from, to: l.from + m[0].length, insert: '' } : null;
    }
    return { from: l.from, to: l.from, insert: '> ' };
  }).filter(Boolean);
  if (changes.length) view.dispatch({ changes });
  view.focus();
}

function _toggleBulletList(view) {
  const { state: st } = view;
  const lines = _selectedLines(st.doc, st.selection.main);
  const allBulleted = lines.every(l => /^(\s*)[-*+]\s+/.test(l.text) && !/^\s*[-*+]\s+\[[ xX]\]\s*/.test(l.text));
  const changes = lines.map(l => {
    const m = l.text.match(/^(\s*)(?:[-*+]\s+(?:\[[ xX]\]\s*)?|\d+[.)]\s+)/);
    if (allBulleted) {
      const bm = l.text.match(/^(\s*)[-*+]\s+/);
      return bm ? { from: l.from + bm[1].length, to: l.from + bm[0].length, insert: '' } : null;
    }
    if (m) return { from: l.from + m[1].length, to: l.from + m[0].length, insert: '- ' };
    return { from: l.from, to: l.from, insert: '- ' };
  }).filter(Boolean);
  if (changes.length) view.dispatch({ changes });
  view.focus();
}

function _toggleNumberedList(view) {
  const { state: st } = view;
  const lines = _selectedLines(st.doc, st.selection.main);
  const allNumbered = lines.every(l => /^\s*\d+[.)]\s+/.test(l.text));
  const changes = lines.map((l, idx) => {
    const m = l.text.match(/^(\s*)(?:[-*+]\s+(?:\[[ xX]\]\s*)?|\d+[.)]\s+)/);
    if (allNumbered) {
      const nm = l.text.match(/^(\s*)\d+[.)]\s+/);
      return nm ? { from: l.from + nm[1].length, to: l.from + nm[0].length, insert: '' } : null;
    }
    const prefix = `${idx + 1}. `;
    if (m) return { from: l.from + m[1].length, to: l.from + m[0].length, insert: prefix };
    return { from: l.from, to: l.from, insert: prefix };
  }).filter(Boolean);
  if (changes.length) view.dispatch({ changes });
  view.focus();
}

function _toggleChecklist(view) {
  const { state: st } = view;
  const lines = _selectedLines(st.doc, st.selection.main);
  const changes = lines.map(l => {
    const checked = l.text.match(/^(\s*[-*+]\s+\[)[xX](\]\s*)/);
    if (checked) {
      const start = l.from + checked[1].length;
      return { from: start, to: start + 1, insert: ' ' };
    }
    const unchecked = l.text.match(/^(\s*[-*+]\s+\[) (\])(\s*)/);
    if (unchecked) {
      const start = l.from + unchecked[1].length;
      const needSpace = unchecked[3] ? '' : ' ';
      return { from: start, to: start + 1 + unchecked[2].length, insert: 'x]' + needSpace };
    }
    const bullet = l.text.match(/^(\s*)[-*+]\s+/);
    if (bullet) {
      return { from: l.from + bullet[1].length, to: l.from + bullet[0].length, insert: '- [ ] ' };
    }
    const num = l.text.match(/^(\s*)\d+[.)]\s+/);
    if (num) {
      return { from: l.from + num[1].length, to: l.from + num[0].length, insert: '- [ ] ' };
    }
    const indent = l.text.match(/^(\s*)/)[1];
    return { from: l.from + indent.length, to: l.from + indent.length, insert: '- [ ] ' };
  });
  if (changes.length) view.dispatch({ changes });
  view.focus();
}

function _setHeadingLevel(view, level) {
  const { state: st } = view;
  const lines = _selectedLines(st.doc, st.selection.main);
  const target = '#'.repeat(level) + ' ';
  const allSame = lines.every(l => l.text.startsWith(target));
  const changes = lines.map(l => {
    const existing = l.text.match(/^#{1,6}\s+/);
    if (allSame && existing) {
      return { from: l.from, to: l.from + existing[0].length, insert: '' };
    }
    if (existing) {
      return { from: l.from, to: l.from + existing[0].length, insert: target };
    }
    return { from: l.from, to: l.from, insert: target };
  });
  if (changes.length) view.dispatch({ changes });
  view.focus();
}

// What to put around a block inserted at `sel` so that it starts and ends on
// its own line. `apart`: the block also needs a blank line above it, or the
// line above joins it (`---` below text is a heading, a table row a paragraph).
// `open`: text right below would continue the block (table row, quote).
function _blockPads(st, sel, { apart = false, open = false } = {}) {
  const line = st.doc.lineAt(sel.from);
  const end = st.doc.lineAt(sel.to);
  const before = st.sliceDoc(line.from, sel.from);
  const after = st.sliceDoc(sel.to, end.to);
  let prefix = '';
  if (before.trim()) prefix = apart ? '\n\n' : '\n';
  else if (apart && (before || (line.number > 1 && st.doc.line(line.number - 1).text.trim()))) prefix = '\n';
  let suffix = '';
  if (after.trim()) suffix = open ? '\n\n' : '\n';
  else if (open && end.number < st.doc.lines && st.doc.line(end.number + 1).text.trim()) suffix = '\n';
  return { prefix, suffix };
}

function _insertCallout(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const { prefix, suffix } = _blockPads(st, sel, { open: true });
  const body = st.sliceDoc(sel.from, sel.to).split('\n').map(l => '> ' + l).join('\n');
  const insert = `${prefix}> [!note]\n${body}`;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert: insert + suffix },
    selection: { anchor: sel.from + insert.length },
  });
  view.focus();
}

function _insertCodeBlock(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const body = st.sliceDoc(sel.from, sel.to);
  const { prefix, suffix } = _blockPads(st, sel);
  const insert = prefix + '```\n' + body + '\n```' + suffix;
  const caret = sel.from + prefix.length + 4 + body.length;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: caret },
  });
  view.focus();
}

function _insertTable(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const ES = _editorSelectionFactory(st);
  const { prefix, suffix } = _blockPads(st, sel, { apart: true, open: true });
  const insert = prefix + '| Column 1 | Column 2 |\n| --- | --- |\n|  |  |' + suffix;
  const start = sel.from + prefix.length;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: ES.single(start + 2, start + 10),
  });
  view.focus();
}

function _insertHorizontalRule(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const { prefix } = _blockPads(st, sel, { apart: true });
  const insert = `${prefix}---\n`;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: sel.from + insert.length },
  });
  view.focus();
}

function _insertMathBlock(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const body = st.sliceDoc(sel.from, sel.to);
  const { prefix, suffix } = _blockPads(st, sel);
  const insert = prefix + '$$\n' + body + '\n$$' + suffix;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: sel.from + prefix.length + 3 + body.length },
  });
  view.focus();
}

function _insertFootnote(view) {
  const { state: st } = view;
  const docText = st.doc.toString();
  let maxId = 0;
  const re = /\[\^(\d+)\]/g;
  let m;
  while ((m = re.exec(docText)) !== null) {
    const n = parseInt(m[1], 10);
    if (n > maxId) maxId = n;
  }
  const nextId = maxId + 1;
  const ref = `[^${nextId}]`;
  const sel = st.selection.main;
  const docLen = st.doc.length;
  const tailSep = sel.to === docLen
    ? '\n\n'
    : (docText.endsWith('\n\n') ? '' : docText.endsWith('\n') ? '\n' : '\n\n');
  const def = `${tailSep}${ref}: `;
  const changes = [
    { from: sel.from, to: sel.to, insert: ref },
    { from: docLen, to: docLen, insert: def },
  ];
  const newCaret = docLen + (ref.length - (sel.to - sel.from)) + def.length;
  view.dispatch({
    changes,
    selection: { anchor: newCaret },
  });
  view.focus();
}

function _insertWikilink(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const body = st.sliceDoc(sel.from, sel.to);
  const insert = `[[${body}]]`;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: sel.from + 2 + body.length },
  });
  view.focus();
}

function _insertExternalLink(view) {
  const { state: st } = view;
  const sel = st.selection.main;
  const body = st.sliceDoc(sel.from, sel.to);
  const insert = `[${body}]()`;
  const caret = body ? sel.from + body.length + 3 : sel.from + 1;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: caret },
  });
  view.focus();
}

function _insertDateTime(view, mode) {
  const now = new Date();
  const pad = n => String(n).padStart(2, '0');
  const insert = mode === 'date'
    ? `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`
    : `${pad(now.getHours())}:${pad(now.getMinutes())}`;
  const sel = view.state.selection.main;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: sel.from + insert.length },
  });
  view.focus();
}

function handleEditorCommand(action) {
  switch (action) {
    case 'toggle-strikethrough':
      if (typeof wrapSelection === 'function') wrapSelection('~~');
      return true;
    case 'toggle-highlight':
      if (typeof wrapSelection === 'function') wrapSelection('==');
      return true;
    case 'toggle-code':
      if (typeof wrapSelection === 'function') wrapSelection('`');
      return true;
    case 'toggle-comment':
      if (typeof wrapSelection === 'function') wrapSelection('%%');
      return true;
    case 'toggle-blockquote': {
      const view = _activeEditorView();
      if (view) _toggleBlockquote(view);
      return true;
    }
    case 'toggle-bullet-list': {
      const view = _activeEditorView();
      if (view) _toggleBulletList(view);
      return true;
    }
    case 'toggle-numbered-list': {
      const view = _activeEditorView();
      if (view) _toggleNumberedList(view);
      return true;
    }
    case 'toggle-checklist': {
      const view = _activeEditorView();
      if (view) _toggleChecklist(view);
      return true;
    }
    case 'set-heading-1':
    case 'set-heading-2':
    case 'set-heading-3': {
      const view = _activeEditorView();
      if (view) _setHeadingLevel(view, Number(action.slice(-1)));
      return true;
    }
    case 'insert-callout': {
      const view = _activeEditorView();
      if (view) _insertCallout(view);
      return true;
    }
    case 'insert-code-block': {
      const view = _activeEditorView();
      if (view) _insertCodeBlock(view);
      return true;
    }
    case 'insert-table': {
      const view = _activeEditorView();
      if (view) _insertTable(view);
      return true;
    }
    case 'insert-horizontal-rule': {
      const view = _activeEditorView();
      if (view) _insertHorizontalRule(view);
      return true;
    }
    case 'insert-math-block': {
      const view = _activeEditorView();
      if (view) _insertMathBlock(view);
      return true;
    }
    case 'insert-footnote': {
      const view = _activeEditorView();
      if (view) _insertFootnote(view);
      return true;
    }
    case 'insert-wikilink': {
      const view = _activeEditorView();
      if (view) _insertWikilink(view);
      return true;
    }
    case 'insert-link': {
      const view = _activeEditorView();
      if (view) _insertExternalLink(view);
      return true;
    }
    case 'insert-current-date': {
      const view = _activeEditorView();
      if (view) _insertDateTime(view, 'date');
      return true;
    }
    case 'insert-current-time': {
      const view = _activeEditorView();
      if (view) _insertDateTime(view, 'time');
      return true;
    }
    default:
      return false;
  }
}
