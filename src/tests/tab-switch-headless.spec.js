// Tab switches against the real index.html. Two bugs found live 2026-12-12:
// a switch rewrote the note with identical text (the editor's setDoc ran the
// edit path), and the properties panel could keep another note's frontmatter.
const { test, expect } = require('@playwright/test');

// Three notes in one leaf, metadata served by a stub the test can delay or fail.
async function boot(page) {
  await page.goto('/index.html');
  await page.evaluate(async () => {
    const T = window.__T = {
      disk: { 'A.md': 'alpha', 'B.md': 'bravo', 'C.md': 'charlie' },
      meta: {
        'A.md': { frontmatter: { owner: 'ann', due: '2026-01-02' }, tags: [] },
        'B.md': { frontmatter: { owner: 'bob', due: '2026-03-04' }, tags: [] },
        'C.md': { frontmatter: null, tags: [] },
      },
      writes: [], propWrites: [], metaDelay: {}, metaFail: new Set(),
      wait: (ms) => new Promise(r => setTimeout(r, ms)),
    };
    // The panel is skipped outside Tauri; the stub makes it run here.
    window.__TAURI__ = { core: { invoke: async () => null } };
    api.readFile = async path => T.disk[path];
    api.writeFile = async (path, text) => { T.writes.push([path, text]); T.disk[path] = text; };
    api.getTypesConfig = async () => ({ due: 'date' });
    api.getFileMetadata = async (path) => {
      await T.wait(T.metaDelay[path] || 0);
      if (T.metaFail.has(path)) throw new Error('metadata unavailable');
      return T.meta[path] || { frontmatter: null, tags: [] };
    };
    api.setFrontmatterProperty = async (path, key, value) => { T.propWrites.push([path, key, value]); };
    T.panel = (leafId) => {
      const el = _leafEl(leafId || state.workspace.root.id, 'properties-panel');
      return {
        hidden: el.classList.contains('hidden'),
        owner: [...el.querySelectorAll('.property-row')]
          .filter(r => r.querySelector('.property-key').textContent === 'owner')
          .map(r => r.querySelector('.property-value').textContent)[0] || null,
      };
    };
    T.clickTab = (id) => document.querySelector(`.tab[data-tab="${id}"]`).click();
    state.workspace = deserializeWorkspace({
      root: { kind: 'leaf', id: 'leaf-1', activeTabId: 'tab-a', tabs: ['A', 'B', 'C'].map(n =>
        ({ id: 'tab-' + n.toLowerCase(), title: n, type: 'md', path: n + '.md' })) },
      activeLeafId: 'leaf-1',
    });
    renderWorkspaceTree();
    await T.wait(300);
    // Visit every tab once so each has its text and the editor handle is reused.
    T.clickTab('tab-b'); await T.wait(300);
    T.clickTab('tab-c'); await T.wait(300);
    T.clickTab('tab-a'); await T.wait(900);
    T.writes.length = 0;
  });
}

test('switching tabs neither dirties nor rewrites a note', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    T.clickTab('tab-b');
    const dirtyAfterSwitch = state.workspace.root.tabs.map(t => !!t.dirty);
    await T.wait(900); // past the 500 ms save debounce
    return { dirtyAfterSwitch, writes: T.writes, shown: getEditorHandle('leaf-1').getDoc() };
  });
  expect(result.shown).toBe('bravo');
  expect(result.dirtyAfterSwitch).toEqual([false, false, false]);
  expect(result.writes).toEqual([]);
});

test('an edit made just before a switch is still saved, to its own note', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const view = getEditorHandle('leaf-1')._view();
    view.dispatch({ changes: { from: view.state.doc.length, insert: ' edited' } });
    T.clickTab('tab-b'); // inside the save debounce
    await T.wait(900);
    return { writes: T.writes, disk: T.disk };
  });
  expect(result.writes).toEqual([['A.md', 'alpha edited']]);
  expect(result.disk['B.md']).toBe('bravo');
});

test('an edit is saved when the next tab is not a note', async ({ page }) => {
  await boot(page);
  const writes = await page.evaluate(async () => {
    const T = window.__T;
    state.workspace.root.tabs.push({ id: 'tab-e', title: 'New tab', type: 'empty' });
    renderTabs('leaf-1');
    const view = getEditorHandle('leaf-1')._view();
    view.dispatch({ changes: { from: view.state.doc.length, insert: ' edited' } });
    T.clickTab('tab-e');
    await T.wait(900);
    return T.writes;
  });
  expect(writes).toEqual([['A.md', 'alpha edited']]);
});

