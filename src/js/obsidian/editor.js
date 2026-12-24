/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/editor.js
   Obsidian Editor shim wrapping Jasper's live CM6 EditorView.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _posToOffsetDoc(doc, pos) {
  if (!doc) return 0;
  const lineNum = Math.max(1, Math.min((pos?.line | 0) + 1, doc.lines));
  const line = doc.line(lineNum);
  const ch = Math.max(0, Math.min(pos?.ch | 0, line.length));
  return line.from + ch;
}

function _offsetToPosDoc(doc, offset) {
  if (!doc) return { line: 0, ch: 0 };
  const clamped = Math.max(0, Math.min(offset | 0, doc.length));
  const line = doc.lineAt(clamped);
  return { line: line.number - 1, ch: clamped - line.from };
}

// toggleMarkdownFormatting types, as Obsidian names them.
const _EDITOR_FORMAT_MARKERS = Object.freeze({
  bold: '**', italic: '*', strikethrough: '~~', highlight: '==', code: '`', math: '$', comment: '%%',
});

class Editor {
  constructor(handleOrView, editorComponent) {
    if (handleOrView && typeof handleOrView._view === 'function') {
      this._handle = handleOrView;
      this.cm = handleOrView._view();
    } else {
      this._handle = null;
      this.cm = handleOrView || null;
    }
    this.editorComponent = editorComponent || null;
    this.containerEl = this.cm?.dom || null;
  }

  // In reading view there is no CodeMirror view: reads answer from the note's
  // text (empty answers would look like an empty note), writes do nothing.
  _doc() {
    if (this.cm) return this.cm.state?.doc || null;
    const Text = window.JasperEditor?.modules?.['@codemirror/state']?.Text;
    const data = this.editorComponent?.getViewData?.();
    return Text && typeof data === 'string' ? Text.of(data.split('\n')) : null;
  }

  getDoc() { return this; }
  refresh() { this.cm?.requestMeasure?.(); }
  getValue() { return this._doc()?.toString() ?? ''; }
  setValue(text) {
    if (!this.cm) return;
    this.cm.dispatch({
      changes: { from: 0, to: this.cm.state.doc.length, insert: String(text ?? '') },
    });
  }
  getLine(n) {
    const doc = this._doc();
    if (!doc) return '';
    const lineNum = (n | 0) + 1;
    if (lineNum < 1 || lineNum > doc.lines) return '';
    return doc.line(lineNum).text;
  }
  setLine(n, text) {
    const doc = this._doc();
    if (!doc || !this.cm) return;
    const lineNum = (n | 0) + 1;
    if (lineNum < 1 || lineNum > doc.lines) return;
    const line = doc.line(lineNum);
    this.cm.dispatch({ changes: { from: line.from, to: line.to, insert: String(text ?? '') } });
  }
  lineCount() { return this._doc()?.lines ?? 0; }
  lastLine() { return Math.max(0, this.lineCount() - 1); }

  posToOffset(pos) { return _posToOffsetDoc(this._doc(), pos); }
  offsetToPos(offset) { return _offsetToPosDoc(this._doc(), offset); }

  getCursor(string = 'head') {
    const doc = this._doc();
    const sel = this.cm?.state?.selection?.main;
    if (!doc || !sel) return { line: 0, ch: 0 };
    if (string === 'from') return _offsetToPosDoc(doc, sel.from);
    if (string === 'to') return _offsetToPosDoc(doc, sel.to);
    if (string === 'anchor') return _offsetToPosDoc(doc, sel.anchor);
    return _offsetToPosDoc(doc, sel.head);
  }

  setCursor(pos, ch) {
    if (!this.cm) return;
    const target = typeof pos === 'number' ? { line: pos, ch: ch || 0 } : pos;
    const off = this.posToOffset(target);
    this.cm.dispatch({ selection: { anchor: off, head: off }, scrollIntoView: true });
  }

