// Seven ways text used to disappear without a word: steady typing never saved,
// a save over someone else's edit, two panes on one note, plugin writes over
// unsaved text, unreadable properties erased, and plugin text views (Kanban and
// the like) that missed renames, outside edits and failed saves. (The seventh,
// File Recovery, is in recovery.rs.) Runs the REAL index.html on a stubbed disk
// that refuses a write as `replace_file_at` does.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(async () => {
    closeVaultManager(true);
    window.__disk = { 'a.md': 'one\n\ntwo\n\nthree\n', 'b.md': 'B' };
    window.__writes = [];
    window.__failing = new Set();
    window.__toasts = [];
    window.__asked = 0;
    showToast = (m) => window.__toasts.push(m);
    window.confirm = async () => { window.__asked++; return false; };
    const commands = {
      read_file: ({ rel }) => {
        if (!(rel in window.__disk)) throw { code: 'NotFound' };
        return window.__disk[rel];
      },
      write_file: async ({ rel, contents, expected }) => {
        await new Promise(r => setTimeout(r, 20));
        const old = window.__disk[rel];
        if (old === undefined) throw { code: 'NotFound' };
        if (window.__failing.has(rel)) throw { code: 'Io', message: 'disk full' };
        if (expected != null && old !== expected && old !== contents) throw { code: 'Changed' };
        window.__disk[rel] = contents;
        window.__writes.push([rel, contents, Date.now()]);
      },
      rename_entry: ({ from, to }) => {
        window.__disk[to] = window.__disk[from];
        delete window.__disk[from];
        return { new_rel: to, links_rewritten: 0 };
      },
    };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => (commands[cmd] ? commands[cmd](args) : null) } };
    window.__tab = (path) => _allTabs().find(t => t.path === path);
    window.__wait = (ms) => new Promise(r => setTimeout(r, ms));
    // Type into a pane's live editor, as a key press does.
    window.__type = (leafId, at, insert) => getEditorHandle(leafId)._view().dispatch({ changes: { from: at, insert } });
    await openFileInEditor('a.md', 'a.md');
  });
});

const disk = (page, path) => page.evaluate(p => window.__disk[p], path);
const conflict = (page) => page.locator('.mod-conflict');

test('steady typing is saved while it goes on', async ({ page }) => {
  const got = await page.evaluate(async () => {
    const leaf = _activeLeaf().id;
    const start = Date.now();
    while (Date.now() - start < 3200) { window.__type(leaf, 0, 'x'); await window.__wait(100); }
    return { saves: window.__writes.length, first: window.__writes[0]?.[2] - start };
  });
  expect(got.saves).toBeGreaterThanOrEqual(1);
  expect(got.first).toBeLessThan(2600);
});

test('a save never lands on an edit the watcher has not reported', async ({ page }) => {
  await page.evaluate(async () => {
    window.__type(_activeLeaf().id, 0, 'mine ');
    window.__disk['a.md'] = 'from another device';
    await window.__wait(700);
  });
  await expect(conflict(page)).toBeVisible();
  expect(await disk(page, 'a.md')).toBe('from another device');
  expect(await page.evaluate(() => [window.__tab('a.md').content.slice(0, 5), window.__toasts])).toEqual(['mine ', []]);

  // Changed once more while the question is open: asked again, not overwritten.
  await page.evaluate(() => { window.__disk['a.md'] = 'third version'; });
  await conflict(page).locator('button').first().click();
  await expect(conflict(page)).toBeVisible();
  expect(await disk(page, 'a.md')).toBe('third version');
  await conflict(page).locator('button').first().click();
  await expect.poll(() => disk(page, 'a.md')).toBe('mine one\n\ntwo\n\nthree\n');
});

test('a save queued behind another save of the same tab goes through', async ({ page }) => {
  const got = await page.evaluate(async () => {
    const leaf = _activeLeaf().id;
    const saves = ['1', '2', '3'].map(key => { window.__type(leaf, 0, key); return saveActiveTab(window.__tab('a.md').id, leaf); });
    await Promise.all(saves);
    return [window.__writes.map(w => w[1].slice(0, 3)), window.__tab('a.md').dirty, hasHeldConflicts()];
  });
  expect(got).toEqual([['1on', '21o', '321'], false, false]);
});

