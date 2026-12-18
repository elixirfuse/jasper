// Plugin hooks checked against the real index.html: the standalone plugin
// fixtures load scripts in their own order and missed all three of these.
const { test, expect } = require('@playwright/test');

test('a plugin write reaches the open editor and is not saved over', async ({ page }) => {
  await page.goto('/index.html');
  const result = await page.evaluate(async () => {
    const wait = () => new Promise(r => setTimeout(r, 900));
    let disk = 'before';
    api.readFile = async () => disk;
    api.writeFile = async (_path, text) => { disk = text; };
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', ['Note.md'], '', '/v');
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    openFileInEditor('Note', 'Note.md');
    await wait();
    await app.vault.modify(app.vault.getAbstractFileByPath('Note.md'), 'after');
    await wait();
    return { disk, editor: getEditorHandle(state.workspace.root.id).getDoc() };
  });
  expect(result).toEqual({ disk: 'after', editor: 'after' });
});

test('plugin views mount, can take over a note, and hear about late indexing', async ({ page }) => {
  await page.goto('/index.html');
  const result = await page.evaluate(async () => {
    const wait = () => new Promise(r => setTimeout(r, 500));
    api.readFile = async () => 'card';
    api.writeFile = async () => {};
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', ['Board.md'], '', '/v');
    class Board extends window.__obsidianModule.ItemView {
      getViewType() { return 'board'; }
      getDisplayText() { return 'Board'; }
      async onOpen() { this.contentEl.textContent = 'board view'; }
    }
    app.viewRegistry.registerView('board', leaf => new Board(leaf));
    // What Kanban does: swap the view type when a note is opened as markdown.
    const proto = window.__obsidianModule.WorkspaceLeaf.prototype;
    const original = proto.setViewState;
    proto.setViewState = function (vs, e) {
      return original.call(this, vs.type === 'markdown' && vs.state?.file === 'Board.md'
        ? { ...vs, type: 'board' } : vs, e);
    };

    const heard = [];
    app.metadataCache.on('changed', f => heard.push('changed ' + f.path));
    app.metadataCache.on('resolve', f => heard.push('resolve ' + f.path));
    const snapshot = { files: { 'Board.md': { headings: [] } } };
    app.metadataCache._loadSnapshot(snapshot);
    app.metadataCache._loadSnapshot(snapshot); // unchanged: no repeat events

    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    openFileInEditor('Board', 'Board.md');
    await wait();
    const tab = state.workspace.root.tabs.find(t => t.id === state.workspace.root.activeTabId);
    const boardEditor = app.workspace.activeEditor;
    openFileInEditor('Note', 'Note.md');
    await wait();
    const editing = app.workspace.activeEditor?.file?.path;
    return { boardEditor, editing, heard, type: tab.type, text: document.querySelector('[data-role="view-plugin"]')?.textContent };
  });
  expect(result.heard).toEqual(['changed Board.md', 'resolve Board.md']);
  expect(result.boardEditor).toBeNull();
  expect(result.editing).toBe('Note.md');
  expect(result.type).toBe('board');
  expect(result.text).toContain('board view');
});

// Cold start: the restored note's editor is up before _bootPlugins creates the
// app. Dataview's inline queries stayed raw in it until the tab was switched.
test('an editor mounted before the plugin app still tells plugins its file', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    api.readFile = async () => 'text';
    api.writeFile = async () => {};
    window.__pluginApp = undefined;
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    openFileInEditor('Note', 'Note.md');
    await new Promise(res => setTimeout(res, 500));
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', ['Note.md'], '', '/v');
    const { editorInfoField, editorLivePreviewField } = window.__obsidianModule;
    const { ViewPlugin } = JasperEditor.modules['@codemirror/view'];
    const seen = [];
    app.workspace.registerEditorExtension(ViewPlugin.fromClass(class {
      constructor(v) { seen.push([v.state.field(editorInfoField).file?.path, v.state.field(editorLivePreviewField)]); }
    }));
    return seen;
  });
  expect(r).toEqual([['Note.md', true]]);
});

