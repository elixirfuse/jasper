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

  transaction(tx, origin) {
    if (!this.cm || !tx) return;
    const doc = this._doc();
    const spec = { scrollIntoView: true };
    const changes = [];
    if (typeof tx.replaceSelection === 'string') {
      const rep = this.cm.state.replaceSelection(tx.replaceSelection);
      changes.push(rep.changes);
      spec.selection = rep.selection;
      if (rep.effects) spec.effects = rep.effects;
    }
    if (Array.isArray(tx.changes)) {
      for (const c of tx.changes) {
        const f = _posToOffsetDoc(doc, c.from);
        const t = c.to ? _posToOffsetDoc(doc, c.to) : f;
        changes.push({ from: f, to: t, insert: String(c.text ?? c.insert ?? '') });
      }
    }
    if (changes.length) spec.changes = changes;
    const ES = window.JasperEditor?.EditorSelection || this.cm.state.selection.constructor;
    if (Array.isArray(tx.selections) && ES?.create && ES?.range) {
      spec.selection = ES.create(tx.selections.map(s =>
        ES.range(_posToOffsetDoc(doc, s.anchor), _posToOffsetDoc(doc, s.head || s.anchor))));
    } else if (tx.selection) {
      const a = _posToOffsetDoc(doc, tx.selection.from);
      const h = tx.selection.to ? _posToOffsetDoc(doc, tx.selection.to) : a;
      spec.selection = { anchor: a, head: h };
    }
    if (origin !== undefined) spec.userEvent = origin;
    this.cm.dispatch(spec);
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
    const map = {
      goStart: cmds?.cursorDocStart,
      goEnd: cmds?.cursorDocEnd,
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
