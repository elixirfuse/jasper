// Keyboard input in the REAL index.html with the real CM6 bundle and a stubbed
// vault backend. Fixtures with their own markup cannot catch a wrong attribute
// in index.html: `contenteditable` on the editor's host took the focus from
// CM6, so Enter, Tab and undo did nothing and saved notes lost their line breaks.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  // No vault is open in the stub, so boot raises the vault manager over the page.
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(() => closeVaultManager(true));
});

test('typing in a note reaches CM6: line breaks, list continuation, undo', async ({ page }) => {
  await page.evaluate(async () => {
    window.__saved = {};
    api.readFile = async () => '';
    api.writeFile = async (path, text) => { window.__saved[path] = text; };
    await openFileInEditor('note.md', 'note.md');
  });
  await page.locator('.editor-body .cm-content').click({ timeout: 5000 });

  const doc = () => page.evaluate(() => editorHandles.get(_activeLeaf().id).getDoc());
  expect(await page.evaluate(() => document.activeElement.classList.contains('cm-content'))).toBe(true);

  await page.keyboard.type('hello');
  await page.keyboard.press('Enter');
  await page.keyboard.type('- one');
  await page.keyboard.press('Enter');
  await page.keyboard.type('two');
  expect(await doc()).toBe('hello\n- one\n- two');

  await page.keyboard.press('ControlOrMeta+z');
  expect(await doc()).not.toBe('hello\n- one\n- two');
  await page.evaluate(async () => {
    window.__TAURI__ = { core: { invoke: async () => null } }; // saves are off outside Tauri
    await flushEditorSavesNow();
  });
  expect(await page.evaluate(() => window.__saved['note.md'])).toBe(await doc());
});

test('New folder and Rename ask in the app, not through window.prompt', async ({ page }) => {
  await page.evaluate(() => {
    // What WKWebView does: no dialog, null.
    window.prompt = () => null;
    window.__calls = [];
    window.reloadVaultTree = async () => {};
    api.createFolder = async name => { window.__calls.push(['folder', name]); };
    api.getBacklinks = async () => [];
    api.renameEntry = async (from, to) => { window.__calls.push(['rename', from, to]); return { links_rewritten: 0 }; };
    api.readVaultTree = async () => [];
    window.__TAURI__ = { core: { invoke: async () => null } };
  });
  const dialog = page.locator('#prompt-dialog');
  const input = page.locator('#prompt-dialog-input');
  const calls = () => page.evaluate(() => window.__calls);

  // Escape cancels.
  await page.evaluate(() => { handleAction('new-folder-panel'); });
  await expect(input).toBeFocused();
  await page.keyboard.type('Nope');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  expect(await calls()).toEqual([]);

  // Enter submits, trimmed.
  await page.evaluate(() => { handleAction('new-folder-panel'); });
  await page.keyboard.type(' Projects ');
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
  await expect.poll(calls).toEqual([['folder', 'Projects']]);

  // Rename starts from the current name, selected, and keeps the extension.
  await page.evaluate(() => { startRename({ type: 'file' }, 'art/Old.canvas', null); });
  await expect(input).toHaveValue('art/Old');
  await page.keyboard.type('art/New');
  await page.locator('#prompt-dialog-ok').click();
  await expect.poll(async () => (await calls())[1]).toEqual(['rename', 'art/Old.canvas', 'art/New.canvas']);
});

// The h1 above a note commits a rename when it loses focus, so a wrong name
// left in it renames a note nobody meant to rename.
test.describe('the title above the note', () => {
  test.beforeEach(({ page }) => page.evaluate(async () => {
    window.__calls = [];
    window.__renameMs = 0;
    window.__renameFails = false;
    api.readFile = async () => 'text';
    api.readVaultTree = async () => [];
    api.getBacklinks = async () => [];
    api.renameEntry = async (from, to) => {
      window.__calls.push([from, to]);
      await new Promise(r => setTimeout(r, window.__renameMs));
      if (window.__renameFails) throw { code: 'Io', message: 'no' };
      return { new_rel: to, links_rewritten: 0 };
    };
    window.__TAURI__ = { core: { invoke: async () => null } };
    window._shouldUpdateLinksOnRename = async () => true;
  }));
  const h1 = (page) => page.locator('.workspace-leaf [data-role="inline-title"]');
  const calls = (page) => page.evaluate(() => window.__calls);
  const open = (page, ...paths) => page.evaluate(async (all) => {
    for (const p of all) await openFileInEditor(displayName(p), p, null, { newTab: true });
  }, paths);
  // A real click: it is the press that takes the focus from the title.
  const show = async (page, path) => {
    const id = await page.evaluate(p => _activeLeaf().tabs.find(t => t.path === p).id, path);
    await page.locator(`.tab[data-tab="${id}"]:visible`).click();
  };
  const inAndOut = async (page) => {
    await h1(page).click();
    await page.locator('.editor-body .cm-content').click();
    await page.waitForTimeout(100);
  };

  test('follows a rename made elsewhere', async ({ page }) => {
    await open(page, 'Old.md');
    await expect(h1(page)).toHaveText('Old');
    await page.evaluate(() => { startRename({ type: 'file' }, 'Old.md', null); });
    await page.keyboard.type('New');
    await page.keyboard.press('Enter');
    await expect(h1(page)).toHaveText('New');
    await expect(page.locator('[data-role="active-file-title"]').first()).toHaveText('New');
    await inAndOut(page);
    expect(await calls(page)).toEqual([['Old.md', 'New.md']]);
  });

  test('is left alone while the user is typing in it', async ({ page }) => {
    await open(page, 'Old.md');
    await h1(page).click();
    await page.keyboard.press('End');
    await page.keyboard.type(' mine');
    await page.evaluate(() => _remapOpenTabsForRename('Old.md', 'New.md'));
    await expect(h1(page)).toHaveText('Old mine');
  });

  for (const fails of [false, true]) {
    test(`stays with the note now shown when a ${fails ? 'failed' : 'slow'} rename ends`, async ({ page }) => {
      await open(page, 'x/B.md', 'A.md');
      await page.evaluate((f) => { window.__renameMs = 300; window.__renameFails = f; }, fails);
      await h1(page).click();
      await page.keyboard.press('End');
      await page.keyboard.type('2');
      await show(page, 'x/B.md');
      await expect.poll(() => calls(page)).toEqual([['A.md', 'A2.md']]);
      await page.waitForTimeout(500);
      await expect(h1(page)).toHaveText('B');
      await inAndOut(page);
      expect(await calls(page)).toEqual([['A.md', 'A2.md']]);
    });
  }

  test('keeps the dots of a name', async ({ page }) => {
    await open(page, '2024.01.15 meeting.md');
    await h1(page).click();
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('Team meeting');
    await page.keyboard.press('Enter');
    await expect.poll(() => calls(page)).toEqual([['2024.01.15 meeting.md', 'Team meeting.md']]);
  });

  test('is not translated for a real Welcome.md', async ({ page }) => {
    await page.evaluate(() => I18n.ensureLocale('es'));
    await open(page, 'Welcome.md');
    await expect(h1(page)).toHaveText('Welcome');
    await inAndOut(page);
    expect(await calls(page)).toEqual([]);
  });
});
