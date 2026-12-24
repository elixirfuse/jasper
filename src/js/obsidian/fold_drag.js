/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/fold_drag.js
   Part of the Obsidian API shim: app.foldManager (which parts of a note are
   folded) and app.dragManager (what is being dragged). Loads after app.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Folds ─────────────────────────────────────────────────────────────

function _foldApi() { return window.JasperEditor?.modules?.['@codemirror/language'] || null; }

// { folds: [{ from, to }], lines } with 0-based lines, Obsidian's shape.
function _foldInfoOf(cm) {
  const lang = _foldApi();
  if (!cm || !lang) return null;
  const doc = cm.state.doc;
  const folds = [];
  for (const it = lang.foldedRanges(cm.state).iter(); it.value; it.next()) {
    folds.push({ from: doc.lineAt(it.from).number - 1, to: doc.lineAt(it.to).number - 1 });
  }
  return { folds, lines: doc.lines };
}

// Fold exactly the lines `info` names. Info saved for another version of the
// text (its line count differs) is ignored, as in Obsidian.
function _applyFoldInfo(cm, info) {
  const lang = _foldApi();
  if (!cm || !lang || !Array.isArray(info?.folds) || info.lines !== cm.state.doc.lines) return;
  const effects = [];
  for (const it = lang.foldedRanges(cm.state).iter(); it.value; it.next()) {
    effects.push(lang.unfoldEffect.of({ from: it.from, to: it.to }));
  }
  for (const line of new Set(info.folds.map(f => f?.from))) {
    if (!Number.isInteger(line) || line < 0 || line >= cm.state.doc.lines) continue;
    const at = cm.state.doc.line(line + 1);
    const range = lang.foldable(cm.state, at.from, at.to);
    if (range) effects.push(lang.foldEffect.of(range));
  }
  if (effects.length) cm.dispatch({ effects });
}

// Fold info per path, in the vault's local storage under Obsidian's key.
// Jasper does not remember folds by itself, so load() answers only what a
// plugin saved.
class FoldManager {
  constructor(app) { this.app = app; }
  loadPath(path) { return this.app.loadLocalStorage(`note-fold-${path}`); }
  load(file) { return file ? this.loadPath(file.path) : null; }
  savePath(path, info) {
    this.app.saveLocalStorage(`note-fold-${path}`, info?.folds?.length ? info : null);
  }
  save(file, info) { if (file) this.savePath(file.path, info); }
}

// ── Drags ─────────────────────────────────────────────────────────────

// The browser hides a drag's data until the drop, so plugins read
// `dragManager.draggable` while the pointer moves.
class DragManager {
  constructor(app) {
    this.app = app;
    this.draggable = null;
    // Capture: the drop handler runs first (it is on the target), and dragend
    // comes after it.
    document.addEventListener('dragend', () => { this.draggable = null; }, true);
  }
  onDragStart(evt, draggable) {
    if (!draggable) return;
    this.draggable = draggable;
    const dt = evt?.dataTransfer;
    if (!dt) return;
    dt.effectAllowed = 'all';
    const file = draggable.file;
    // What Jasper's own drop targets read (canvas).
    if (draggable.type === 'file' && file?.path) {
      dt.setData('application/x-jasper-file', JSON.stringify({ rel_path: file.path, name: file.name }));
    }
    // Dropped on a note, the text goes in as is.
    if (!dt.getData('text/plain')) dt.setData('text/plain', this._textOf(draggable));
  }
  _textOf(draggable) {
    const link = f => this.app.fileManager.generateMarkdownLink(f, '');
    if (draggable.type === 'link') {
      const { linktext, title } = draggable;
      return title && title !== linktext ? `[[${linktext}|${title}]]` : `[[${linktext}]]`;
    }
    if (draggable.type === 'file' && draggable.file) return link(draggable.file);
    if (Array.isArray(draggable.files)) return draggable.files.filter(f => f instanceof TFile).map(link).join('\n');
    return String(draggable.title || '');
  }
  dragFile(_evt, file, source) {
    return { source, type: 'file', icon: 'lucide-file', title: file?.basename || file?.name || '', file };
  }
  dragFolder(_evt, folder, source) {
    return { source, type: 'folder', icon: 'lucide-folder', title: folder?.name || '', file: folder };
  }
  dragFiles(_evt, files, source) {
    return { source, type: 'files', icon: 'lucide-files', title: String(files?.length || 0), files };
  }
  dragLink(_evt, linktext, sourcePath, title, source) {
    const { path } = parseLinktext(String(linktext ?? ''));
    const file = this.app.metadataCache.getFirstLinkpathDest(path, sourcePath || '');
    return { source, type: 'link', icon: 'lucide-link', title: title || String(linktext ?? ''), linktext, sourcePath, file };
  }
  handleDrag(el, onStart) {
    el.draggable = true;
    el.addEventListener('dragstart', evt => {
      const draggable = onStart(evt);
      if (draggable) this.onDragStart(evt, draggable);
    });
  }
  // onDrop(evt, draggable, isOver) says whether it takes the drag: null, or
  // { action, dropEffect, hoverEl, hoverClass }. `always`: also for drags that
  // did not start in a plugin or the file list.
  handleDrop(el, onDrop, always) {
    const hover = { el: null, cls: '' };
    const setHover = (r) => {
      if (hover.el && hover.cls) hover.el.classList.remove(hover.cls);
      hover.el = r?.hoverEl || null;
      hover.cls = r?.hoverClass || '';
      if (hover.el && hover.cls) hover.el.classList.add(hover.cls);
    };
    const over = (evt) => {
      if (evt.defaultPrevented || !(always || this.draggable)) return;
      const r = onDrop(evt, this.draggable, true);
      setHover(r);
      if (!r) return;
      evt.preventDefault();
      if (r.dropEffect && evt.dataTransfer) evt.dataTransfer.dropEffect = r.dropEffect;
    };
    el.addEventListener('dragenter', over);
    el.addEventListener('dragover', over);
    el.addEventListener('dragleave', (evt) => { if (!el.contains(evt.relatedTarget)) setHover(null); });
    el.addEventListener('drop', (evt) => {
      setHover(null);
      if (evt.defaultPrevented || !(always || this.draggable)) return;
      const r = onDrop(evt, this.draggable, false);
      this.draggable = null;
      if (r) evt.preventDefault();
    });
  }
  // The hint text and highlight next to the pointer: Jasper draws neither.
  setAction(_text) {}
  updateHover(_el, _cls) {}
  updateSource(_els, _cls) {}
}

Object.defineProperties(App.prototype, Object.getOwnPropertyDescriptors({
  get foldManager() { return (this._foldManager ||= new FoldManager(this)); },
  get dragManager() { return (this._dragManager ||= new DragManager(this)); },
}));