// Excalidraw's drawing area was 0 px tall: nothing gave a plugin view a height.
test('a plugin view fills its pane, in the main area and in a sidebar', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const wait = () => new Promise(res => setTimeout(res, 500));
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', [], '', '/v');
    class Filler extends window.__obsidianModule.ItemView {
      getViewType() { return 'filler'; }
      getDisplayText() { return 'Filler'; }
      async onOpen() {
        this.addAction('pencil', 'One', () => {});
        this.addAction('trash', 'Two', () => {});
        this.fill = this.contentEl.appendChild(document.createElement('div'));
        this.fill.style.height = '100%';
      }
    }
    app.viewRegistry.registerView('filler', leaf => new Filler(leaf));
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    const box = el => el.getBoundingClientRect();
    const measure = (view, pane) => ({
      fillShare: box(view.fill).height / box(pane).height,
      overflow: pane.scrollHeight - pane.clientHeight,
      header: box(view.headerEl).height,
      oneRow: new Set([...view.actionsEl.children].map(b => box(b).top)).size === 1,
    });
    const main = app.workspace.getLeaf(true);
    await main.setViewState({ type: 'filler', active: true });
    await wait();
    const out = { main: measure(main.view, document.querySelector('[data-role="view-plugin"]:not(.hidden)')) };
    const side = app.workspace.getRightLeaf(false);
    await side.setViewState({ type: 'filler', active: true });
    await wait();
    out.side = measure(side.view, document.querySelector('.plugin-sidebar-view'));
    out.accent = app.getAccentColor();
    return out;
  });
  expect(r.main.fillShare).toBeGreaterThan(0.8);
  expect(r.side.fillShare).toBeGreaterThan(0.8);
  expect([r.main.overflow, r.side.overflow]).toEqual([0, 0]);
  expect(r.main.header).toBe(40);
  expect(r.main.oneRow).toBe(true);
  expect(r.side.header).toBe(0);
  expect(r.accent).toMatch(/^#[0-9a-f]{6}$/);
});

// Templater registers CodeMirror 5 modes and hands one to StreamLanguage.
test('CodeMirror 5 modes can be defined and highlighted through', async ({ page }) => {
  await page.goto('/index.html');
  const result = await page.evaluate(() => {
    window._installObsidianDomHelpers();
    const CM = window.CodeMirror;
    CM.defineMode('words', () => ({
      startState: () => ({ n: 0 }),
      token: (stream, state) => { state.n++; stream.skipToEnd(); return 'keyword'; },
    }));
    CM.defineMIME('text/x-words', 'words');
    const mode = CM.getMode({}, 'text/x-words');
    const { StreamLanguage } = window.JasperEditor.modules['@codemirror/language'];
    const tree = StreamLanguage.define(mode).parser.parse('hello');
    return {
      name: mode.name,
      missing: CM.getMode({}, 'nope').name,
      copy: CM.copyState(mode, CM.startState(mode)),
      parsed: tree.length,
    };
  });
  expect(result).toEqual({ name: 'words', missing: 'null', copy: { n: 0 }, parsed: 5 });
});

test('editor right-click shows plugin items; workspace and setting helpers exist', async ({ page }) => {
  await page.goto('/index.html');
  await page.evaluate(async () => {
    api.readFile = async () => 'text';
    api.writeFile = async () => {};
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', ['Note.md'], '', '/v');
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    openFileInEditor('Note', 'Note.md');
    app.workspace.on('editor-menu', menu => menu.addItem(i => i.setTitle('From a plugin')));
  });
  await page.locator('.cm-content').dispatchEvent('contextmenu');
  await expect(page.locator('#context-menu')).toContainText('From a plugin');
  const result = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const ws = window.__pluginApp.workspace;
    const leaf = ws.createLeafInParent(ws.rightSplit, 0);
    leaf.setGroup('g');
    const setting = new O.Setting(document.createElement('div'))
      .addComponent(el => new O.ProgressBarComponent(el));
    return { group: leaf.group, components: setting.components.length };
  });
  expect(result).toEqual({ group: 'g', components: 1 });
});

test('pre-Lucide icon ids still draw', async ({ page }) => {
  await page.goto('/index.html');
  const missing = await page.evaluate(() => Object.keys(_LEGACY_ICONS)
    .filter(id => !window.__obsidianModule.getIcon(id)));
  expect(missing).toEqual([]);
});