test('an unsaved canvas is not saved over an outside edit either', async ({ page }) => {
  const got = await page.evaluate(async () => {
    const node = (text) => ({ nodes: [{ id: 'n', type: 'text', text, x: 0, y: 0, width: 250, height: 60 }], edges: [] });
    window.__disk['c.canvas'] = JSON.stringify(node('v1'));
    await openFileInEditor('c.canvas', 'c.canvas', { newTab: true });
    await window.__wait(100);
    const leaf = _activeLeaf().id;
    _canvasStateFor(leaf).model.nodes[0].text = 'mine';
    scheduleCanvasSave(leaf);
    const theirs = window.__disk['c.canvas'] = JSON.stringify(node('theirs'));
    await window.__wait(700);
    return [window.__disk['c.canvas'] === theirs, hasHeldConflicts(), window.__toasts];
  });
  expect(got).toEqual([true, true, []]);
});

test.describe('one note in two panes', () => {
  test.beforeEach(({ page }) => page.evaluate(async () => {
    window.__left = _activeLeaf().id;
    window.__right = splitLeaf(state.workspace, window.__left, 'horizontal');
    renderWorkspaceTree();
    state.workspace.activeLeafId = window.__right;
    await openFileInEditor('a.md', 'a.md');
    await window.__wait(50);
  }));

  test('edits in different places are both kept', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__type(window.__left, 0, 'LEFT ');
      window.__type(window.__right, 'one\n\ntwo\n\nthree'.length, ' RIGHT');
      await window.__wait(1500);
      return [window.__disk['a.md'], getEditorHandle(window.__left).getDoc(), getEditorHandle(window.__right).getDoc(),
        hasHeldConflicts(), _allTabs().some(t => t.dirty), window.__writes.map(w => w[1])];
    });
    const both = 'LEFT one\n\ntwo\n\nthree RIGHT\n';
    // The file never loses the first pane's text on the way, not even briefly:
    // the second pane's save was already queued when the merge came.
    expect(got).toEqual([both, both, both, false, false, ['LEFT one\n\ntwo\n\nthree\n', both]]);
  });

  test('edits in the same place are asked about, neither is dropped', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__type(window.__left, 0, 'LEFT ');
      window.__type(window.__right, 0, 'RIGHT ');
      await window.__wait(1200);
      return [window.__disk['a.md'], getEditorHandle(window.__left).getDoc(), getEditorHandle(window.__right).getDoc()]
        .map(t => t.split(' ')[0]);
    });
    expect(new Set(got.slice(1))).toEqual(new Set(['LEFT', 'RIGHT']));
    expect(got[0]).toMatch(/^(LEFT|RIGHT)$/);
    await expect(conflict(page)).toBeVisible();
  });
});

