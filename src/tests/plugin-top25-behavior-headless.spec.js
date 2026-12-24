// Members the 25 most used plugins call that Jasper had but that did the
// wrong thing (audit of 2026-12-23): split direction, pinning, hover-link,
// paste, drop and typing events, folding.
const { test, expect } = require('@playwright/test');
const { openVault } = require('./plugin-api-vault.js');

test.beforeEach(({ page }) => openVault(page));

test('a split goes right by default and below on request, before or after', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace } = window.__pluginApp;
    const shape = async (open) => {
      state.workspace = createEmptyWorkspace();
      renderWorkspaceTree();
      await openFileInEditor('A', 'A.md');
      const first = workspace.activeLeaf;
      const leaf = open(first);
      await leaf.openFile(window.__pluginApp.vault.getFileByPath('B.md'));
      const el = id => document.querySelector(`[data-leaf-id="${id}"]`).getBoundingClientRect();
      const a = el(first._jasperLeafId);
      const b = el(leaf._jasperLeafId);
      return b.left >= a.right - 1 ? 'right' : b.top >= a.bottom - 1 ? 'below'
        : a.left >= b.right - 1 ? 'left' : a.top >= b.bottom - 1 ? 'above' : 'same';
    };
    return {
      default: await shape(() => workspace.getLeaf('split')),
      vertical: await shape(() => workspace.getLeaf('split', 'vertical')),
      horizontal: await shape(() => workspace.getLeaf('split', 'horizontal')),
      active: await shape(() => workspace.splitActiveLeaf('horizontal')),
      bySplit: await shape(l => workspace.createLeafBySplit(l, 'vertical')),
      before: await shape(l => workspace.createLeafBySplit(l, 'vertical', true)),
      above: await shape(l => workspace.createLeafBySplit(l, 'horizontal', true)),
    };
  });
  expect(r).toEqual({
    default: 'right', vertical: 'right', horizontal: 'below', active: 'below', bySplit: 'right', before: 'left', above: 'above',
  });
});

test('pinning a leaf pins its tab, and the tab is then left alone', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace, vault } = window.__pluginApp;
    await openFileInEditor('A', 'A.md');
    const leaf = workspace.activeLeaf;
    const events = [];
    leaf.on('pinned-change', p => events.push(p));
    const before = 'pinned' in leaf.getViewState();
    leaf.setPinned(true);
    const pinned = [leaf.pinned, leaf.getViewState().pinned, _activeTab().pinned];
    const other = workspace.getUnpinnedLeaf();
    await other.openFile(vault.getFileByPath('B.md'));
    const tabs = window.__tabs();
    _activeLeaf().activeTabId = _activeLeaf().tabs.find(t => t.path === 'A.md').id;
    await leaf.setViewState({ ...leaf.getViewState(), pinned: false });
    leaf.togglePinned();
    leaf.togglePinned();
    return { before, pinned, tabs, events, after: leaf.pinned };
  });
  expect(r.before).toBe(false);
  expect(r.pinned).toEqual([true, true, true]);
  expect(r.tabs).toEqual(expect.arrayContaining(['A.md', 'B.md']));
  expect(r.events).toEqual([true, false, true, false]);
  expect(r.after).toBe(false);
});

test('a leaf switches between reading, live preview and source', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace } = window.__pluginApp;
    await openFileInEditor('A', 'A.md');
    const { leaf } = workspace.activeLeaf.view;
    const set = async (st) => {
      await leaf.setViewState({ type: 'markdown', state: { ...leaf.view.getState(), ...st } });
      const s = leaf.view.getState();
      return [s.mode, s.source, leaf.view.getMode(), leaf.view.currentMode.type];
    };
    return [await set({ mode: 'preview' }), await set({ mode: 'source', source: true }), await set({ mode: 'source', source: false })];
  });
  expect(r).toEqual([
    ['preview', expect.any(Boolean), 'preview', 'preview'],
    ['source', true, 'source', 'source'],
    ['source', false, 'source', 'source'],
  ]);
});

test('hover-link opens a preview, with the key unless the source needs none', async ({ page }) => {
  const r = await page.evaluate(async () => {
    window.__TAURI__ = { core: { invoke: async () => '<p>x</p>' } };
    const { workspace } = window.__pluginApp;
    const link = document.body.appendChild(Object.assign(document.createElement('a'), { textContent: 'C' }));
    link.style.cssText = 'position:fixed;top:40px;left:40px;z-index:9999';
    const previews = () => document.querySelectorAll('.page-preview').length;
    const parent = { hoverPopover: null };
    const hover = (source, mod) => workspace.trigger('hover-link', {
      event: new MouseEvent('mouseover', { ctrlKey: mod }), source, hoverParent: parent, targetEl: link, linktext: 'C', sourcePath: 'A.md',
    });
    const close = async () => {
      link.dispatchEvent(new MouseEvent('mouseleave'));
      return window.__until(() => previews() === 0);
    };
    workspace.registerHoverLinkSource('my-list', { display: 'Mine', defaultMod: false });
    const out = {};
    hover('other', false);
    await window.__wait(500);
    out.withoutKey = previews();
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control' }));
    out.keyLater = await window.__until(() => previews() === 1 && !!parent.hoverPopover?.hoverEl);
    out.hoverEl = parent.hoverPopover.hoverEl.classList.contains('page-preview');
    hover('other', true); // mouseover repeats while the pointer is on the link
    await window.__wait(400);
    out.repeated = previews();
    out.closed = await close();
    out.released = parent.hoverPopover;
    hover('my-list', false);
    out.noKeyNeeded = await window.__until(() => previews() === 1);
    await close();
    hover('other', true);
    link.dispatchEvent(new MouseEvent('mouseleave'));
    await window.__wait(500);
    out.leftEarly = previews();
    return out;
  });
  expect(r).toEqual({
    withoutKey: 0, keyLater: true, hoverEl: true, repeated: 1, closed: true, released: null, noKeyNeeded: true, leftEarly: 0,
  });
});

