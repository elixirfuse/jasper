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

// Two panes over an in-memory vault: `panes.first` is focused.
const openPanes = async (page, files) => {
  await page.goto('/index.html');
  await page.evaluate((disk) => {
    window.__disk = disk;
    api.readFile = async (p) => {
      await new Promise(res => setTimeout(res, 30));
      if (!(p in disk)) throw { code: 'NotFound' };
      return disk[p];
    };
    api.writeFile = async (p, text) => { disk[p] = text; };
    api.createNote = async (p, text) => {
      if (p in disk) throw { code: 'AlreadyExists' };
      disk[p] = text;
    };
    api.createFolder = async (p) => { disk[p + '/'] = null; };
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', Object.keys(disk), '', '/v');
    state.workspace = createEmptyWorkspace();
    const first = state.workspace.root.id;
    const second = splitLeaf(state.workspace, first, 'horizontal');
    state.workspace.activeLeafId = first;
    renderWorkspaceTree();
    window.__panes = {
      first: window._getRootLeafById(first),
      second: window._getRootLeafById(second),
      show: (leaf) => {
        const l = findNodeById(state.workspace.root, leaf.id);
        return l.tabs.map(t => (t.id === l.activeTabId ? '*' : '') + (t.path || t.title));
      },
      focused: () => (state.workspace.activeLeafId === first ? 'first' : 'second'),
      line: (leaf) => {
        const s = getEditorHandle(leaf.id)._view().state;
        return s.doc.lineAt(s.selection.main.head).number;
      },
    };
  }, files);
};

const LINES = 'one\ntwo\n# Head\nfour\nfive\nsix ^blk\nseven';

test('workspace files are the ones the vault holds, with a parent', async ({ page }) => {
  await openPanes(page, { 'Dir/': null, 'Dir/a.md': LINES, 'pic.png': '' });
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const opened = [];
    app.workspace.on('file-open', f => opened.push(f));
    const held = app.vault.getAbstractFileByPath('Dir/a.md');
    await window.__panes.first.openFile(held);
    const files = [app.workspace.getActiveFile(), window.__panes.first.view.file, opened.at(-1)];
    await window.__panes.second.openFile(app.vault.getAbstractFileByPath('pic.png'));
    const pic = window.__panes.second.view.file;
    return {
      same: files.map(f => f === held),
      parents: files.map(f => f?.parent?.path),
      pic: pic === app.vault.getAbstractFileByPath('pic.png') && pic.parent.isRoot(),
    };
  });
  expect(r).toEqual({ same: [true, true, true], parents: ['Dir', 'Dir', 'Dir'], pic: true });
});

test('leaf.openFile opens in that leaf, loaded, at the 0-based line', async ({ page }) => {
  await openPanes(page, { 'a.md': LINES, 'b.md': 'b\n' + LINES, 'c.md': LINES });
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const { first, second, show, focused, line } = window.__panes;
    const file = p => app.vault.getAbstractFileByPath(p);
    const out = {};
    await first.openFile(file('a.md'));
    getEditorHandle(first.id)._view().focus();
    const before = document.activeElement;

    await second.openFile(file('b.md'), { active: false, eState: { line: 2 } });
    out.quiet = [show(first), show(second), focused(), document.activeElement === before];
    out.loaded = second.view.editor.getValue().startsWith('b\none');
    out.line = line(second);

    await second.openFile(file('b.md'), { eState: { line: 0 } });
    out.again = [show(second), focused(), line(second)];
    await second.openFile(file('c.md'), { active: false, eState: { subpath: '#Head' } });
    out.heading = [show(second), focused(), line(second)];
    await first.openFile(file('a.md'), { eState: { subpath: '#^blk' } });
    out.block = [focused(), line(first)];

    // Two opens at once: both wait for the one read.
    const tab = app.workspace.getLeaf('tab');
    const both = [tab.openFile(file('b.md')), tab.openFile(file('b.md'), { eState: { line: 3 } })];
    await both[1];
    out.twice = [show(first), line(first)];

    await second.setViewState({ type: 'markdown', state: { file: 'a.md' } });
    out.byState = [show(second), focused(), second.view.editor.getValue().startsWith('one')];
    // A file that is gone still settles.
    await second.openFile('gone.md');
    out.gone = true;
    return out;
  });
  expect(r).toEqual({
    quiet: [['*a.md'], ['*b.md'], 'first', true],
    loaded: true,
    line: 3,
    again: [['*b.md'], 'second', 1],
    heading: [['b.md', '*c.md'], 'second', 3],
    block: ['first', 6],
    twice: [['a.md', '*b.md'], 4],
    byState: [['b.md', 'c.md', '*a.md'], 'first', true],
    gone: true,
  });
});

