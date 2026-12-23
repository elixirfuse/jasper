// Slides, footnotes, ribbon layout, saved layouts and zen mode, exercised in
// the real index.html with a stubbed vault backend.
const { test, expect } = require('@playwright/test');

test('view extras work in the real app shell', async ({ page }) => {
  const errors = [];
  page.on('pageerror', err => errors.push(err.message));
  await page.goto('/index.html');

  const result = await page.evaluate(async () => {
    const slides = _splitSlides('---\na: 1\n---\none\n---\n```\n---\n```\n---\ntwo').length;
    const notes = _parseFootnotes('x[^1]\n```\n[^no]: code\n```\n[^1]: text');

    const box = document.querySelector('.ribbon-icons');
    const actions = () => Array.from(box.children).map(el => el.dataset.action).filter(Boolean);
    const before = actions();
    applyRibbonLayout({ ribbon_layout: { order: [before[1], before[0]], hidden: [before[2]] } });
    const after = actions();
    const hidden = box.querySelector(`[data-action="${before[2]}"]`).classList.contains('ribbon-user-hidden');
    applyRibbonLayout({});
    const restored = actions().join() === before.join();

    const saved = [];
    api.getCorePlugins = async () => ({ workspaces: true });
    api.setVaultConfig = async (key, value) => { saved.push([key, value]); };
    api.saveVaultConfig = async () => {};
    state.vaultConfig = {};
    const saving = saveWorkspaceLayout();
    await new Promise(r => setTimeout(r, 0));
    document.getElementById('prompt-dialog-input').value = 'Writing';
    document.getElementById('prompt-dialog-ok').click();
    await saving;

    const read = [];
    api.getResourceUrl = async path => 'data:,' + path;
    api.readFile = async path => { read.push(path); return ''; };
    openFileInEditor('pic.png', 'pic.png');
    await new Promise(r => setTimeout(r, 50));
    const media = document.querySelector('img.attachment-preview')?.getAttribute('src');

    state.vaultConfig = { pinned_commands: ['toggle-zen-mode'] };
    const first = _pinnedFirst(getAvailableCommands())[0].id;
    const host = document.createElement('div');
    document.body.appendChild(host);
    renderCorePluginOptionsPanel('command-palette', host);
    const unpin = !!host.querySelector('[data-unpin="toggle-zen-mode"]');
    host.remove();

    // Obsidian import: declined first, then accepted (confirm is async under Tauri).
    const calls = [];
    window.__TAURI__ = { core: { invoke: async cmd => {
      calls.push(cmd);
      return cmd === 'detect_obsidian_vault' ? true : { config: { a: 1 }, skipped: ['x'] };
    } } };
    window.confirm = async () => false;
    await importObsidianSettings();
    const declined = calls.slice();
    for (const k of ['getVaultConfig', 'getCorePlugins']) api[k] = async () => ({});
    window.flushAllDebouncedSaves = async () => {};
    window.loadHotkeys = async () => {};
    window.applySettingsToDom = () => {};
    window.confirm = async () => true;
    await importObsidianSettings();
    const imported = calls.includes('import_obsidian_config');
    delete window.__TAURI__;

    toggleZenMode();
    const zen = getComputedStyle(document.getElementById('ribbon')).display;

    return {
      slides, notes, before, after, hidden, restored, zen, media, read, first, unpin, declined, imported,
      layoutKey: saved[0][0], layoutNames: Object.keys(saved[0][1]),
    };
  });

  expect(result.slides).toBe(3);
  expect(result.notes).toEqual([{ id: '1', text: 'text', line: 5 }]);
  expect(result.after.slice(0, 2)).toEqual([result.before[1], result.before[0]]);
  expect(result.hidden).toBe(true);
  expect(result.restored).toBe(true);
  expect(result.zen).toBe('none');
  expect(result.layoutKey).toBe('saved_workspaces');
  expect(result.layoutNames).toEqual(['Writing']);
  expect(result.media).toBe('data:,pic.png');
  expect(result.read).not.toContain('pic.png');
  expect(result.first).toBe('toggle-zen-mode');
  expect(result.unpin).toBe(true);
  expect(result.declined).not.toContain('import_obsidian_config');
  expect(result.imported).toBe(true);
  expect(errors).toEqual([]);
});

