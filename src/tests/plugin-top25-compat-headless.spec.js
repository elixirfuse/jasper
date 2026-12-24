// Excalidraw, Iconize and TaskNotes compatibility, checked against the real index.html.
// 2026-12-18 corpus run: Excalidraw's view stayed on its loading text because
// its canvasNodeFactory (embedded notes) needs Obsidian's internal Canvas and
// `require('obsidian').WorkspaceSplit`; Iconize failed because getIcon()
// returned null for every addIcon() icon (Obsidian's addIcon takes the INNER
// svg content), and it calls leaf.loadIfDeferred() (Obsidian 1.7.2+).
// TaskNotes hides duplicate ribbon icons through workspace.leftRibbon.items.
// The plugin snippets below are the bundles' code with names restored.
const { test, expect } = require('@playwright/test');

async function waitForText(page, fn) {
  await page.waitForFunction(fn, null, { timeout: 5000 });
}

test('Excalidraw canvasNodeFactory: the internal canvas renders a read-only file node', async ({ page }) => {
  await page.goto('/index.html');
  const setup = await page.evaluate(async () => {
    window._installObsidianDomHelpers(); // a real plugin load installs them
    const obsidian = window.__obsidianModule;
    const app = window.__pluginApp = new obsidian.App();
    const text = '---\ntags: hidden\n---\n# Intro\nfirst part\n## Section\nsecond part\n# Other\nthird part';
    const file = new obsidian.TFile(app.vault, 'Notes/Embedded.md');
    app.vault.cachedRead = async f => (f.path === file.path ? text : '');
    app.vault.read = app.vault.cachedRead;
    app.vault.getAbstractFileByPath = p => (p === file.path ? file : null);
    const at = s => text.indexOf(s);
    app.metadataCache.getFileCache = f => (f.path !== file.path ? null : {
      headings: [
        { heading: 'Intro', level: 1, position: { start: { offset: at('# Intro') }, end: { offset: at('first') - 1 } } },
        { heading: 'Section', level: 2, position: { start: { offset: at('## Section') }, end: { offset: at('second') - 1 } } },
        { heading: 'Other', level: 1, position: { start: { offset: at('# Other') }, end: { offset: text.length } } },
      ],
    });

    // A disabled canvas core plugin is loaded on demand, as in Obsidian.
    state.corePluginStates = { ...(state.corePluginStates || {}), canvas: false };
    const mainDocument = document;
    // CanvasNodeFactory.initialize (Excalidraw 2.x).
    const canvasPlugin = app.workspace && app.internalPlugins.plugins.canvas;
    const loadedBefore = canvasPlugin._loaded;
    if (!canvasPlugin._loaded) await canvasPlugin.load();
    const split = new obsidian.WorkspaceSplit(app.workspace, 'vertical');
    split.getRoot = () => app.workspace[document === mainDocument ? 'rootSplit' : 'floatingSplit'];
    split.getContainer = () => app.workspace.rootSplit;
    const leaf = new obsidian.WorkspaceLeaf(app);
    split.insertChild(0, leaf);
    const canvas = canvasPlugin.views.canvas(leaf).canvas;

    // CanvasNodeFactory.createFileNote, once whole and once for a heading.
    const createFileNote = (f, subpath, host) => {
      const node = canvas.createFileNode({ pos: { x: 0, y: 0 }, file: f, subpath, save: false, focus: false });
      node.setFilePath(f.path, subpath);
      node.render();
      node.containerEl.querySelector('.canvas-node-content-blocker')?.remove();
      host.appendChild(node.containerEl);
      return node;
    };
    const hostA = document.body.appendChild(document.createElement('div'));
    hostA.id = 'host-a';
    const hostB = document.body.appendChild(document.createElement('div'));
    hostB.id = 'host-b';
    window.__nodes = [createFileNote(file, '', hostA), createFileNote(file, 'Section', hostB)];
    window.__canvas = canvas;
    return {
      loadedBefore,
      loadedAfter: canvasPlugin._loaded,
      inSplit: leaf.parent === split && split.children[0] === leaf && split.containerEl.contains(leaf.containerEl),
      root: leaf.getRoot() === app.workspace.rootSplit,
      nodes: canvas.nodes.size,
      blockerRemoved: !hostA.querySelector('.canvas-node-content-blocker'),
    };
  });
  expect(setup).toEqual({ loadedBefore: false, loadedAfter: true, inSplit: true, root: true, nodes: 2, blockerRemoved: true });

  await waitForText(page, () => /third part/.test(document.getElementById('host-a').textContent)
    && /second part/.test(document.getElementById('host-b').textContent));
  const after = await page.evaluate(() => {
    const [whole, section] = window.__nodes;
    const out = {
      whole: document.getElementById('host-a').textContent,
      section: document.getElementById('host-b').textContent,
      editable: whole.isEditable(),
      child: typeof whole.child.showPreview,
    };
    // CanvasNodeFactory.startEditing returns on !isEditable(); removeNode/purge.
    for (const node of [whole, section]) { window.__canvas.removeNode(node); node.detach(); }
    out.nodesLeft = window.__canvas.nodes.size;
    out.hostsEmpty = !document.getElementById('host-a').firstChild && !document.getElementById('host-b').firstChild;
    return out;
  });
  expect(after.whole).toContain('first part');
  expect(after.whole).toContain('third part');
  expect(after.whole).not.toContain('hidden'); // frontmatter is not note body
  expect(after.section).toContain('second part');
  expect(after.section).not.toContain('first part');
  expect(after.section).not.toContain('third part');
  expect(after).toMatchObject({ editable: false, child: 'function', nodesLeft: 0, hostsEmpty: true });
});