test('undo cannot pull the previous note into the one just opened', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const { undo } = window.JasperEditor.modules['@codemirror/commands'];
    const view = getEditorHandle('leaf-1')._view();
    const out = {};

    // Undo history survives a re-render of the same note.
    view.dispatch({ changes: { from: view.state.doc.length, insert: ' edited' } });
    renderEditorForActiveTab('leaf-1');
    undo(view);
    out.sameNoteUndo = getEditorHandle('leaf-1').getDoc();
    await T.wait(900);
    T.writes.length = 0;

    T.clickTab('tab-b');
    undo(view);
    out.afterSwitchUndo = getEditorHandle('leaf-1').getDoc();
    await T.wait(900);
    out.writes = T.writes;
    out.disk = T.disk;
    return out;
  });
  expect(result.sameNoteUndo).toBe('alpha');
  expect(result.afterSwitchUndo).toBe('bravo');
  expect(result.writes).toEqual([]);
  expect(result.disk).toEqual({ 'A.md': 'alpha', 'B.md': 'bravo', 'C.md': 'charlie' });
});

test('a change on disk reloads the open note without writing it back', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    // What the watcher does when another program (or cloud sync) changes the file.
    T.disk['A.md'] = 'alpha from disk';
    _refreshCleanTabFromDisk(state.workspace.root, state.workspace.root.tabs[0]);
    await T.wait(900);
    return {
      shown: getEditorHandle('leaf-1').getDoc(),
      dirty: !!state.workspace.root.tabs[0].dirty,
      writes: T.writes,
    };
  });
  expect(result).toEqual({ shown: 'alpha from disk', dirty: false, writes: [] });
});

test('a plugin setViewData still reaches the editor change path', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    getEditorHandle('leaf-1').setDoc('from plugin');
    await T.wait(900);
    return T.writes;
  });
  expect(result).toEqual([['A.md', 'from plugin']]);
});

test('the properties panel follows the active tab', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const out = {};
    out.start = T.panel();
    T.clickTab('tab-b'); await T.wait(100);
    out.onB = T.panel();
    out.pathOnB = _leafEl('leaf-1', 'properties-panel').dataset.path;

    // A's slow answer must not land after the switch to B.
    T.metaDelay['A.md'] = 200;
    T.clickTab('tab-a'); T.clickTab('tab-b'); await T.wait(400);
    out.afterRace = T.panel();
    T.metaDelay = {};

    // B's metadata cannot be read: A's rows must not stay up under B.
    T.clickTab('tab-a'); await T.wait(100);
    T.metaFail.add('B.md');
    T.clickTab('tab-b'); await T.wait(100);
    out.onFailure = T.panel();
    T.metaFail.clear();

    // A non-note tab clears the panel even while a note's answer is pending.
    T.metaDelay['A.md'] = 200;
    T.clickTab('tab-a');
    state.workspace.root.tabs.push({ id: 'tab-g', title: 'Graph', type: 'graph' });
    renderTabs('leaf-1');
    T.clickTab('tab-g'); await T.wait(400);
    T.metaDelay = {};
    T.clickTab('tab-c'); await T.wait(100); // no frontmatter
    out.onC = T.panel();
    return out;
  });
  expect(result.start).toEqual({ hidden: false, owner: 'ann' });
  expect(result.onB).toEqual({ hidden: false, owner: 'bob' });
  expect(result.pathOnB).toBe('B.md');
  expect(result.afterRace).toEqual({ hidden: false, owner: 'bob' });
  expect(result.onFailure).toEqual({ hidden: true, owner: null });
  expect(result.onC).toEqual({ hidden: true, owner: null });
});

test('one pane rendering does not cancel another pane\'s properties', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const leaf2 = splitLeaf(state.workspace, 'leaf-1', 'vertical');
    // The second pane shows a note too: only a note tab fetches metadata.
    const pane2 = findNodeById(state.workspace.root, leaf2);
    pane2.tabs = [{ id: 'tab-c2', title: 'C', type: 'md', path: 'C.md', content: 'charlie' }];
    pane2.activeTabId = 'tab-c2';
    renderWorkspaceTree();
    await T.wait(300);
    const leaf1 = findNodeById(state.workspace.root, 'leaf-1');
    T.metaDelay['B.md'] = 200;
    leaf1.activeTabId = 'tab-b';
    renderTabs('leaf-1');
    renderEditorForActiveTab('leaf-1');
    renderPropertiesPanel(leaf2); // the other pane renders while B's answer is pending
    await T.wait(500);
    return T.panel('leaf-1');
  });
  expect(result).toEqual({ hidden: false, owner: 'bob' });
});