test('openLinkText goes to the heading and creates a missing note', async ({ page }) => {
  await openPanes(page, { 'Dir/': null, 'Dir/a.md': LINES, 'b.md': LINES });
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const ws = app.workspace;
    const { first, show, line } = window.__panes;
    const out = {};
    await ws.openLinkText('b#Head', '');
    out.heading = [show(first), line(first)];
    await ws.openLinkText('#^blk', 'b.md');
    out.sameNote = [show(first), line(first)];
    await ws.openLinkText('b', '', false, { eState: { line: 4 } });
    out.viewState = line(first);

    await ws.openLinkText('2026-12-24', '', true);
    out.daily = [show(first), window.__disk['2026-12-24.md'], app.vault.getAbstractFileByPath('2026-12-24.md') === ws.getActiveFile()];
    app.vault.getConfig = k => (k === 'newFileLocation' ? 'current' : null);
    await ws.openLinkText('Next to a', 'Dir/a.md', false);
    await ws.openLinkText('New/Deep/x.md', 'Dir/a.md', false);
    out.made = Object.keys(window.__disk).slice(3);
    // The resolver cuts "cube^3" at the caret: the second click finds the note.
    await ws.openLinkText('cube^3', '', false);
    await ws.openLinkText('cube^3', '', false);
    out.caret = ws.getActiveFile().path;
    delete window.__disk['cube^3.md'];
    const tabs = show(first).length;
    await ws.openLinkText('missing.png', '', true);
    await ws.openLinkText('https://example.test/x', '', true);
    out.noTab = show(first).length === tabs && Object.keys(window.__disk).length === 3 + out.made.length;
    return out;
  });
  expect(r).toEqual({
    heading: [['*b.md'], 3],
    sameNote: [['*b.md'], 6],
    viewState: 5,
    daily: [['b.md', '*2026-12-24.md'], '', true],
    made: ['2026-12-24.md', 'Dir/Next to a.md', 'New/Deep/', 'New/Deep/x.md'],
    caret: 'cube^3.md',
    noTab: true,
  });
});

test('a heading link scrolls a note that opens in reading view', async ({ page }) => {
  await openPanes(page, { 'long.md': 'x' });
  const r = await page.evaluate(async () => {
    state.vaultConfig = { ...(state.vaultConfig || {}), default_view_mode: 'reading' };
    api.renderMarkdown = async () => '<p>x</p>'.repeat(200) + '<h1>Head</h1>' + '<p>y</p>'.repeat(200);
    await window.__pluginApp.workspace.openLinkText('long#Head', '');
    await new Promise(res => setTimeout(res, 500));
    const h = document.querySelector('.reading-view-body h1')?.getBoundingClientRect();
    return !!h && h.top >= 0 && h.top < innerHeight;
  });
  expect(r).toBe(true);
});

