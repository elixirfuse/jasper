// Members of Obsidian's app that Homepage, Templater, Iconize and Smart
// Connections call and Jasper did not have (corpus run of 2026-12-23), checked
// against the real index.html. The plugin snippets are the bundles' code with
// names restored.
const { test, expect } = require('@playwright/test');

// A vault of three notes and a folder, one pane, and a plugin app.
async function openVault(page) {
  await page.goto('/index.html');
  await page.evaluate(() => {
    window._installObsidianDomHelpers(); // a real plugin load installs them
    window.__disk = { 'A.md': 'text a', 'B.md': 'text b', 'Home.md': 'home', 'Dir/C.md': 'text c' };
    window.__writes = [];
    api.readFile = async p => window.__disk[p];
    api.writeFile = async (p, text) => { window.__writes.push([p, text]); window.__disk[p] = text; };
    api.createNote = async (p, text) => { window.__disk[p] = text; return { rel_path: p }; };
    state.vaultOpen = true;
    VAULT = [
      { type: 'folder', name: 'Dir', rel_path: 'Dir', depth: 0, open: false },
      { type: 'file', name: 'C.md', rel_path: 'Dir/C.md', depth: 1 },
      { type: 'file', name: 'A.md', rel_path: 'A.md', depth: 0 },
      { type: 'file', name: 'B.md', rel_path: 'B.md', depth: 0 },
      { type: 'file', name: 'Home.md', rel_path: 'Home.md', depth: 0 },
    ];
    renderFileTree();
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', _vaultPluginFileList(), '', '/v');
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    window.__tabs = () => _allTabs().map(t => t.path || t.type);
    window.__wait = ms => new Promise(r => setTimeout(r, ms));
    // Homepage's "Replace all open notes" (its `qe`).
    window.__replaceAll = async () => {
      const layout = app.workspace.getLayout();
      const id = 'e7a7b303c61786dc';
      layout.main = {
        id: '5324373015726ba8', type: 'split', direction: 'vertical',
        children: [{ id: '4509724f8bf84da7', type: 'tabs', children: [
          { id, type: 'leaf', state: { type: 'empty', state: {}, icon: 'lucide-file', title: 'New tab' } },
        ] }],
      };
      layout.active = id;
      await app.workspace.changeLayout(layout);
    };
  });
}

test('getLayout describes the open panes, and changeLayout puts the same layout back', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(async () => {
    const ws = window.__pluginApp.workspace;
    await openFileInEditor('A', 'A.md');
    await openFileInEditor('B', 'B.md', null, { splitDirection: 'horizontal' });
    const layout = ws.getLayout();
    // Excalidraw's leaf ids of the main area, to tell where a view is.
    const ids = node => (node.children ?? []).flatMap(c => (c.type === 'leaf' ? (c.id ? [c.id] : []) : ids(c)));
    const seen = {
      direction: layout.main.direction, // side by side is 'vertical' in Obsidian
      active: layout.active === state.workspace.activeLeafId,
      inMain: ids(layout.main).includes(ws.getLeaf(false).id),
      files: layout.main.children.map(t => t.children.map(l => l.state.state.file || l.state.type)),
      json: JSON.parse(JSON.stringify(layout)).main.type,
    };
    const before = _allTabs();
    await ws.changeLayout(JSON.parse(JSON.stringify(layout)));
    await window.__wait(300);
    const after = _allTabs();
    return {
      ...seen,
      sameTabs: after.length === before.length && after.every((t, i) => t === before[i]),
      shape: [state.workspace.root.kind, state.workspace.root.direction, state.workspace.root.children.length],
      shown: getAllLeafIds(state.workspace.root).map(id => getEditorHandle(id)?.getDoc()),
      activeFile: ws.getActiveFile().path,
    };
  });
  expect(r).toEqual({
    direction: 'vertical', active: true, inMain: true, files: [['empty', 'A.md'], ['B.md']],
    json: 'split', sameTabs: true, shape: ['split', 'horizontal', 2], shown: ['text a', 'text b'], activeFile: 'B.md',
  });
});

test('changeLayout opens the files a layout names', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(async () => {
    const ws = window.__pluginApp.workspace;
    const leaf = (id, file) => ({ id, type: 'leaf', state: { type: 'markdown', state: { file } } });
    await ws.changeLayout({
      main: { id: 'm', type: 'split', direction: 'horizontal', children: [
        { id: 't1', type: 'tabs', currentTab: 1, dimension: 75, children: [leaf('x', 'A.md'), leaf('y', 'B.md')] },
        { id: 't2', type: 'tabs', dimension: 25, children: [leaf('z', 'Home.md')] },
      ] },
      active: 'z',
    });
    await window.__wait(300);
    const { root } = state.workspace;
    const out = {
      direction: root.direction, sizes: root.sizes, tabs: window.__tabs(), active: ws.getActiveFile().path,
      shown: getAllLeafIds(root).map(id => getEditorHandle(id)?.getDoc()),
    };
    await ws.changeLayout({}); // nothing to show: the panes stay
    out.kept = window.__tabs();
    return out;
  });
  expect(r).toEqual({
    direction: 'vertical', sizes: [75, 25], tabs: ['A.md', 'B.md', 'Home.md'], active: 'Home.md',
    shown: ['text b', 'home'], kept: ['A.md', 'B.md', 'Home.md'],
  });
});