test('a date picked after the panel moved on is written to the note it was opened on', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    _leafEl('leaf-1', 'properties-panel').querySelector('.property-date').click();
    // .click() sends no mousedown, so the picker stays open, as it does for a
    // keyboard or plugin-driven switch.
    T.clickTab('tab-b'); await T.wait(100);
    const pickerOpen = !!document.querySelector('.date-picker');
    document.querySelector('.date-picker [data-dp="today"]').click();
    await T.wait(50);
    return { pickerOpen, onB: T.panel(), paths: T.propWrites.map(w => w[0] + ':' + w[1]) };
  });
  expect(result.pickerOpen).toBe(true);
  expect(result.onB).toEqual({ hidden: false, owner: 'bob' });
  expect(result.paths).toEqual(['A.md:due']);
});

// CM6 stores LF whatever the file has. An offset counted in the raw CRLF text
// lies past the end of a short document, so the load threw and the previous
// note stayed on screen under the new tab.
const CRLF_NOTE = '---\r\na: 1\r\nb: 2\r\nc: 3\r\n---\r\nhi';

test('a CRLF note with frontmatter opens with the caret at its body, and saves as itself', async ({ page }) => {
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  await boot(page);
  const result = await page.evaluate(async (note) => {
    const T = window.__T;
    const tab = state.workspace.root.tabs[1];
    T.disk['B.md'] = tab.content = note;
    T.clickTab('tab-b');
    const handle = getEditorHandle('leaf-1');
    const view = handle._view();
    const out = { shown: handle.getDoc(), caret: view.state.selection.main.head, raw: tab.content };
    view.dispatch({ changes: { from: view.state.selection.main.head, insert: 'X' } });
    await T.wait(900);
    out.writes = T.writes;
    return out;
  }, CRLF_NOTE);
  const lf = CRLF_NOTE.replace(/\r\n/g, '\n');
  expect(errors).toEqual([]);
  expect(result.shown).toBe(lf);
  expect(result.caret).toBe(lf.indexOf('hi'));
  expect(result.raw).toBe(CRLF_NOTE); // the save compare needs the file's own bytes
  expect(result.writes).toEqual([['B.md', lf.replace('hi', 'Xhi')]]);
});

test('a CRLF note opens when no editor is mounted, and a re-render keeps caret and undo', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async (note) => {
    const T = window.__T;
    const { undo } = window.JasperEditor.modules['@codemirror/commands'];
    unmountEditor('leaf-1');
    const tab = state.workspace.root.tabs[1];
    T.disk['B.md'] = tab.content = note + ' there\r\nmore';
    T.clickTab('tab-b');
    const view = getEditorHandle('leaf-1')._view();
    const out = { caret: view.state.selection.main.head };
    // Type and take it back by hand: the text equals the file, undo has history.
    const end = view.state.doc.length;
    view.dispatch({ changes: { from: end, insert: 'Z' }, selection: { anchor: end + 1 } });
    view.dispatch({ changes: { from: end, to: end + 1 }, selection: { anchor: 25 } });
    tab.content = T.disk['B.md'];
    renderEditorForActiveTab('leaf-1');
    out.sameView = getEditorHandle('leaf-1')._view() === view;
    out.caretAfter = view.state.selection.main.head;
    out.canUndo = undo(view);
    return out;
  }, CRLF_NOTE);
  expect(result).toEqual({ caret: 23, sameView: true, caretAfter: 25, canUndo: true });
});

test('a note the open editor cannot load gets a new editor, not the previous text', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const old = getEditorHandle('leaf-1');
    old.loadDoc = () => { throw new RangeError('no'); };
    T.clickTab('tab-b');
    const now = getEditorHandle('leaf-1');
    const out = { replaced: now !== old, shown: now.getDoc(), editors: document.querySelectorAll('.cm-editor').length };
    now._view().dispatch({ changes: { from: 0, insert: 'X' } });
    await T.wait(900);
    out.writes = T.writes;
    return out;
  });
  expect(result).toEqual({ replaced: true, shown: 'bravo', editors: 1, writes: [['B.md', 'Xbravo']] });
});

