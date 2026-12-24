// Members and exports the 25 most used plugins call that Jasper did not have
// (audit of 2026-12-23), against the real index.html.
const { test, expect } = require('@playwright/test');
const { openVault } = require('./plugin-api-vault.js');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));
test.beforeEach(({ page }) => openVault(page, {
  'P.md': '---\nup: "[[A]]"\nrelated:\n  - "[[B|bee]]"\n  - plain\nweb: "[x](https://a.b)"\ntags: [Work, work/x]\naliases: [Pea]\n---\n# Title\n\npara [[Gone]] #work\n\n- one ^id1\n- two\n',
}));

test('workspace: side leaves, saving the layout, containers', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const m = window.__obsidianModule;
    const app = window.__pluginApp;
    const { workspace } = app;
    class V extends m.ItemView {
      getViewType() { return 'side'; }
      getDisplayText() { return 'Side'; }
      async setState(s) { this.got = s; }
    }
    app.viewRegistry.registerView('side', leaf => new V(leaf));
    const leaf = await workspace.ensureSideLeaf('side', 'left', { reveal: true, state: { a: 1 } });
    const again = await workspace.ensureSideLeaf('side', 'left');
    let saves = 0;
    const flush = window.flushWorkspaceNow;
    window.flushWorkspaceNow = async () => { saves++; };
    await workspace.requestSaveLayout.run();
    window.flushWorkspaceNow = flush;
    workspace.requestSaveLayout();
    let floating = 0;
    workspace.iterateLeaves(workspace.floatingSplit, () => { floating++; });
    workspace.leftRibbon.hide();
    const hidden = document.getElementById('ribbon').style.display;
    workspace.leftRibbon.show();
    const active = workspace.activeLeaf;
    return {
      type: leaf.view.getViewType(), state: leaf.view.got, same: leaf === again, saves, floating, hidden,
      shown: document.getElementById('ribbon').style.display,
      docs: [workspace.rootSplit.doc === document, workspace.rootSplit.win === window, active.getContainer().doc === document],
      rootEl: workspace.rootSplit.containerEl?.id, history: active.history.backHistory,
      viewByType: 'side' in app.viewRegistry.viewByType, popout: !!workspace.openPopoutLeaf(),
    };
  });
  expect(r).toEqual({
    type: 'side', state: { a: 1 }, same: true, saves: 1, floating: 0, hidden: 'none', shown: '',
    docs: [true, true, true], rootEl: 'workspace-root-mount', history: [], viewByType: true, popout: true,
  });
});

test('link menus: a note, an address, and nothing for javascript:', async ({ page }) => {
  const r = await page.evaluate(() => {
    const { workspace } = window.__pluginApp;
    const { Menu } = window.__obsidianModule;
    const events = [];
    workspace.on('file-menu', (_m, f, source) => events.push([f.path, source]));
    workspace.on('url-menu', (_m, url) => events.push([url]));
    const count = (fn) => { const menu = new Menu(); return [fn(menu), menu._items.length]; };
    return {
      note: count(m => workspace.handleLinkContextMenu(m, 'C', 'A.md')),
      missing: count(m => workspace.handleLinkContextMenu(m, 'Nope', 'A.md')),
      empty: count(m => workspace.handleLinkContextMenu(m, '', 'A.md')),
      web: count(m => workspace.handleExternalLinkContextMenu(m, 'https://a.b/')),
      script: count(m => workspace.handleExternalLinkContextMenu(m, 'java\tscript:alert(1)')),
      events,
    };
  });
  expect(r).toEqual({
    note: [true, 2], missing: [true, 2], empty: [false, 0], web: [true, 2], script: [true, 1],
    events: [['Dir/C.md', 'link-context-menu'], ['https://a.b/'], ['java\tscript:alert(1)']],
  });
});