test('footnotes and slides read notes with CRLF line endings', async ({ page }) => {
  await page.goto('/index.html');
  const result = await page.evaluate(() => ({
    notes: _parseFootnotes('x[^1]\r\n```\r\n[^no]: code\r\n```\r\n[^1]: text\r\n'),
    slides: _splitSlides('---\r\ntitle: x\r\n---\r\none\r\n---\r\ntwo'),
  }));
  expect(result.notes).toEqual([{ id: '1', text: 'text', line: 5 }]);
  expect(result.slides).toEqual(['one', 'two']);
});

test('table actions keep a cell without a closing pipe and escaped pipes', async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor);
  const run = (doc, at, action) => page.evaluate(({ doc, at, action }) => {
    const host = document.body.appendChild(document.createElement('div'));
    const handle = JasperEditor.create(host, { initialDoc: doc, onChange: () => {} });
    const view = handle._view();
    view.dispatch({ selection: { anchor: doc.indexOf(at) } });
    const real = window.getEditorHandle;
    window.getEditorHandle = () => handle;
    try { _handleTableAction(action); } finally { window.getEditorHandle = real; }
    const out = view.state.doc.toString().split('\n').map(l => l.replace(/ +/g, ' ').replace(/-+/g, '-'));
    handle.destroy();
    host.remove();
    return out;
  }, { doc, at, action });

  const open = '| h1 | h2\n| --- | ---\n| b | 2\n| a | 1';
  expect(await run(open, 'b', 'format-table')).toEqual(['| h1 | h2 |', '| - | - |', '| b | 2 |', '| a | 1 |']);
  expect(await run(open, 'b', 'sort-asc')).toEqual(['| h1 | h2 |', '| - | - |', '| a | 1 |', '| b | 2 |']);
  expect(await run(open, '2\n| a', 'align-right')).toEqual(['| h1 | h2', '| - | -: |', '| b | 2', '| a | 1']);

  const link = '| h1 | h2 | h3 |\n| --- | --- | --- |\n| [[n\\|al]] | b | c |\n| x | a | d |';
  expect(await run(link, 'al]]', 'format-table')).toEqual(['| h1 | h2 | h3 |', '| - | - | - |', '| [[n\\|al]] | b | c |', '| x | a | d |']);
  expect(await run(link, 'b |', 'sort-asc')).toEqual(['| h1 | h2 | h3 |', '| - | - | - |', '| x | a | d |', '| [[n\\|al]] | b | c |']);
  expect(await run(link, 'al]]', 'add-col-after')).toEqual(['| h1 | | h2 | h3 |', '| - | - | - | - |', '| [[n\\|al]] | | b | c |', '| x | | a | d |']);
  expect(await run(link, 'b |', 'delete-col')).toEqual(['| h1 | h3 |', '| - | - |', '| [[n\\|al]] | c |', '| x | d |']);
});

test.describe('evening west of UTC', () => {
  test.use({ timezoneId: 'America/New_York' });
  test('new bases and canvases are named after the local date', async ({ page }) => {
    await page.clock.setFixedTime(new Date('2026-03-10T00:30:00Z')); // 9 March, 20:30 there
    await page.goto('/index.html');
    const created = await page.evaluate(async () => {
      const names = [];
      api.createNote = async rel => { names.push(rel); return { rel_path: rel }; };
      window.startRename = () => {};
      handleAction('create-base');
      handleAction('create-canvas');
      return names;
    });
    expect(created).toEqual(['Base 2026-03-09.base', 'Canvas 2026-03-09.canvas']);
  });
});