test('editor-paste and editor-drop reach plugins first, which can take them over', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace } = window.__pluginApp;
    await openFileInEditor('A', 'A.md');
    const { cm } = workspace.activeEditor.editor;
    const seen = [];
    const fire = (type) => {
      const dt = new DataTransfer();
      dt.setData('text/plain', 'PASTED');
      const e = type === 'paste'
        ? new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })
        : new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true });
      cm.contentDOM.dispatchEvent(e);
      return e.defaultPrevented;
    };
    let take = true;
    for (const type of ['paste', 'drop']) {
      workspace.on(`editor-${type}`, (e, editor, view) => {
        seen.push([type, editor === workspace.activeEditor.editor, view.file.path]);
        if (take) { e.preventDefault(); editor.replaceSelection(`<${type}>`); }
      });
    }
    fire('paste');
    fire('drop');
    const taken = cm.state.doc.toString();
    take = false;
    fire('paste');
    await window.__wait(50);
    return { seen, taken, after: cm.state.doc.toString() };
  });
  expect(r.seen).toEqual([['paste', true, 'A.md'], ['drop', true, 'A.md'], ['paste', true, 'A.md']]);
  expect(r.taken).toContain('<paste>');
  expect(r.taken).toContain('<drop>');
  expect(r.taken).not.toContain('PASTED');
  expect(r.after.match(/PASTED/g)).toHaveLength(1);
});

test('quick-preview carries the unsaved text', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace } = window.__pluginApp;
    await openFileInEditor('A', 'A.md');
    const seen = [];
    workspace.on('quick-preview', (file, text) => seen.push([file.path, text]));
    workspace.activeEditor.editor.replaceRange('new ', { line: 0, ch: 0 });
    await window.__until(() => seen.length);
    return seen;
  });
  expect(r).toEqual([['A.md', 'new text a']]);
});

test('fold commands fold, and the folds can be read, saved and put back', async ({ page }) => {
  const r = await page.evaluate(async () => {
    window.__disk['A.md'] = '# One\ntext\nmore\n# Two\nend\nlast';
    const app = window.__pluginApp;
    await openFileInEditor('A', 'A.md');
    const { editor } = app.workspace.activeEditor;
    const { currentMode, file } = app.workspace.activeLeaf.view;
    const { forceParsing } = window.JasperEditor.modules['@codemirror/language'];
    forceParsing?.(editor.cm, editor.cm.state.doc.length, 1000);
    const out = {};
    editor.setCursor({ line: 0, ch: 0 });
    editor.exec('toggleFold');
    out.toggled = currentMode.getFoldInfo();
    editor.exec('unfoldAll');
    out.none = currentMode.getFoldInfo().folds;
    editor.exec('foldAll');
    out.all = currentMode.getFoldInfo();
    app.foldManager.save(file, out.all);
    out.saved = app.foldManager.load(file);
    editor.exec('unfoldAll');
    currentMode.applyFoldInfo(out.saved);
    out.applied = currentMode.getFoldInfo();
    currentMode.applyFoldInfo({ folds: [], lines: 99 }); // of another version of the note
    out.otherVersion = currentMode.getFoldInfo().folds.length;
    app.foldManager.save(file, { folds: [], lines: 6 });
    out.cleared = app.foldManager.load(file);
    return out;
  });
  const all = { folds: [{ from: 0, to: 2 }, { from: 3, to: 5 }], lines: 6 };
  expect(r.toggled).toEqual({ folds: [{ from: 0, to: 2 }], lines: 6 });
  expect(r.none).toEqual([]);
  expect(r.all).toEqual(all);
  expect(r.saved).toEqual(all);
  expect(r.applied).toEqual(all);
  expect(r.otherVersion).toBe(2);
  expect(r.cleared).toBeNull();
});

test('setEphemeralState moves within the open note', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace } = window.__pluginApp;
    await openFileInEditor('A', 'A.md');
    const leaf = workspace.activeLeaf;
    const { view } = leaf;
    view.editor.setValue('one\ntwo\n# Head\nfour\nfive');
    const input = document.body.appendChild(document.createElement('input'));
    input.focus();
    const out = {};
    const line = () => view.editor.getCursor().line;
    leaf.setEphemeralState({ line: 3 });
    out.line = [line(), document.activeElement === input];
    leaf.setEphemeralState({ subpath: '#Head', focus: true });
    out.heading = [line(), view.editor.hasFocus()];
    view.setEphemeralState({ match: { content: '', matches: [[4, 7]] } });
    out.match = view.editor.getSelection();
    view.setEphemeralState({ match: { content: '', matches: [[4, 9999]] } });
    out.clamped = view.editor.getSelection().endsWith('five');
    view.setEphemeralState({ rename: 'all' });
    await new Promise(done => setTimeout(done, 150));
    out.title = document.activeElement === view.inlineTitleEl;
    view.setEphemeralState(null);
    return out;
  });
  expect(r).toEqual({ line: [3, true], heading: [2, true], match: 'two', clamped: true, title: true });
});
