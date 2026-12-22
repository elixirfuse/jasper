// Closing a tab or pane whose text could not be saved, and saving in a vault
// without a file watcher. Runs the REAL index.html with a stubbed vault.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(async () => {
    closeVaultManager(true);
    window.__disk = { 'a.md': 'A', 'b.md': 'B' };
    window.__failing = new Set();
    window.__asked = 0;
    window.__answer = false;
    api.readFile = async (path) => window.__disk[path];
    // Refuses like the backend: `expected` is what the edit started from.
    const writeFile = async ({ rel, contents, expected }) => {
      await new Promise(r => setTimeout(r, 20));
      if (window.__failing.has(rel)) throw { code: 'Io', message: 'disk full' };
      const old = window.__disk[rel];
      if (expected != null && old !== expected && old !== contents) throw { code: 'Changed' };
      window.__disk[rel] = contents;
    };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => (cmd === 'write_file' ? writeFile(args) : null) } };
    window.confirm = async () => { window.__asked++; return window.__answer; };
    await openFileInEditor('a.md', 'a.md');
    await openFileInEditor('b.md', 'b.md', { newTab: true });
    // An edit whose debounce already ran out: no timer is left to flush.
    window.__edit = (path, text) => {
      const tab = _allTabs().find(t => t.path === path);
      Object.assign(tab, { _diskText: tab.content, content: text, dirty: true, _version: (tab._version || 0) + 1 });
    };
    window.__open = () => _allTabs().filter(t => t.path).map(t => t.path).sort();
    window.__save = (path) => {
      const leaf = _activeLeaf();
      return saveActiveTab(leaf.tabs.find(t => t.path === path).id, leaf.id);
    };
    window.__settle = () => new Promise(r => setTimeout(r, 200));
  });
  expect(await page.evaluate(() => window.__open())).toEqual(['a.md', 'b.md']);
});

const CLOSERS = {
  'the tab close button': () => {
    const id = _allTabs().find(t => t.path === 'b.md').id;
    document.querySelector(`.tab[data-tab="${id}"] .tab-close`).click();
  },
  'Mod+W': () => { closeActiveTab(); },
  'the close pane command': () => { handleAction('close-pane'); },
};

for (const [name, close] of Object.entries(CLOSERS)) {
  test(`${name} keeps a tab whose save failed until the user agrees`, async ({ page }) => {
    await page.evaluate(() => { window.__failing.add('b.md'); window.__edit('b.md', 'typed'); });
    await page.evaluate(close);
    await page.evaluate(() => window.__settle());
    expect(await page.evaluate(() => [window.__asked, window.__open(), _allTabs().find(t => t.path === 'b.md')?.content]))
      .toEqual([1, ['a.md', 'b.md'], 'typed']);

    await page.evaluate(() => { window.__answer = true; });
    await page.evaluate(close);
    await page.evaluate(() => window.__settle());
    expect(await page.evaluate(() => [window.__asked, window.__open().includes('b.md')])).toEqual([2, false]);
  });
}

test('closing saves unsaved text first, and closes a clean tab at once', async ({ page }) => {
  const state = await page.evaluate(async () => {
    window.__edit('b.md', 'typed');
    closeActiveTab();
    closeActiveTab(); // a second press while the first one saves
    await window.__settle();
    const saved = [window.__disk['b.md'], window.__asked, window.__open()];
    closeActiveTab();
    return [...saved, window.__open()];
  });
  expect(state).toEqual(['typed', 0, ['a.md'], []]);
});

test('one failing tab does not stop the others in the pane from being saved', async ({ page }) => {
  const state = await page.evaluate(async () => {
    window.__failing.add('a.md');
    window.__edit('a.md', 'lost');
    window.__edit('b.md', 'typed');
    window.__answer = true;
    handleAction('close-pane');
    await window.__settle();
    return [window.__disk, window.__asked, window.__open()];
  });
  expect(state).toEqual([{ 'a.md': 'A', 'b.md': 'typed' }, 1, []]);
});

test('without a file watcher the user is told, and an outside edit is not overwritten', async ({ page }) => {
  await page.evaluate(async () => {
    api.getVaultFsInfo = async () => ({ case_insensitive: true, watched: false });
    await syncVaultWatchState();
    window.__edit('b.md', 'mine');
    window.__disk['b.md'] = 'theirs';
    await window.__save('b.md');
  });
  await expect(page.locator('.notice', { hasText: 'cannot detect changes' })).toBeVisible();
  const conflict = page.locator('.mod-conflict');
  await expect(conflict).toBeVisible();
  expect(await page.evaluate(() => window.__disk['b.md'])).toBe('theirs');

  // "Keep mine" goes through although the save looks at the disk again.
  await conflict.locator('button').first().click();
  await expect.poll(() => page.evaluate(() => window.__disk['b.md'])).toBe('mine');
  await expect(conflict).toHaveCount(0);

  // Own saves are not taken for outside edits.
  await page.evaluate(async () => { window.__edit('b.md', 'mine 2'); await window.__save('b.md'); });
  expect(await page.evaluate(() => window.__disk['b.md'])).toBe('mine 2');

  // A watched vault takes the notice down again.
  await page.evaluate(async () => { api.getVaultFsInfo = async () => ({ watched: true }); await syncVaultWatchState(); });
  await expect(page.locator('.notice', { hasText: 'cannot detect changes' })).toHaveCount(0);
});