test('metadata: property links, tags, suggestions, ignored files, blocks', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const cache = app.metadataCache;
    const file = app.vault.getFileByPath('P.md');
    cache._indexLocal('P.md', window.__disk['P.md']);
    cache.unresolvedLinks['P.md'] = { Gone: 1 };
    const links = cache.getFileCache(file).frontmatterLinks;
    const { file: of, blocks } = await cache.blockCache.getForFile({ isCancelled: () => false }, file);
    return {
      links, tags: cache.getTags(),
      suggestions: cache.getLinkSuggestions().filter(s => !s.file || s.file === file).map(s => [s.path, s.alias ?? null]),
      ignored: [cache.isUserIgnored('A.md')],
      of: of.path,
      heading: blocks.filter(b => b.node.type === 'heading').map(b => [b.display, b.node.depth, b.node.children[0].value]),
      items: blocks.filter(b => b.node.type === 'listItem').map(b => [b.display, b.node.id ?? null]),
      notANote: await cache.blockCache.getForFile({}, { path: 'x.png', extension: 'png' }),
    };
  });
  expect(r.links).toEqual([
    { key: 'up', link: 'A', original: '[[A]]', displayText: 'A' },
    { key: 'related.0', link: 'B', original: '[[B|bee]]', displayText: 'bee' },
  ]);
  expect(r.tags).toEqual({ '#work': 3, '#work/x': 1 });
  expect(r.suggestions).toEqual([['P', null], ['P', 'Pea'], ['Gone', null]]);
  expect(r.ignored).toEqual([false]);
  expect(r.of).toBe('P.md');
  expect(r.heading).toEqual([['# Title', 1, 'Title']]);
  expect(r.items.map(i => i[1])).toEqual(['id1', null]);
  expect(r.notANote).toBeNull();
});

test('vault, adapter, core plugins and file manager', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const { vault, internalPlugins, fileManager } = app;
    vault.adapter._diskStat = async p => (p in window.__disk ? { type: 'file' } : null);
    vault.createFolder = async (p) => { app._fileList.push(`${p}/`); };
    fileManager.getAvailablePathForAttachment = async (name, from) => `att/${name}<${from}>`;
    vault.config.spellcheck = false;
    const made = await fileManager.createNewFile('Dir', 'C', 'md', 'body');
    const renamed = [];
    window.startRename = async (item, path) => { renamed.push([item.type, path]); };
    await fileManager.promptForFileRename(vault.getFileByPath('A.md'));
    return {
      exists: [await vault.exists('A.md'), await vault.exists('no.md')],
      attachment: await vault.getAvailablePathForAttachments('pic', 'png', vault.getFileByPath('A.md')),
      config: [vault.config.defaultViewMode, vault.config.spellcheck, 'livePreview' in { ...vault.config }],
      base: vault.adapter.basePath, url: vault.adapter.url.pathToFileURL('/v/a b#1.md').href,
      made: [made.path, window.__disk[made.path]],
      renamed,
      core: typeof internalPlugins.config['file-explorer'],
      starred: internalPlugins.getPluginById('starred')?.enabled ?? internalPlugins.plugins.starred.enabled,
      workspaces: internalPlugins.plugins.workspaces.instance.workspaces,
      search: typeof internalPlugins.plugins['global-search'].instance.openGlobalSearch,
      reveal: typeof internalPlugins.plugins['file-explorer'].instance.revealInFolder,
      widget: app.metadataTypeManager.getAssignedWidget('nope'),
      url2: app.getObsidianUrl(vault.getFileByPath('Dir/C.md')),
      notes: await app.showReleaseNotes(),
    };
  });
  expect(r).toEqual({
    exists: [true, false], attachment: 'att/pic.png<A.md>', config: ['source', false, true],
    base: '/v', url: 'file:///v/a%20b%231.md', made: ['Dir/C 1.md', 'body'], renamed: [['file', 'A.md']],
    core: 'boolean', starred: false, workspaces: {}, search: 'function', reveal: 'function', widget: null,
    url2: 'obsidian://open?vault=v&file=Dir%2FC', notes: undefined,
  });
});