// One editor serves every tab of a pane, so "the view is still there" does not
// mean "the note is still there".
test('a paste that finishes after a tab switch never lands in the other note', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const toasts = [];
    window.showToast = (m) => toasts.push(m);
    const paste = (fill) => {
      const dt = new DataTransfer();
      fill(dt);
      getEditorHandle('leaf-1')._view().contentDOM.dispatchEvent(
        new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
    };
    const png = () => new File([new Uint8Array([1, 2, 3])], 'p.png', { type: 'image/png' });
    const out = {};

    // Image: the switch happens while the attachment is being written.
    let release;
    const paths = [];
    api.createAttachment = (rel) => { paths.push(rel); return new Promise(r => { release = () => r({ rel_path: 'p.png' }); }); };
    paste(dt => dt.items.add(png()));
    await T.wait(50);
    T.clickTab('tab-b');
    release();
    await T.wait(50);
    out.image = getEditorHandle('leaf-1').getDoc();
    out.imageToasts = toasts.length;

    // Image: the switch happens while the clipboard blob is being read. The
    // attachment belongs next to the note it was pasted into.
    T.clickTab('tab-a');
    state.vaultConfig = { attachment_default_location: 'current' };
    state.workspace.root.tabs[0].path = 'Sub/A.md';
    paste(dt => dt.items.add(png()));
    T.clickTab('tab-b');
    await T.wait(50);
    release();
    await T.wait(50);
    out.blob = getEditorHandle('leaf-1').getDoc();
    out.blobDir = paths[1].split('/')[0];
    state.workspace.root.tabs[0].path = 'A.md';

    // HTML, converted off the UI thread, with an embedded image.
    T.clickTab('tab-a');
    toasts.length = 0;
    window.__TAURI__.core.invoke = (cmd) => cmd === 'paste_html_to_markdown'
      ? new Promise(r => { release = () => r('**pasted**'); }) : Promise.resolve(null);
    paste(dt => dt.setData('text/html', '<b>pasted</b><img src="data:image/png;base64,AAAA">'));
    await T.wait(20);
    T.clickTab('tab-b');
    release();
    await T.wait(900);
    out.html = getEditorHandle('leaf-1').getDoc();
    out.htmlToasts = toasts.length;
    out.attachments = paths.length;
    out.writes = T.writes;

    // No switch: the paste still goes in.
    T.clickTab('tab-a');
    paste(dt => dt.setData('text/html', '<b>pasted</b>'));
    await T.wait(20);
    release();
    await T.wait(50);
    out.same = getEditorHandle('leaf-1').getDoc();
    return out;
  });
  expect(result.image).toBe('bravo');
  expect(result.imageToasts).toBe(1);
  expect(result.blob).toBe('bravo');
  expect(result.blobDir).toBe('Sub');
  expect(result.html).toBe('bravo');
  expect(result.htmlToasts).toBe(1);
  expect(result.attachments).toBe(2);
  expect(result.writes).toEqual([]);
  expect(result.same).toBe('**pasted**alpha');
});

test('a CRLF plain-text fallback paste is inserted, caret after it', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const handle = getEditorHandle('leaf-1');
    handle.setDoc('');
    const dt = new DataTransfer();
    dt.setData('text/html', '<!-- x --><style>p{}</style>');
    dt.setData('text/plain', 'l1\r\nl2\r\nl3');
    handle._view().contentDOM.dispatchEvent(
      new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
    await T.wait(50);
    return { doc: handle.getDoc(), caret: handle._view().state.selection.main.head };
  });
  expect(result).toEqual({ doc: 'l1\nl2\nl3', caret: 8 });
});

test('reading view toggled right after typing shows the new text', async ({ page }) => {
  await boot(page);
  const result = await page.evaluate(async () => {
    const T = window.__T;
    const out = {};
    const shown = () => _leafEl('leaf-1', 'editor-content').querySelector('.reading-view-body').textContent;
    const type = (text) => {
      const view = getEditorHandle('leaf-1')._view();
      view.dispatch({ changes: { from: view.state.doc.length, insert: text } });
    };
    // Like the backend: a write takes a moment, a render reads the disk.
    api.writeFile = async (path, text) => { await T.wait(60); T.writes.push([path, text]); T.disk[path] = text; };
    api.renderMarkdown = async (path) => { const t = T.disk[path]; await T.wait(5); return `<p>${t}</p>`; };
    api.renderMarkdownFragment = async (md) => `<p>${md}</p>`;

    type(' NEW');
    toggleReadingView();
    await T.wait(300);
    out.first = shown();
    out.writes = T.writes.length;
    toggleReadingView();

    // The save's own timer has fired already: it is on its way.
    type(' TWO');
    await T.wait(520);
    toggleReadingView();
    await T.wait(300);
    out.inFlight = shown();
    toggleReadingView();

    // The save fails: show what the tab holds, and do not keep it as the
    // rendering of the file.
    api.writeFile = async () => { throw { message: 'disk full' }; };
    window.showToast = () => {};
    type(' THREE');
    toggleReadingView();
    await T.wait(200);
    out.failed = shown();
    out.cached = state.workspace.root.tabs[0]._renderedHtml ?? null;

    // A link to a heading still scrolls there while the note is unsaved.
    const tab = state.workspace.root.tabs[0];
    api.renderMarkdownFragment = async () => '<h2>Far</h2>';
    tab._pendingSubpath = 'Far';
    renderEditorForActiveTab('leaf-1');
    await T.wait(50);
    out.pending = tab._pendingSubpath ?? null;
    return out;
  });
  expect(result.first).toBe('alpha NEW');
  expect(result.writes).toBe(1);
  expect(result.inFlight).toBe('alpha NEW TWO');
  expect(result.failed).toBe('alpha NEW TWO THREE');
  expect(result.cached).toBe(null);
  expect(result.pending).toBe(null);
});