test('Obsidian CSS variables resolve, and a community theme can override them', async ({ page }) => {
  await page.goto('/index.html');
  const result = await page.evaluate(() => {
    const read = v => getComputedStyle(document.body).getPropertyValue(v).trim();
    const names = ['--background-primary', '--background-secondary', '--background-modifier-border',
      '--background-modifier-hover', '--text-normal', '--text-muted', '--text-accent', '--text-on-accent',
      '--interactive-normal', '--interactive-hover', '--interactive-accent', '--font-interface',
      '--font-text', '--font-monospace', '--font-ui-small', '--icon-size', '--size-4-2',
      '--radius-s', '--radius-m', '--direction'];
    const missing = names.filter(n => !read(n));
    document.body.classList.add('theme-community', 'theme-dark');
    const style = document.head.appendChild(document.createElement('style'));
    style.textContent = 'body.theme-dark { --background-primary: rgb(1, 2, 3); }';
    return { missing, bg: read('--bg'), border: read('--border') !== '' };
  });
  expect(result).toEqual({ missing: [], bg: 'rgb(1, 2, 3)', border: true });
});

test('declarative settings tabs render, save, validate and navigate', async ({ page }) => {
  await page.goto('/index.html');
  await page.evaluate(() => {
    const O = window.__obsidianModule;
    const app = window.__pluginApp = new O.App();
    window.saved = [];
    window.log = [];
    const plugin = new O.Plugin(app, { id: 'editor', name: 'Declared' });
    plugin.settings = { on: false, size: 5, items: ['a', 'b'] };
    plugin.saveData = async data => { window.saved.push(JSON.parse(JSON.stringify(data))); };
    class Tab extends O.PluginSettingTab {
      display() { window.log.push('display'); }
      getSettingDefinitions() {
        return [
          { name: 'Enable', control: { type: 'toggle', key: 'on' } },
          { name: 'Only when on', visible: () => plugin.settings.on },
          { name: 'Size', control: { type: 'number', key: 'size', min: 1, max: 10 } },
          { name: 'Word', control: { type: 'text', key: 'word', validate: v => /\s/.test(v) ? 'No spaces.' : '' } },
          { type: 'list', heading: 'Items', addItem: { name: 'Add', action: () => window.log.push('add') },
            onReorder: (a, b) => { plugin.settings.items.splice(b, 0, ...plugin.settings.items.splice(a, 1)); window.log.push(`move ${a} ${b}`); },
            onDelete: i => { plugin.settings.items.splice(i, 1); this.update(); },
            items: plugin.settings.items.map(name => ({ name, action: i => window.log.push(`click ${name} ${i}`) })) },
          { type: 'page', name: 'More', items: [{ name: 'Deep row', render: () => () => window.log.push('cleanup') }] },
        ];
      }
    }
    plugin.addSettingTab(new Tab(app, plugin));
  });
  // The first-run vault picker covers the window.
  await page.getByRole('button', { name: 'Browse without a vault' }).click();
  await page.evaluate(() => window.__pluginApp.setting.openTabById('editor'));
  const content = page.locator('#settings-content');
  const row = name => content.locator('.settings-item', { has: page.locator(`.settings-item-label:text-is("${name}")`) });
  await expect(page.locator('#settings-plugin-tabs')).toHaveText('Declared');
  await expect(row('Only when on')).toBeHidden();
  await row('Enable').locator('.checkbox-container').click();
  await expect(row('Only when on')).toBeVisible();

  await row('Size').locator('input').fill('99');
  await row('Size').locator('input').press('Enter');
  await expect(row('Size').locator('.setting-error')).toBeVisible();
  await row('Word').locator('input').fill('a b');
  await expect(row('Word').locator('.setting-error')).toHaveText('No spaces.');

  await row('a').locator('[aria-label="Move down"]').click();
  await row('a').locator('.settings-item-label').click();
  await row('b').locator('[aria-label="Delete"]').click();
  await expect(row('b')).toHaveCount(0);

  await row('More').click();
  await expect(row('Deep row')).toBeVisible();
  await content.getByRole('button', { name: 'Back' }).click();
  await expect(row('Enable')).toBeVisible();

  const result = await page.evaluate(() => ({ log: window.log, size: window.saved.at(-1).size, on: window.saved[0].on }));
  expect(result).toEqual({ log: ['move 0 1', 'click a 1', 'cleanup'], size: 5, on: true });

  // The built-in Editor panel is not shadowed by a plugin with the id "editor".
  await page.locator('.settings-nav-item[data-tab="editor"]').click();
  await expect(row('Enable')).toHaveCount(0);
});