  listSelections() {
    const doc = this._doc();
    const ranges = this.cm?.state?.selection?.ranges || [];
    if (!doc) return [];
    return ranges.map(r => ({
      anchor: _offsetToPosDoc(doc, r.anchor),
      head: _offsetToPosDoc(doc, r.head),
    }));
  }

  setSelection(anchor, head) {
    if (!this.cm) return;
    const a = this.posToOffset(anchor);
    const h = head ? this.posToOffset(head) : a;
    this.cm.dispatch({ selection: { anchor: a, head: h }, scrollIntoView: true });
  }

  setSelections(ranges, main) {
    if (!this.cm || !Array.isArray(ranges) || !ranges.length) return;
    const ES = window.JasperEditor?.EditorSelection || this.cm.state.selection.constructor;
    if (!ES?.create || !ES?.range) return;
    const cmRanges = ranges.map(r => ES.range(this.posToOffset(r.anchor), this.posToOffset(r.head || r.anchor)));
    this.cm.dispatch({ selection: ES.create(cmRanges, main || 0), scrollIntoView: true });
  }

  somethingSelected() {
    const sel = this.cm?.state?.selection?.main;
    return !!(sel && sel.from !== sel.to);
  }

  getSelection() {
    const sel = this.cm?.state?.selection?.main;
    const doc = this._doc();
    if (!doc || !sel) return '';
    return doc.sliceString(sel.from, sel.to);
  }

  replaceSelection(replacement, origin) {
    if (!this.cm) return;
    const tr = this.cm.state.replaceSelection(String(replacement ?? ''));
    this.cm.dispatch({ ...tr, userEvent: origin });
  }

  getRange(from, to) {
    const doc = this._doc();
    if (!doc) return '';
    return doc.sliceString(_posToOffsetDoc(doc, from), _posToOffsetDoc(doc, to));
  }

  replaceRange(replacement, from, to, origin) {
    if (!this.cm) return;
    const doc = this._doc();
    const f = _posToOffsetDoc(doc, from);
    const t = to ? _posToOffsetDoc(doc, to) : f;
    this.cm.dispatch({
      changes: { from: f, to: t, insert: String(replacement ?? '') },
      scrollIntoView: true,
      userEvent: origin,
    });
  }

  // `changes` name positions in the document as it is; `selection` and
  // `selections` name positions in the document the changes make.
  transaction(tx, origin) {
    if (!this.cm || !tx) return;
    const state = this.cm.state;
    const doc = state.doc;
    const spec = { scrollIntoView: true };
    const edits = (Array.isArray(tx.changes) ? tx.changes : []).map(c => {
      const f = _posToOffsetDoc(doc, c.from);
      return { from: f, to: c.to ? _posToOffsetDoc(doc, c.to) : f, insert: String(c.text ?? c.insert ?? '') };
    });
    let changes = state.changes(edits);
    if (typeof tx.replaceSelection === 'string') {
      const rep = state.replaceSelection(tx.replaceSelection);
      const repChanges = state.changes(rep.changes);
      const rest = changes.map(repChanges);
      changes = repChanges.compose(rest);
      if (rep.selection) spec.selection = rep.selection.map(rest);
      if (rep.effects) spec.effects = rep.effects;
    }
    if (!changes.empty) spec.changes = changes;
    const newDoc = changes.apply(doc);
    // Obsidian's shape is {from, to?}; {anchor, head} was read here before.
    const toRange = (r) => {
      const anchor = _posToOffsetDoc(newDoc, r.from || r.anchor);
      const end = r.to || r.head;
      return { anchor, head: end ? _posToOffsetDoc(newDoc, end) : anchor };
    };
    const ES = window.JasperEditor?.EditorSelection || state.selection.constructor;
    if (Array.isArray(tx.selections) && tx.selections.length && ES?.create && ES?.range) {
      spec.selection = ES.create(tx.selections.map(toRange).map(r => ES.range(r.anchor, r.head)));
    } else if (tx.selection) {
      spec.selection = toRange(tx.selection);
    }
    if (origin !== undefined) spec.userEvent = origin;
    this.cm.dispatch(spec);
  }