test('drags carry the link and can be read while they move', async ({ page }) => {
  const r = await page.evaluate(() => {
    const app = window.__pluginApp;
    const { dragManager } = app;
    const from = document.body.appendChild(document.createElement('div'));
    const to = document.body.appendChild(document.createElement('div'));
    const file = app.vault.getFileByPath('A.md');
    dragManager.handleDrag(from, e => dragManager.dragFile(e, file));
    const drops = [];
    dragManager.handleDrop(to, (e, d, over) => {
      drops.push([d.type, d.file.path, over]);
      return { dropEffect: 'copy', hoverEl: to, hoverClass: 'over' };
    });
    const dt = new DataTransfer();
    const ev = type => new DragEvent(type, { dataTransfer: dt, bubbles: true, cancelable: true });
    from.dispatchEvent(ev('dragstart'));
    const text = dt.getData('text/plain');
    const over = ev('dragover');
    to.dispatchEvent(over);
    const hovered = to.classList.contains('over');
    to.dispatchEvent(ev('drop'));
    const link = dragManager.dragLink(ev('dragstart'), 'C#x', 'A.md');
    dragManager.onDragStart(ev('dragstart'), link);
    document.dispatchEvent(new DragEvent('dragend'));
    return { text, prevented: over.defaultPrevented, hovered, after: to.className, drops, link: link.file.path, cleared: dragManager.draggable };
  });
  expect(r).toEqual({
    text: '[[A]]', prevented: true, hovered: true, after: '', drops: [['file', 'A.md', true], ['file', 'A.md', false]], link: 'Dir/C.md', cleared: null,
  });
});

test('HoverPopover shows, stays under the pointer, and unloads', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { HoverPopover, PopoverState } = window.__obsidianModule;
    const target = document.body.appendChild(document.createElement('div'));
    const parent = { hoverPopover: null };
    const p = new HoverPopover(parent, target, 10);
    p.hoverEl.classList.add('mine');
    let unloaded = 0;
    p.register(() => { unloaded++; });
    const shown = await window.__until(() => p.state === PopoverState.Shown);
    target.dispatchEvent(new MouseEvent('mouseleave'));
    p.hoverEl.dispatchEvent(new MouseEvent('mouseenter'));
    await window.__wait(400);
    const stays = p.hoverEl.isConnected;
    p.hoverEl.dispatchEvent(new MouseEvent('mouseleave'));
    const gone = await window.__until(() => p.state === PopoverState.Hidden);
    return { shown, stays, gone, unloaded, parent: parent.hoverPopover, left: document.querySelectorAll('.mine').length };
  });
  expect(r).toEqual({ shown: true, stays: true, gone: true, unloaded: 1, parent: null, left: 0 });
});

test('SecretComponent links a keychain secret and can add one', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const m = window.__obsidianModule;
    const app = window.__pluginApp;
    app.secretStorage._write = () => {};
    app.secretStorage.setSecret('key-one', 'v1');
    const host = document.body.appendChild(document.createElement('div'));
    const got = [];
    const c = new m.SecretComponent(app, host).setValue('gone-one').onChange(v => got.push(v));
    const options = () => [...c.selectEl.options].map(o => o.value);
    const kept = options().includes('gone-one');
    const pick = (v) => { c.selectEl.value = v; c.selectEl.dispatchEvent(new Event('change')); };
    pick('key-one');
    pick('');
    pick(options().at(-1));
    const modal = document.querySelector('input[type=password]').closest('.modal, .modal-container');
    const [name, value] = modal.querySelectorAll('input');
    name.value = 'key-two';
    value.value = 'v2';
    [...modal.querySelectorAll('button')].find(b => b.textContent === I18n.t('settings.keychain.save_btn')).click();
    return { kept, got, stored: app.secretStorage.getSecret('key-two'), masked: value.type, shown: c.selectEl.value, html: host.innerHTML.includes('v2') };
  });
  expect(r).toEqual({ kept: true, got: ['key-one', null, 'key-two'], stored: 'v2', masked: 'password', shown: 'key-two', html: false });
});

