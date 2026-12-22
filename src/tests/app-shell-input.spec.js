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