  // Every line the selections touch: all are read, then the changes `write`
  // returns are made as one edit. `ignoreEmpty` (on unless false) skips blank
  // lines, but not a lone one: it is what the user is on.
  processLines(read, write, ignoreEmpty = true) {
    const doc = this._doc();
    if (!doc || !this.cm) return;
    const lines = new Set();
    for (const r of this.cm.state.selection.ranges) {
      for (let n = doc.lineAt(r.from).number; n <= doc.lineAt(r.to).number; n++) lines.add(n - 1);
    }
    const seen = [...lines]
      .map(line => ({ line, text: this.getLine(line) }))
      .filter(l => !ignoreEmpty || lines.size === 1 || l.text.trim())
      .map(l => ({ ...l, value: read(l.line, l.text) }));
    const changes = seen.map(l => write(l.line, l.text, l.value)).filter(Boolean);
    if (changes.length) this.transaction({ changes });
  }

  wordAt(pos) {
    const doc = this._doc();
    if (!doc || !this.cm) return null;
    const w = this.cm.state.wordAt(_posToOffsetDoc(doc, pos));
    if (!w) return null;
    return { from: _offsetToPosDoc(doc, w.from), to: _offsetToPosDoc(doc, w.to) };
  }

  getScrollInfo() {
    const s = this.cm?.scrollDOM;
    if (!s) return { top: 0, left: 0, clientHeight: 0, clientWidth: 0, height: 0, width: 0 };
    return {
      top: s.scrollTop,
      left: s.scrollLeft,
      clientHeight: s.clientHeight,
      clientWidth: s.clientWidth,
      height: s.offsetHeight,
      width: s.offsetWidth,
    };
  }

  scrollTo(x, y) {
    const s = this.cm?.scrollDOM;
    if (!s) return;
    s.scrollTo(x ?? s.scrollLeft, y ?? s.scrollTop);
  }

  scrollIntoView(range, center) {
    if (!this.cm || !range) return;
    const EditorViewCls = window.JasperEditor?.modules?.['@codemirror/view']?.EditorView;
    const ES = window.JasperEditor?.EditorSelection;
    const from = this.posToOffset(range.from);
    const to = this.posToOffset(range.to || range.from);
    if (EditorViewCls?.scrollIntoView && ES?.range) {
      this.cm.dispatch({
        effects: EditorViewCls.scrollIntoView(ES.range(from, to), { y: center ? 'center' : 'nearest' }),
      });
    }
  }

  focus() { this.cm?.focus?.(); }
  blur() { this.cm?.contentDOM?.blur?.(); }
  hasFocus() { return !!this.cm?.hasFocus; }

  undo() {
    const cmds = window.JasperEditor?.modules?.['@codemirror/commands'];
    if (cmds?.undo && this.cm) cmds.undo(this.cm);
  }
  redo() {
    const cmds = window.JasperEditor?.modules?.['@codemirror/commands'];
    if (cmds?.redo && this.cm) cmds.redo(this.cm);
  }
  exec(command) {
    if (!this.cm) return;
    const cmds = window.JasperEditor?.modules?.['@codemirror/commands'];
    const lang = window.JasperEditor?.modules?.['@codemirror/language'];
    const map = {
      toggleFold: lang?.toggleFold,
      foldAll: lang?.foldAll,
      unfoldAll: lang?.unfoldAll,
      goStart: cmds?.cursorDocStart,
      goEnd: cmds?.cursorDocEnd,
      goUp: cmds?.cursorLineUp,
      goDown: cmds?.cursorLineDown,
      goLeft: cmds?.cursorCharLeft,
      goRight: cmds?.cursorCharRight,
      goWordLeft: cmds?.cursorGroupLeft,
      goWordRight: cmds?.cursorGroupRight,
      swapLineUp: cmds?.moveLineUp,
      swapLineDown: cmds?.moveLineDown,
      deleteLine: cmds?.deleteLine,
      newlineAndIndent: cmds?.insertNewlineAndIndent,
      indentMore: cmds?.indentMore,
      indentLess: cmds?.indentLess,
      undo: cmds?.undo,
      redo: cmds?.redo,
      selectAll: cmds?.selectAll,
    };
    const fn = map[command];
    if (typeof fn === 'function') fn(this.cm);
  }