test('renderMath draws a formula and keeps the macro lockdown', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const m = window.__obsidianModule;
    const early = m.renderMath('a^2', false);
    document.body.appendChild(early);
    await m.finishRenderMath();
    await m.loadMathJax();
    const now = m.renderMath('\\frac{a}{b}', true);
    const drawn = !!now.querySelector('mjx-container');
    const bad = m.renderMath('\\href{javascript:alert(1)}{x}', false);
    document.body.append(now, bad);
    await m.finishRenderMath();
    return {
      early: !!early.querySelector('mjx-container'), drawn, display: now.className,
      links: bad.querySelectorAll('[href]').length, styles: !!document.getElementById('MJX-CHTML-styles'),
    };
  });
  expect(r).toEqual({ early: true, drawn: true, display: 'math math-display', links: 0, styles: true });
});

test('a menu orders its sections and runs its component members', async ({ page }) => {
  const r = await page.evaluate(() => {
    const { Menu } = window.__obsidianModule;
    const menu = new Menu().addSections(['first', 'second']);
    const add = (title, section) => menu.addItem(i => { i.setTitle(title); if (section) i.setSection(section); });
    add('b', 'second');
    add('a', 'first');
    let unloaded = 0;
    menu.register(() => { unloaded++; });
    menu.showAtPosition({ x: 10, y: 10 });
    const order = menu._orderedItems().map(i => (i.isSeparator ? '-' : i.title || i._title));
    menu.hide();
    return { order: order.join(''), unloaded };
  });
  expect(r).toEqual({ order: 'a-b', unloaded: 1 });
});

test('Enter goes on with a list in newlineAndIndentContinueMarkdownList', async ({ page }) => {
  const r = await page.evaluate(async () => {
    await openFileInEditor('A', 'A.md');
    const { editor } = window.__pluginApp.workspace.activeEditor;
    const enter = (text) => {
      editor.setValue(text);
      editor.setCursor(editor.offsetToPos(text.length));
      editor.newlineAndIndentContinueMarkdownList();
      return editor.getValue();
    };
    return [enter('- a'), enter('  9. a'), enter('- [x] a'), enter('- a\n- '), enter('plain')];
  });
  expect(r).toEqual(['- a\n- ', '  9. a\n  10. ', '- [x] a\n- [ ] ', '- a\n', 'plain\n']);
});

test('settings: tabs, pages and definitions can be reached', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const m = window.__obsidianModule;
    const app = window.__pluginApp;
    const def = { name: 'Deep', type: 'text', render: s => s.addText(() => {}) };
    class Tab extends m.PluginSettingTab {
      getSettingDefinitions() { return [{ type: 'page', name: 'Sub', items: [def] }]; }
    }
    const tab = new Tab(app, { manifest: { id: 'plug', name: 'Plug' } });
    app.setting.addSettingTab(tab);
    const opened = app.setting.openTabById('plug');
    document.body.appendChild(tab.containerEl);
    if (!tab._shown) tab._display?.();
    const page_ = app.setting.openPagePath('plug', ['Sub']);
    await window.__until(() => tab.getElementForDefinition(def));
    const row = tab.getElementForDefinition(def)?.textContent.includes('Deep');
    class P extends m.SettingPage {
      constructor() { super(); this.title = 'Mine'; }
      display() { this.rootEl.addClass('my-page'); this.containerEl.setText('body'); }
    }
    const own = tab._openPageObject(new P());
    return {
      opened: opened === tab, found: app.setting.findTabById('plug') === tab, missing: app.setting.findTabById('x'),
      page: page_ === tab, noPage: app.setting.openPagePath('plug', ['Nope']), row, own,
      text: tab.containerEl.querySelector('.my-page')?.textContent, items: tab.settingItems.length,
    };
  });
  expect(r).toEqual({
    opened: true, found: true, missing: null, page: true, noPage: null, row: true, own: true, text: 'Minebody', items: 1,
  });
});