test('a leaf a plugin creates in its own WorkspaceSplit opens files in that leaf, not in a pane', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    window._installObsidianDomHelpers();
    const obsidian = window.__obsidianModule;
    const app = window.__pluginApp = new obsidian.App();
    const file = new obsidian.TFile(app.vault, 'Embedded.md');
    app.vault.read = async () => 'note body';
    app.vault.cachedRead = app.vault.read;
    const opened = [];
    window.openFileInEditor = (...args) => { opened.push(args); };
    const tabsBefore = JSON.stringify(state.workspace);

    // Excalidraw's embeddable host (Xp), then CustomEmbeddable's open.
    const split = new obsidian.WorkspaceSplit(app.workspace, 'vertical');
    split.getRoot = () => app.workspace.rootSplit;
    const leaf = app.workspace.createLeafInParent(split, 0);
    await leaf.openFile(file, { active: false, state: { mode: 'preview' } });
    const view = leaf.view;
    const out = {
      inSplit: leaf.parent === split && split.children.length === 1 && split.containerEl.contains(leaf.containerEl),
      type: view?.getViewType(),
      file: view?.file?.path,
      data: view?.data,
      viewState: leaf.getViewState(),
      opened: opened.length,
      workspaceUntouched: JSON.stringify(state.workspace) === tabsBefore,
      splitClass: split.containerEl.className,
    };
    await leaf.setViewState({ type: 'markdown', state: { file: null } });
    leaf.detach();
    out.afterDetach = [split.children.length, leaf.parent, split.containerEl.childElementCount];
    out.workspaceStillUntouched = JSON.stringify(state.workspace) === tabsBefore;
    return out;
  });
  expect(r).toEqual({
    inSplit: true,
    type: 'markdown',
    file: 'Embedded.md',
    data: 'note body',
    viewState: { type: 'markdown', state: { file: 'Embedded.md', mode: 'source', source: false } },
    opened: 0,
    workspaceUntouched: true,
    splitClass: 'workspace-split mod-vertical',
    afterDetach: [0, null, 0],
    workspaceStillUntouched: true,
  });
});

