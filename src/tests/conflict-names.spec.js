// The question "this file changed on disk while you have unsaved edits" names
// the file. A plugin view's tab is titled after the view, so with several
// Kanban boards open every question read "Kanban was changed ...". Runs the
// REAL index.html on a stubbed disk.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(async () => {
    closeVaultManager(true);
    window.__disk = { 'notes/Plan.md': 'text', 'Work/Todo.brd': 'v1', 'Home/<b>Todo.brd': 'v1' };
    const commands = {
      read_file: ({ rel }) => {
        if (!(rel in window.__disk)) throw { code: 'NotFound' };
        return window.__disk[rel];
      },
      write_file: ({ rel, contents, expected }) => {
        if (expected != null && window.__disk[rel] !== expected) throw { code: 'Changed' };
        window.__disk[rel] = contents;
      },
      rename_entry: ({ from, to }) => {
        window.__disk[to] = window.__disk[from];
        delete window.__disk[from];
        return { new_rel: to, links_rewritten: 0 };
      },
    };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => (commands[cmd] ? commands[cmd](args) : null) } };
    window.__until = async (ok) => { for (let i = 0; i < 100 && !ok(); i++) await new Promise(r => setTimeout(r, 20)); };

    await _ensurePluginVendorBundles();
    window._installObsidianDomHelpers();
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._fileList = Object.keys(window.__disk);
    class Board extends window.__obsidianModule.TextFileView {
      getViewType() { return 'board'; }
      getDisplayText() { return 'Kanban'; }
      add(text) { this.data += text; this.requestSave(); }
    }
    app.viewRegistry.registerView('board', leaf => (window.__board = new Board(leaf)));
    app.viewRegistry.registerExtensions(['brd'], 'board');
    window.__openBoard = async (path) => {
      const leaf = _activeLeaf();
      const tab = { id: path, type: 'board', title: 'Kanban', path, dirty: false };
      leaf.tabs.push(tab);
      leaf.activeTabId = tab.id;
      renderTabs(leaf.id);
      renderEditorForActiveTab(leaf.id);
      await window.__until(() => window.__board?.file?.path === path && window.__board.data === 'v1');
    };
    // Unsaved text here, another version on disk, and the save that finds out.
    window.__clash = (path) => { window.__board.add(' mine'); window.__disk[path] = 'theirs'; };
  });
});

const questions = (page) => page.locator('.mod-conflict > div:first-child');
const asks = (page, name) => page.evaluate(n => I18n.t('conflict.message', { name: n }), name);

test('each open board is asked about by its own file', async ({ page }) => {
  for (const path of ['Work/Todo.brd', 'Home/<b>Todo.brd']) {
    await page.evaluate(async (p) => { await window.__openBoard(p); window.__clash(p); }, path);
    await expect(questions(page).last()).toHaveText(await asks(page, path));
  }
  await expect(questions(page)).toHaveCount(2);
  await expect(page.locator('.mod-conflict b')).toHaveCount(0); // a file name is text, not markup
});

test('a renamed board is asked about by its new name', async ({ page }) => {
  await page.evaluate(async () => {
    await window.__openBoard('Work/Todo.brd');
    await _renameWithOpenTabs('Work/Todo.brd', 'Work/Done.brd', () => api.renameEntry('Work/Todo.brd', 'Work/Done.brd', true));
    window.__clash('Work/Done.brd');
  });
  await expect(questions(page)).toHaveText(await asks(page, 'Work/Done.brd'));
});

test('a note is still asked about by its title', async ({ page }) => {
  await page.evaluate(async () => {
    await openFileInEditor('Plan.md', 'notes/Plan.md');
    const editor = () => getEditorHandle(_activeLeaf().id);
    await window.__until(() => editor()?.getDoc() === 'text');
    editor()._view().dispatch({ changes: { from: 0, insert: 'mine ' } });
    window.__disk['notes/Plan.md'] = 'theirs';
  });
  const title = await page.evaluate(() => _allTabs().find(t => t.path === 'notes/Plan.md').title);
  expect(title).toMatch(/^Plan(\.md)?$/);
  await expect(questions(page)).toHaveText(await asks(page, title));
});