test('a standalone MarkdownView can be shown, edited and read back', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const m = window.__obsidianModule;
    const app = window.__pluginApp;
    // Importer's template preview.
    const leaf = new m.WorkspaceLeaf(app);
    const view = new m.MarkdownView(leaf);
    view.file = app.vault.getFileByPath('A.md');
    await leaf.open(view);
    view.setViewData('one', true);
    view.inlineTitleEl.detach();
    document.body.appendChild(view.contentEl);
    view.editor.replaceRange(' two', { line: 0, ch: 3 });
    return { text: view.getViewData(), rows: view.metadataEditor.containerEl.querySelectorAll('.x').length, disk: window.__disk['A.md'] };
  });
  expect(r).toEqual({ text: 'one two', rows: 0, disk: 'text a' });
});

test('an icon a plugin puts on a tab survives a redraw, for that file only', async ({ page }) => {
  const r = await page.evaluate(async () => {
    await openFileInEditor('A', 'A.md');
    const leaf = window.__pluginApp.workspace.activeLeaf;
    leaf.tabHeaderInnerIconEl.innerHTML = '<b class="mine">x</b>';
    leaf.tabHeaderInnerTitleEl.style.color = 'red';
    renderTabs(leaf._jasperLeafId);
    const kept = [!!leaf.tabHeaderInnerIconEl.querySelector('.mine'), leaf.tabHeaderInnerTitleEl.style.color];
    _activeTab().path = 'B.md';
    renderTabs(leaf._jasperLeafId);
    const other = [!!leaf.tabHeaderInnerIconEl.querySelector('.mine'), leaf.tabHeaderInnerTitleEl.style.color];
    await leaf.rebuildView();
    return { kept, other, inline: !!leaf.view.inlineTitleEl, fold: leaf.view.previewMode.containerEl instanceof HTMLElement };
  });
  expect(r).toEqual({ kept: [true, 'red'], other: [false, ''], inline: true, fold: true });
});

test('switching plugins on and off is announced', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const seen = [];
    app.plugins.on('changed', () => seen.push(app.plugins.isEnabled('demo')));
    const { Component } = window.__obsidianModule;
    const listener = new Component();
    listener.load();
    listener.registerEvent(app.internalPlugins.on('change', () => seen.push('core')));
    window._prepareTrustedPlugin = async () => _preparedPlugin({
      code: 'module.exports = class extends require("obsidian").Plugin {};', manifest: { id: 'demo', name: 'Demo', version: '1.0.0' },
    });
    await loadPlugins([{ id: 'demo', dir: '/v/.jasper/plugins/demo' }], app);
    await unloadAllPlugins(app);
    app.internalPlugins.trigger('change');
    listener.unload();
    app.internalPlugins.trigger('change');
    // Still what they were: getters, and the core plugins by id.
    return { seen, config: typeof app.internalPlugins.config.bases, enabled: app.plugins.enabledPlugins instanceof Set };
  });
  expect(r).toEqual({ seen: [true, false, 'core'], config: 'boolean', enabled: true });
});

test('the embedded editor asks for its extensions once the subclass is built', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const embed = app.embedRegistry.embedByExtension.md({ app, containerEl: createDiv() }, null, '');
    embed.editable = true;
    embed.showEditor();
    const Base = Object.getPrototypeOf(Object.getPrototypeOf(embed.editMode)).constructor;
    embed.unload();
    const { placeholder, EditorView } = window.JasperEditor.modules['@codemirror/view'];
    const { undo } = window.JasperEditor.modules['@codemirror/commands'];
    const changes = [];
    let win = null;
    // Tasks and TaskNotes: `options` exists only after super(). Kanban: `win` of the event.
    class Field extends Base {
      constructor(a, el, options) {
        super(a, el, { app: a, getMode: () => 'source' });
        this.options = options;
        this.set(options.value);
      }
      onUpdate(u, changed) { super.onUpdate(u, changed); if (changed) changes.push(this.get()); }
      buildLocalExtensions() {
        const ext = super.buildLocalExtensions();
        ext.push(placeholder(this.options.placeholder));
        ext.push(EditorView.domEventHandlers({ focus: e => { win = [e.win === window, e.doc === document, e.targetNode === this.cm.contentDOM]; } }));
        return ext;
      }
    }
    const host = document.body.createDiv();
    const field = new Field(app, host, { value: '', placeholder: 'What to do' });
    const shown = host.querySelector('.cm-placeholder')?.textContent;
    field.editor.cm.contentDOM.dispatchEvent(new FocusEvent('focus'));
    field.set('one');
    field.set('two', true);
    undo(field.cm); // the text it was given is not an edit
    const text = field.get();
    field.destroy();
    host.remove();
    return { shown, win, changes, text };
  });
  expect(r).toEqual({ shown: 'What to do', win: [true, true, true], changes: ['one', 'two'], text: 'two' });
});