test('changeLayout saves the notes it closes, and asks before it drops text that cannot be saved', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(async () => {
    const type = async text => {
      await openFileInEditor('A', 'A.md');
      await window.__wait(300);
      getEditorHandle(state.workspace.activeLeafId)._view().dispatch({ changes: { from: 0, insert: text } });
    };
    const out = {};
    await type('typed ');
    await window.__replaceAll();
    out.saved = window.__disk['A.md'];
    out.replaced = window.__tabs();

    const asked = [];
    let answer = false;
    window.confirm = async msg => { asked.push(msg); return answer; };
    const write = api.writeFile;
    await type('more ');
    api.writeFile = async () => { throw { code: 'Io', message: 'disk full' }; };
    await window.__replaceAll();
    out.refused = [asked.length, window.__tabs(), _activeTab().content];
    answer = true;
    await window.__replaceAll();
    out.agreed = [asked.length, window.__tabs()];
    api.writeFile = write;
    await window.__wait(800);
    out.disk = window.__disk['A.md'];
    return out;
  });
  expect(r).toEqual({
    saved: 'typed text a', replaced: ['empty'],
    refused: [1, ['empty', 'A.md'], 'more typed text a'],
    agreed: [2, ['empty']], disk: 'typed text a',
  });
});

test('a plugin that patches runOpeningBehavior opens its note at launch, not on every plugin reload', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const out = { original: typeof app.runOpeningBehavior, runs: 0 };
    app.runOpeningBehavior = async () => {
      out.runs++;
      await window.__replaceAll();
      const leaf = app.workspace.getLeaf(false);
      await leaf.openFile(app.metadataCache.getFirstLinkpathDest('Home', '/') || app.vault.getFileByPath('Home.md'));
    };
    await openFileInEditor('A', 'A.md');
    _runPluginOpeningBehavior();
    await window.__wait(300);
    out.tabs = window.__tabs();
    app.runOpeningBehavior = async () => { throw new Error('plugin bug'); };
    _runPluginOpeningBehavior(); // must not surface as an unhandled rejection
    await window.__wait(50);
    return out;
  });
  expect(r).toEqual({ original: 'function', runs: 1, tabs: ['Home.md'] });
});

test('vault.getAvailablePath numbers a name that is taken', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(async () => {
    const { vault } = window.__pluginApp;
    const { normalizePath } = window.__obsidianModule;
    // Templater's create_new_note_from_template, in the vault root and a folder.
    const first = vault.getAvailablePath(normalizePath(`${vault.getRoot().path}/Untitled`), 'md');
    await vault.create(first, '');
    return [
      first,
      vault.getAvailablePath('Untitled', 'md'),
      vault.getAvailablePath('Dir/C', 'md'),
      vault.getAvailablePath('Dir/c', 'md'), // the same file on most disks
      vault.getAvailablePath('New folder', ''),
      vault.getAvailablePath('Dir', ''),
    ];
  });
  expect(r).toEqual(['Untitled.md', 'Untitled 1.md', 'Dir/C 1.md', 'Dir/c 1.md', 'New folder', 'Dir 1']);
});

test('leftSplit and rightSplit open and close the sidebars', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(() => {
    const { leftSplit, rightSplit } = window.__pluginApp.workspace;
    setRightPanel(false);
    setLeftPanel(true);
    const out = [];
    const note = () => out.push([leftSplit.collapsed, rightSplit.collapsed, document.getElementById('right-panel').classList.contains('collapsed')]);
    if (rightSplit?.collapsed) rightSplit.toggle(); // Smart Connections
    note();
    rightSplit.toggle(); leftSplit.toggle();
    note();
    rightSplit.expand(); rightSplit.expand(); leftSplit.expand();
    note();
    rightSplit.collapse(); leftSplit.collapse();
    note();
    return out;
  });
  expect(r).toEqual([[false, false, false], [true, true, true], [false, false, false], [true, true, true]]);
});