test.describe('plugins', () => {
  test.beforeEach(({ page }) => page.evaluate(async () => {
    await _ensurePluginVendorBundles();
    window._installObsidianDomHelpers();
    const app = window.__pluginApp = new window.__obsidianModule.App();
    Object.assign(window.__disk, { 'fm.md': '---\ntitle: ok\n---\nbody\n', 'board.brd': 'v1' });
    app._fileList = Object.keys(window.__disk);
    window.__file = (path) => app.vault.getAbstractFileByPath(path);
    class Board extends window.__obsidianModule.TextFileView {
      getViewType() { return 'board'; }
      getDisplayText() { return 'board'; }
      add(text) { this.data += text; this.requestSave(); }
    }
    app.viewRegistry.registerView('board', leaf => (window.__board = new Board(leaf)));
    app.viewRegistry.registerExtensions(['brd'], 'board');
    window.__openBoard = async () => {
      const leaf = _activeLeaf();
      const tab = { id: 'brd', type: 'board', title: 'board', path: 'board.brd', dirty: false };
      leaf.tabs.push(tab);
      leaf.activeTabId = tab.id;
      renderTabs(leaf.id);
      renderEditorForActiveTab(leaf.id);
      for (let i = 0; i < 50 && window.__board?.data !== 'v1'; i++) await window.__wait(20);
      return [leaf, tab];
    };
  }));

  test('a plugin write keeps what is being typed', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__type(_activeLeaf().id, 0, 'typed ');
      await __pluginApp.vault.modify(window.__file('a.md'), 'one\n\ntwo\n\nthree\nadded by a plugin\n');
      await window.__wait(700);
      return [window.__disk['a.md'], getEditorHandle(_activeLeaf().id).getDoc(), hasHeldConflicts()];
    });
    const both = 'typed one\n\ntwo\n\nthree\nadded by a plugin\n';
    expect(got).toEqual([both, both, false]);
  });

  test('a plugin write that meets the typed text asks, also during a conflict', async ({ page }) => {
    const got = await page.evaluate(async () => {
      const editor = () => getEditorHandle(_activeLeaf().id).getDoc().split(' ')[0];
      window.__type(_activeLeaf().id, 0, 'typed ');
      await __pluginApp.vault.modify(window.__file('a.md'), 'PLUGIN');
      const first = [editor(), hasHeldConflicts()];
      await __pluginApp.vault.modify(window.__file('a.md'), 'PLUGIN 2');
      await window.__wait(700);
      return [...first, editor(), window.__disk['a.md']];
    });
    expect(got).toEqual(['typed', true, 'typed', 'PLUGIN 2']);
    await expect(conflict(page)).toBeVisible();
  });

  test('process() starts over when the file changes under it', async ({ page }) => {
    const got = await page.evaluate(async () => {
      let runs = 0;
      await __pluginApp.vault.process(window.__file('b.md'), (text) => {
        if (runs++ === 0) window.__disk['b.md'] = 'B from sync';
        return text + ' +tag';
      });
      return [runs, window.__disk['b.md']];
    });
    expect(got).toEqual([2, 'B from sync +tag']);
  });

  test('properties that are not valid YAML are left alone', async ({ page }) => {
    const got = await page.evaluate(async () => {
      const out = [];
      const edit = async () => {
        try {
          await __pluginApp.fileManager.processFrontMatter(window.__file('fm.md'), fm => { fm.seen = true; });
          return 'written';
        } catch (_) { return 'refused'; }
      };
      for (const yaml of ['title: Q3: the plan\ntags: [a, b]', '- a\n- list', 'just text', '', 'title: fine']) {
        const before = window.__disk['fm.md'] = `---\n${yaml}\n---\nbody\n`;
        out.push([await edit(), window.__disk['fm.md'] === before, window.__disk['fm.md'].includes('seen: true')]);
      }
      return out;
    });
    const refused = ['refused', true, false];
    const written = ['written', false, true];
    expect(got).toEqual([refused, refused, refused, written, written]);
  });

  test('a plugin view follows a rename and says when a save fails', async ({ page }) => {
    const got = await page.evaluate(async () => {
      const [leaf, tab] = await window.__openBoard();
      const renames = [];
      __pluginApp.vault.on('rename', (f, old) => renames.push([f.path, old]));
      await _renameWithOpenTabs('board.brd', 'plan.brd', () => api.renameEntry('board.brd', 'plan.brd', true));
      window.__board.add(' +card');
      const dirtyAtOnce = tab.dirty;
      await window.__wait(700);
      const saved = [window.__board.file.path, window.__disk['plan.brd'], 'board.brd' in window.__disk, tab.dirty];
      window.__failing.add('plan.brd');
      window.__board.add(' +lost?');
      await window.__wait(700);
      const failed = [window.__toasts.length, tab.dirty, _hasUnsavedText()];
      closeActiveTab();
      await window.__wait(200);
      return { renames, dirtyAtOnce, saved, failed, closing: [window.__asked, leaf.tabs.includes(tab)] };
    });
    expect(got).toEqual({
      renames: [['plan.brd', 'board.brd']],
      dirtyAtOnce: true,
      saved: ['plan.brd', 'v1 +card', false, false],
      failed: [1, true, true],
      closing: [1, true],
    });
  });

  test('a plugin that renames a file hears of it once', async ({ page }) => {
    const got = await page.evaluate(async () => {
      const file = window.__file('b.md');
      const renames = [];
      __pluginApp.vault.on('rename', (f, old) => renames.push([f === file, f.path, old]));
      await __pluginApp.vault.rename(file, 'z.md');
      return [renames, file.path, __pluginApp._fileList.filter(p => /^[bz]\.md$/.test(p))];
    });
    expect(got).toEqual([[[true, 'z.md', 'b.md']], 'z.md', ['z.md']]);
  });

  test('a plugin view shows an outside edit instead of writing over it', async ({ page }) => {
    const got = await page.evaluate(async () => {
      await window.__openBoard();
      window.__disk['board.brd'] = 'v2';
      _applyWatcherChangeToTabs('board.brd');
      await window.__wait(100);
      const shown = window.__board.data;
      window.__board.add(' +card');
      await window.__wait(700);
      return [shown, window.__disk['board.brd'], hasHeldConflicts()];
    });
    expect(got).toEqual(['v2', 'v2 +card', false]);
  });

  test('a plugin view asks when both sides changed, and takes either answer', async ({ page }) => {
    const change = (text) => page.evaluate(async (theirs) => {
      window.__board.add(' +mine');
      window.__disk['board.brd'] = theirs; // not reported by the watcher yet
      await window.__wait(700);
    }, text);
    await page.evaluate(() => window.__openBoard());
    await change('theirs');
    await expect(conflict(page)).toBeVisible();
    expect(await disk(page, 'board.brd')).toBe('theirs');
    await conflict(page).locator('button').nth(1).click();
    await expect.poll(() => page.evaluate(() => window.__board.data)).toBe('theirs');

    await change('theirs 2');
    await expect(conflict(page)).toBeVisible();
    await conflict(page).locator('button').first().click();
    await expect.poll(() => disk(page, 'board.brd')).toBe('theirs +mine');
  });
});