test('getIcon/setIcon wrap addIcon inner svg content (Iconize) and still sanitize it', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    window._installObsidianDomHelpers();
    const obsidian = window.__obsidianModule;
    window.__X = undefined;
    // Excalidraw's addIcon calls pass Obsidian-style inner content.
    obsidian.addIcon('excalidraw-test', '<path d="M10 10h80v80H10z" fill="currentColor"/>');
    obsidian.addIcon('hostile-test', '<path d="M0 0" onclick="window.__X=1"/><script>window.__X=1<\/script>'
      + '<foreignObject><img src="x" onerror="window.__X=1"></foreignObject><a href="javascript:window.__X=1"><path d="M1 1"/></a>');
    obsidian.addIcon('full-test', '<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>');

    // Iconize 2.14.7 addLucideIconsPack.
    let mapped = null;
    let error = null;
    try {
      mapped = obsidian.getIconIds()
        .map(iconId => iconId.replace(/^lucide-/, ''))
        .map(iconId => {
          const iconEl = obsidian.getIcon(iconId);
          iconEl.removeClass('svg-icon');
          return { name: iconId, svgElement: iconEl?.outerHTML, svgContent: iconEl?.innerHTML };
        });
    } catch (e) { error = String(e); }

    const el = obsidian.getIcon('excalidraw-test');
    const span = document.body.appendChild(document.createElement('span'));
    obsidian.setIcon(span, 'excalidraw-test');
    const hostileSpan = document.body.appendChild(document.createElement('span'));
    obsidian.setIcon(hostileSpan, 'hostile-test');
    const hostileEl = obsidian.getIcon('hostile-test');
    document.body.appendChild(hostileEl);
    for (const n of [...hostileSpan.querySelectorAll('*'), ...hostileEl.querySelectorAll('*')]) {
      n.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    }
    const bad = root => [...root.querySelectorAll('*')].filter(n => /^(script|foreignobject|img)$/i.test(n.tagName)
      || [...n.attributes].some(a => /^on/i.test(a.name) || /javascript:/i.test(a.value) || /href$/i.test(a.name))).map(n => n.outerHTML);
    return {
      error,
      mappedAll: !!mapped && mapped.length === obsidian.getIconIds().length && mapped.every(m => m.svgElement.startsWith('<svg')),
      element: [el instanceof SVGSVGElement, el.getAttribute('viewBox'), el.classList.contains('svg-icon'), !!el.querySelector('path')],
      setIcon: [span.firstElementChild?.tagName.toLowerCase(), span.firstElementChild?.getAttribute('viewBox'), !!span.querySelector('svg > path')],
      hostile: [bad(hostileSpan), bad(hostileEl), window.__X, !!hostileEl.querySelector('path')],
      // Already-whole svg is kept as registered (classic getIcon string contract).
      classicFull: getIcon('full-test'),
      fullViewBox: obsidian.getIcon('full-test').getAttribute('viewBox'),
      unknown: obsidian.getIcon('no-such-icon'),
    };
  });
  expect(r).toEqual({
    error: null,
    mappedAll: true,
    element: [true, '0 0 100 100', true, true],
    setIcon: ['svg', '0 0 100 100', true],
    hostile: [[], [], undefined, true],
    classicFull: '<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>',
    fullViewBox: '0 0 24 24',
    unknown: null,
  });
});

test('WorkspaceLeaf.loadIfDeferred resolves and isDeferred is false (Iconize, Obsidian 1.7.2+)', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const obsidian = window.__obsidianModule;
    const app = window.__pluginApp = new obsidian.App();
    const leaves = [new obsidian.WorkspaceLeaf(app), app.workspace.getRightLeaf(false), app.workspace.getLeftLeaf(false)];
    const ran = [];
    // Iconize: `if (requireApiVersion('1.7.2')) leaf.loadIfDeferred().then(setIcons)`.
    await Promise.all(leaves.map((leaf, i) => obsidian.requireApiVersion('1.7.2')
      && leaf.loadIfDeferred().then(() => ran.push(i))));
    return { ran: ran.sort(), deferred: leaves.map(l => l.isDeferred), promise: leaves[0].loadIfDeferred() instanceof Promise };
  });
  expect(r).toEqual({ ran: [0, 1, 2], deferred: [false, false, false], promise: true });
});

test('leftRibbon.items lists plugin ribbon icons and onChange applies hidden (TaskNotes)', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    window._installObsidianDomHelpers();
    const obsidian = window.__obsidianModule;
    const app = window.__pluginApp = new obsidian.App();
    const plugin = new obsidian.Plugin(app, { id: 'tasknotes', name: 'TaskNotes' });
    plugin.load();
    const calendar = plugin.addRibbonIcon('calendar', 'Open calendar', () => {});
    const create = plugin.addRibbonIcon('plus', 'Create task', () => {});
    const ribbon = app.workspace.leftRibbon;
    // TaskNotes 4.x, run from onLayoutReady.
    const hideRibbonItems = (n, e, t) => { if (!(!e || !n)) { for (const r of n.items) t.has(r.id) && (r.hidden = !0); n.onChange(!0); } };
    hideRibbonItems(ribbon, true, new Set(['tasknotes:Open calendar']));
    const out = {
      ids: ribbon.items.map(i => i.id),
      hidden: ribbon.items.map(i => i.hidden),
      shown: [getComputedStyle(calendar).display === 'none', getComputedStyle(create).display === 'none'],
    };
    ribbon.items[0].hidden = false;
    ribbon.onChange(true);
    out.unhidden = getComputedStyle(calendar).display !== 'none';
    plugin.unload();
    out.afterUnload = ribbon.items.length;
    return out;
  });
  expect(r).toEqual({
    ids: ['tasknotes:Open calendar', 'tasknotes:Create task'],
    hidden: [true, false],
    shown: [true, false],
    unhidden: true,
    afterUnload: 0,
  });
});