test("the color scheme and font size are the app's own", async ({ page }) => {
  const r = await page.evaluate(() => {
    const app = window.__pluginApp;
    const dark = () => document.body.classList.contains('theme-dark');
    const size = () => document.documentElement.style.getPropertyValue('--font-size-editor');
    state.settings = { ...state.settings, theme: 'dark' };
    state.vaultConfig = { ...state.vaultConfig, font_size: 16 };
    const seen = [];
    app.vault.on('config-changed', key => seen.push(key));
    const out = { start: [app.vault.getConfig('theme'), app.vault.getConfig('baseFontSize')] };
    app.setTheme('moonstone');
    app.vault.setConfig('theme', 'moonstone');
    out.light = [dark(), state.settings.theme, app.vault.getConfig('theme')];
    state.settings.theme = 'system'; // the user changes it later
    out.later = app.vault.getConfig('theme');
    app.vault.setConfig('theme', 'no such scheme');
    out.unknown = state.settings.theme;
    app.vault.setConfig('baseFontSize', 18);
    app.updateFontSize();
    out.size = [size(), state.vaultConfig.font_size, app.vault.getConfig('baseFontSize')];
    app.vault.setConfig('baseFontSize', 'big');
    out.bad = state.vaultConfig.font_size;
    out.seen = [seen.includes('theme'), seen.includes('baseFontSize')];
    return out;
  });
  expect(r).toEqual({
    start: ['obsidian', 16], light: [false, 'light', 'moonstone'], later: 'system', unknown: 'system',
    size: ['18px', 18, 18], bad: 18, seen: [true, true],
  });
});

test("Editing Toolbar's list buttons, and util.isDeepStrictEqual for Git", async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace, vault } = window.__pluginApp;
    const leaf = workspace.getLeaf('tab');
    await leaf.openFile(vault.getMarkdownFiles()[0]);
    const { editor } = leaf.view;
    editor.setValue('- a\n- b');
    editor.setCursor({ line: 1, ch: 3 });
    editor.indentList();
    const inBy = /^\s+- b$/.test(editor.getLine(1));
    editor.unindentList();
    const same = window.__jasperNodePolyfills.util.isDeepStrictEqual;
    const loop = () => { const o = { a: 1 }; o.self = o; return o; };
    return {
      inBy, back: editor.getLine(1),
      equal: [same({ a: [1, { b: 2 }] }, { a: [1, { b: 2 }] }), same(undefined, undefined), same(NaN, NaN),
        same(new Date(5), new Date(5)), same(new Map([['a', { b: 1 }]]), new Map([['a', { b: 1 }]])),
        same(new Set([{ a: 1 }]), new Set([{ a: 1 }])), same(loop(), loop())],
      different: [same({ a: 1 }, { a: '1' }), same({ a: 1 }, { a: 1, b: undefined }), same([1], { 0: 1 }), same(null, {}),
        same(new Date(5), new Date(6)), same(new Set([1, 2]), new Set([1, 3])), same({ a: undefined }, { b: undefined })],
      root: !!document.querySelector('.mod-vertical.mod-root .workspace-tab-container'),
    };
  });
  expect(r).toEqual({ inBy: true, back: '- b', equal: Array(7).fill(true), different: Array(7).fill(false), root: true });
});