test('a sidebar view is opened once, and closed when its leaf shows another', async ({ page }) => {
  await openPanes(page, {});
  const r = await page.evaluate(async () => {
    const { ItemView, Plugin } = window.__obsidianModule;
    const app = window.__pluginApp;
    const log = [];
    let made = 0;
    class Side extends ItemView {
      constructor(leaf, type) { super(leaf); this.type = type; this.n = ++made; }
      getViewType() { return this.type; }
      getDisplayText() { return this.type; }
      async onOpen() { log.push(`open ${this.type}${this.n}`); await new Promise(res => setTimeout(res, 20)); }
      async setState(s) { log.push('state ' + JSON.stringify(s)); }
      async onClose() { log.push(`close ${this.type}${this.n}`); }
      onunload() { log.push(`unload ${this.type}${this.n}`); }
    }
    const p = new Plugin(app, { id: 'side', dir: '/tmp/side' });
    await p.load();
    p.registerView('one', leaf => new Side(leaf, 'one'));
    p.registerView('two', leaf => new Side(leaf, 'two'));
    const ws = app.workspace;
    const leaf = ws.getRightLeaf(false);
    await Promise.all([
      leaf.setViewState({ type: 'one', active: true }),
      leaf.setViewState({ type: 'one', active: true, state: { a: 1 } }),
    ]);
    const other = ws.getRightLeaf(false);
    await other.setViewState({ type: 'one', active: true });
    const shared = other.view === leaf.view && other.view.getViewType() === 'one';
    const count = ws.getLeavesOfType('one').length;
    const first = log.splice(0);
    await leaf.setViewState({ type: 'two', active: true });
    const swapped = log.splice(0);
    const panels = [...document.querySelectorAll('.plugin-sidebar-view')].map(e => e.id);
    ws.detachLeavesOfType('two');
    leaf.detach();
    const detached = log.splice(0);
    await other.setViewState({ type: 'one', active: true });
    p.unload();
    const last = log.splice(0);

    // A leaf that must first close a view that saves as it closes, while another
    // leaf opens the type it wants; and a view whose first opening failed.
    class Slow extends window.__obsidianModule.FileView {
      getViewType() { return 'slow'; }
      async onUnloadFile() { await new Promise(res => setTimeout(res, 30)); }
    }
    class Fails extends Side {
      async onOpen() { throw new Error('no network'); }
    }
    const q = new Plugin(app, { id: 'side2', dir: '/tmp/side2' });
    await q.load();
    q.registerView('slow', l => new Slow(l));
    q.registerView('one', l => new Side(l, 'one'));
    q.registerView('fails', l => new Fails(l, 'fails'));
    const busy = ws.getRightLeaf(false);
    await busy.setViewState({ type: 'slow' });
    await busy.view._loadFile(new window.__obsidianModule.TFile(app.vault, 'a.slow'));
    await Promise.all([busy.setViewState({ type: 'one' }), ws.getRightLeaf(false).setViewState({ type: 'one' })]);
    const raced = log.splice(0).filter(l => l.startsWith('open')).length;
    const bad = ws.getRightLeaf(false);
    const outcome = pr => pr.then(() => 'ok', e => e.message);
    const failing = [await outcome(bad.setViewState({ type: 'fails' })), await outcome(bad.setViewState({ type: 'fails', state: { a: 1 } }))];
    q.unload();
    return { shared, count, first, swapped, panels, detached, last, raced, failing, left: document.querySelectorAll('.plugin-sidebar-view').length };
  });
  expect(r).toEqual({
    shared: true,
    count: 1,
    first: ['open one1', 'state {}', 'state {"a":1}'],
    swapped: ['close one1', 'unload one1', 'open two2', 'state {}'],
    panels: ['panel-plugin-two'],
    detached: ['close two2', 'unload two2'],
    last: ['open one3', 'state {}', 'close one3', 'unload one3'],
    raced: 1,
    failing: ['no network', 'ok'],
    left: 0,
  });
});