// Iconize's addAll: once per file explorer view, and only for a row that has
// one or two children.
async function addIcons(page, paths) {
  return page.evaluate(wanted => {
    const leaves = window.__pluginApp.workspace.getLeavesOfType('file-explorer');
    for (const leaf of leaves) {
      for (const path of ['settings', ...wanted]) {
        const item = leaf.view.fileItems[path];
        if (!item) continue;
        const titleEl = item.titleEl ?? item.selfEl;
        const innerEl = item.titleInnerEl ?? item.innerEl;
        if (titleEl.children.length !== 2 && titleEl.children.length !== 1) continue;
        titleEl.querySelector('.iconize-icon')?.remove();
        const icon = titleEl.createDiv();
        icon.classList.add('iconize-icon');
        icon.dataset.icon = path;
        titleEl.insertBefore(icon, innerEl);
      }
    }
    return leaves.length;
  }, paths);
}
const iconsShown = page => page.evaluate(() => [...document.querySelectorAll('#file-tree .iconize-icon')]
  .map(i => [i.closest('.file-item').dataset.path, i.dataset.icon, i.nextElementSibling.classList.contains('tree-item-inner')]));

test('icons a plugin puts on file explorer rows stay when the tree is drawn again', async ({ page }) => {
  await openVault(page);
  // The vault manager covers the page here, so a real click cannot reach the row.
  const toggleFolder = () => page.evaluate(() => document.querySelector('#file-tree [data-path="Dir"]').click());
  expect(await addIcons(page, ['A.md', 'Dir', 'Dir/C.md', 'gone.md'])).toBe(1);
  expect(await iconsShown(page)).toEqual([['Dir', 'Dir', true], ['A.md', 'A.md', true]]);

  await toggleFolder(); // C.md was in a closed folder
  const all = [['Dir', 'Dir', true], ['Dir/C.md', 'Dir/C.md', true], ['A.md', 'A.md', true]];
  expect(await iconsShown(page)).toEqual(all);
  await toggleFolder();
  expect(await iconsShown(page)).toEqual([all[0], all[2]]);
  await toggleFolder();
  expect(await iconsShown(page)).toEqual(all);
  await page.evaluate(() => { setFileTreeFilter('zzz'); setFileTreeFilter(''); });
  expect(await iconsShown(page)).toEqual(all);
});

test('row icons follow a rename, go with a deleted file, and go when plugins unload', async ({ page }) => {
  await openVault(page);
  await addIcons(page, ['A.md', 'B.md', 'Dir/C.md']);
  const rows = await page.evaluate(() => {
    const { vault } = window.__pluginApp;
    const heard = [];
    vault.on('rename', f => heard.push(!!document.querySelector(`#file-tree [data-path="${f.path}"]`)));
    const rename = (from, to) => {
      vault._noteRenamed(from, to);
      for (const n of VAULT) if (n.rel_path === from || n.rel_path.startsWith(from + '/')) n.rel_path = to + n.rel_path.slice(from.length);
    };
    rename('A.md', 'A2.md');
    rename('Dir', 'Dir2');
    // B.md is deleted, and another note gets its name later.
    const b = VAULT.find(n => n.rel_path === 'B.md');
    VAULT = VAULT.filter(n => n !== b);
    vault._afterDelete(vault.getFileByPath('B.md'));
    VAULT[0].open = true;
    renderFileTree();
    VAULT.push(b);
    window.__pluginApp._fileList = _vaultPluginFileList();
    renderFileTree();
    return heard;
  });
  expect(rows).toEqual([true, true]); // Iconize looks the row up by its new path
  expect(await iconsShown(page)).toEqual([['Dir2/C.md', 'Dir/C.md', true], ['A2.md', 'A.md', true]]);
  await page.evaluate(() => { window.__pluginApp._teardownPluginRegistrations(); renderFileTree(); });
  expect(await iconsShown(page)).toEqual([]);
});

test('the file explorer leaf lists every file, reveals a path, and cannot be closed', async ({ page }) => {
  await openVault(page);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const [leaf] = app.workspace.getLeavesOfType('file-explorer');
    const out = {
      type: leaf.view.getViewType(),
      same: app.workspace.getLeavesOfType('file-explorer')[0].view === leaf.view,
      paths: Object.values(leaf.view.fileItems).map(i => i.file.path).sort(),
      isRootLeaf: false,
    };
    app.workspace.iterateRootLeaves(l => { if (l === leaf) out.isRootLeaf = true; });
    setLeftPanel(false);
    // Excalidraw, Importer, Claudian.
    await app.workspace.revealLeaf(leaf);
    leaf.view.revealInFolder(app.vault.getFileByPath('Dir/C.md'));
    out.revealed = [state.leftPanelOpen, document.getElementById('panel-file-explorer').classList.contains('active'),
      !!document.querySelector('#file-tree [data-path="Dir/C.md"]')];
    app.workspace.detachLeavesOfType('file-explorer');
    out.left = app.workspace.getLeavesOfType('file-explorer').length;
    state.corePluginStates = { ...(state.corePluginStates || {}), files: false };
    out.disabled = app.workspace.getLeavesOfType('file-explorer').length;
    return out;
  });
  expect(r).toEqual({
    type: 'file-explorer', same: true, paths: ['A.md', 'B.md', 'Dir', 'Dir/C.md', 'Home.md'], isRootLeaf: false,
    revealed: [true, true, true], left: 1, disabled: 0,
  });
});