test('typing in a tab that was still loading does not cancel the save of the one before', async ({ page }) => {
  const got = await page.evaluate(async () => {
    const leaf = _activeLeaf();
    leaf.tabs.push({ id: 'restored', title: 'b', type: 'md', path: 'b.md', dirty: false, content: null });
    window.__type(leaf.id, 0, 'typed ');
    leaf.activeTabId = 'restored';
    renderEditorForActiveTab(leaf.id);
    for (let i = 0; i < 50 && getEditorHandle(leaf.id)?.getDoc() !== 'B'; i++) await window.__wait(5);
    window.__type(leaf.id, 0, 'x');
    await window.__wait(900);
    return [window.__disk['a.md'].slice(0, 9), window.__disk['b.md'], window.__tab('a.md').dirty];
  });
  expect(got).toEqual(['typed one', 'xB', false]);
});

test('loading a saved layout keeps a canvas that could not be saved', async ({ page }) => {
  const got = await page.evaluate(async () => {
    const node = (text) => ({ nodes: [{ id: 'n', type: 'text', text, x: 0, y: 0, width: 250, height: 60 }], edges: [] });
    window.__disk['c.canvas'] = JSON.stringify(node('v1'));
    await openFileInEditor('c.canvas', 'c.canvas', { newTab: true });
    await window.__wait(100);
    const leaf = _activeLeaf().id;
    window.__failing.add('c.canvas');
    _canvasStateFor(leaf).model.nodes[0].text = 'mine';
    scheduleCanvasSave(leaf);
    state.vaultConfig = { saved_workspaces: { one: {
      root: { kind: 'leaf', id: 'l1', activeTabId: 't1', tabs: [{ id: 't1', title: 'b', type: 'md', path: 'b.md' }] }, activeLeafId: 'l1' } } };
    await applyWorkspaceLayout('one');
    const kept = [!!window.__tab('c.canvas')?.dirty, !!window.__tab('b.md')];
    window.__failing.clear();
    await applyWorkspaceLayout('one');
    return [...kept, !!window.__tab('c.canvas'), !!window.__tab('b.md'), window.__disk['c.canvas'].includes('mine')];
  });
  expect(got).toEqual([true, false, false, true, true]);
});