test('a file view hears about every file it lets go of', async ({ page }) => {
  await openPanes(page, { 'A.pdfx': 'a', 'B.pdfx': 'b', 'A.txt': 'a', 'B.txt': 'b' });
  const r = await page.evaluate(async () => {
    const { FileView, TextFileView, Plugin } = window.__obsidianModule;
    const app = window.__pluginApp;
    const wait = ms => new Promise(res => setTimeout(res, ms));
    const log = [];
    const p = new Plugin(app, { id: 'fv', dir: '/tmp/fv' });
    class Pdf extends FileView {
      getViewType() { return 'pdfx'; }
      async onLoadFile(f) { log.push('load ' + f.path); } // no super, as plugins do
      async onUnloadFile(f) { await wait(20); log.push('unload ' + f.path); }
      async onClose() { log.push('close'); }
    }
    class Text extends TextFileView {
      getViewType() { return 'txt'; }
      async onUnloadFile(f) { log.push(`unload ${f.path}`); await wait(5); await this.save(); }
      async onClose() { log.push('close'); this.data = ''; }
    }
    p.registerView('pdfx', leaf => new Pdf(leaf));
    p.registerView('txt', leaf => new Text(leaf));
    const writes = [];
    const write = api.writeFile;
    api.writeFile = (path, text, base) => { writes.push(path + '=' + text); return write(path, text, base); };
    const runs = {};
    const side = async (type) => {
      const leaf = app.workspace.getRightLeaf(false);
      await leaf.setViewState({ type, state: { file: 'A.' + type }, active: true });
      return leaf;
    };

    let leaf = await side('pdfx');
    await leaf.view.setState({ file: 'A.pdfx' }, {}); // same file: not let go of
    await leaf.openFile(app.vault.getAbstractFileByPath('B.pdfx'));
    leaf.detach();
    await wait(60);
    runs.sidebar = log.splice(0);

    // Unsaved text goes to the file it was typed in, before the next loads.
    leaf = await side('txt');
    leaf.view.data = 'typed';
    leaf.view.requestSave();
    await leaf.view.setState({ file: 'B.txt' }, {});
    runs.switched = [leaf.view.data, writes.splice(0)];
    leaf.view.data = 'typed too';
    leaf.view.requestSave();
    leaf.detach();
    await wait(60);
    runs.closed = [new Set(writes.splice(0)).size, window.__disk['B.txt'], log.splice(0)];

    // In a pane: detach, then a tab closed over text the user gave up.
    const pane = app.workspace.getLeaf('tab');
    await pane.setViewState({ type: 'txt', state: { file: 'A.txt' }, active: true });
    await wait(100);
    pane.view.data = 'pane';
    pane.view.requestSave();
    pane.detach();
    await wait(100);
    runs.pane = [[...new Set(writes.splice(0))], log.splice(0)];
    await pane.setViewState({ type: 'txt', state: { file: 'A.txt' }, active: true });
    await wait(100);
    api.writeFile = async () => { writes.push('refused'); throw { code: 'Io', message: 'full' }; };
    pane.view.data = 'dropped';
    pane.view.requestSave();
    window.confirm = async () => true;
    const jLeaf = findNodeById(state.workspace.root, pane.id);
    const tabId = jLeaf.activeTabId;
    await closeWhenSaved(jLeaf.id, t => t.id === tabId, () => { writes.length = 0; closeTabInLeaf(state.workspace, jLeaf.id, tabId); _afterTreeMutation(jLeaf.id); });
    await wait(100);
    runs.dropped = [writes.splice(0), log.splice(0)];

    // Its file is deleted while a save is due: the note must stay deleted.
    api.writeFile = async (path, text) => { writes.push(path + '=' + text); };
    api.deleteEntry = async () => {};
    const last = app.workspace.getLeaf('tab');
    await last.setViewState({ type: 'txt', state: { file: 'B.txt' }, active: true });
    await wait(100);
    last.view.data = 'typed late';
    last.view.requestSave();
    await app.vault.delete(app.vault.getAbstractFileByPath('B.txt'));
    await wait(100);
    runs.deleted = [writes, log];
    return runs;
  });
  expect(r.sidebar).toEqual(['load A.pdfx', 'load A.pdfx', 'unload A.pdfx', 'load B.pdfx', 'unload B.pdfx', 'close']);
  expect(r.switched).toEqual(['b', ['A.txt=typed', 'A.txt=typed']]);
  expect(r.closed).toEqual([1, 'typed too', ['unload A.txt', 'unload B.txt', 'close']]);
  expect(r.pane).toEqual([['A.txt=pane'], ['unload A.txt', 'close']]);
  expect(r.dropped).toEqual([[], ['unload A.txt', 'close']]);
  expect(r.deleted).toEqual([[], ['unload B.txt', 'close']]);
});