  // Undocumented; Editing Toolbar's list buttons.
  indentList() { this.exec('indentMore'); }
  unindentList() { this.exec('indentLess'); }

  // Enter in Kanban's card editor: the next list item, or out of the list when
  // the item is empty. Outside a list, a new line with the same indent.
  newlineAndIndentContinueMarkdownList() {
    if (!this.cm) return;
    const { main } = this.cm.state.selection;
    const line = this.cm.state.doc.lineAt(main.head);
    const item = /^(\s*)(?:([-*+])|(\d{1,9})([.)]))(\s+)(\[.\]\s+)?/.exec(line.text);
    if (!item || main.head - line.from < item[0].length) { this.exec('newlineAndIndent'); return; }
    if (main.empty && item[0].length === line.text.length) {
      this.cm.dispatch({ changes: { from: line.from, to: line.to }, userEvent: 'input' });
      return;
    }
    const marker = item[2] || `${Number(item[3]) + 1}${item[4]}`;
    const insert = `\n${item[1]}${marker}${item[5]}${item[6] ? '[ ] ' : ''}`;
    this.cm.dispatch({
      changes: { from: main.from, to: main.to, insert },
      selection: { anchor: main.from + insert.length },
      scrollIntoView: true, userEvent: 'input',
    });
  }

  // Obsidian's runtime Editor has these though obsidian.d.ts does not list
  // them; Editing Toolbar's format buttons call them. They run Jasper's own
  // formatting commands on this editor's view, so a toolbar button and the
  // matching Jasper command make the same edit.
  toggleMarkdownFormatting(type) {
    const marker = _EDITOR_FORMAT_MARKERS[type];
    if (marker && this.cm && typeof wrapSelection === 'function') wrapSelection(marker, this.cm);
  }
  toggleBulletList() {
    if (this.cm && typeof _toggleBulletList === 'function') _toggleBulletList(this.cm);
  }
  toggleNumberList() {
    if (this.cm && typeof _toggleNumberedList === 'function') _toggleNumberedList(this.cm);
  }
  toggleCheckList(_cycle) {
    if (this.cm && typeof _toggleChecklist === 'function') _toggleChecklist(this.cm);
  }

  coordsAtPos(pos, _mode) {
    if (!this.cm?.coordsAtPos) return null;
    const r = this.cm.coordsAtPos(this.posToOffset(pos));
    return r ? { top: r.top, left: r.left, bottom: r.bottom, right: r.right } : null;
  }

  posAtCoords(x, y) {
    if (!this.cm?.posAtCoords) return null;
    const off = this.cm.posAtCoords({ x, y }, false);
    return off == null ? null : this.offsetToPos(off);
  }
}

window._syncEditorMetaFields = function _syncEditorMetaFields(leafId, handle) {
  if (!handle || typeof handle.setEditorMeta !== 'function') return;
  const app = window.__pluginApp;
  if (!app) return;
  const leaf = typeof window._getRootLeafById === 'function'
    ? window._getRootLeafById(leafId)
    : new WorkspaceLeaf(app, leafId);
  const v = leaf?.view;
  const mdView = (typeof MarkdownView === 'function' && v instanceof MarkdownView)
    ? v
    : new MarkdownView(leaf, leafId);
  const editor = mdView.editor || new Editor(handle, mdView);
  const jLeaf = typeof findNodeById === 'function' && state?.workspace
    ? findNodeById(state.workspace.root, leafId)
    : null;
  const tab = jLeaf?.tabs?.find(t => t.id === jLeaf.activeTabId);
  const livePreview = !(tab && typeof _tabIsSourceMode === 'function' && _tabIsSourceMode(tab));
  try {
    handle.setEditorMeta({ info: mdView, editor, livePreview });
  } catch (err) {
    console.warn('[plugins] _syncEditorMetaFields failed', err);
  }
};
