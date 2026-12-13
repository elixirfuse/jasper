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
