// Pop-out windows: nothing typed may be lost or land in another vault when the
// owner closes or switches, and two windows on one note never overwrite each
// other. Runs the REAL index.html; the backend and the window API are stubs.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(async () => {
    closeVaultManager(true);
    window.__disk = { 'a.md': 'A', 'b.md': 'B' };
    window.__failing = new Set();
    window.__log = [];
    window.__answer = false;
    window.__toasts = [];
    window.__heard = {};
    window.__outcome = () => ({ outcome: 'closed', closed: [] });
    showToast = (m) => window.__toasts.push(m);
    window.confirm = async () => { window.__log.push('ask'); return window.__answer; };
    let n = 0;
    const answers = {
      open_floating_leaf: () => `floating-${n++}`,
      close_popouts: (a) => window.__outcome(a),
      // Refuses like the backend: `expected` is what the edit started from.
      write_file: async ({ rel, contents, expected }) => {
        await new Promise(r => setTimeout(r, 20));
        if (window.__failing.has(rel)) throw { code: 'Io', message: 'disk full' };
        const old = window.__disk[rel];
        if (expected != null && old !== expected && old !== contents) throw { code: 'Changed' };
        window.__disk[rel] = contents;
        window.__log.push(`write ${rel}`);
      },
    };
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          if (/popout|floating/.test(cmd)) window.__log.push(args && args.reply ? args.reply : cmd);
          return answers[cmd] ? answers[cmd](args) : null;
        },
      },
      event: { listen: async (name, fn) => { window.__heard[name] = fn; } },
      window: {
        getCurrentWindow: () => ({
          onCloseRequested: async (fn) => { window.__closeHandler = fn; },
          destroy: async () => { window.__log.push('destroy'); },
          close: async () => { window.__log.push('close'); },
        }),
      },
    };
    api.readFile = async (path) => window.__disk[path];
    await openFileInEditor('a.md', 'a.md');
    await openFileInEditor('b.md', 'b.md', { newTab: true });
    window.__tab = (path) => _allTabs().find(t => t.path === path);
    window.__edit = (path, text) => {
      const tab = window.__tab(path);
      Object.assign(tab, { _diskText: tab.content, content: text, dirty: true, _version: (tab._version || 0) + 1 });
    };
    window.__open = () => _allTabs().filter(t => t.path).map(t => t.path).sort();
    window.__popOut = (path) => popOutTab(_activeLeaf().id, window.__tab(path).id);
    // The user or the system asks this window to close. True: Tauri would
    // destroy it at once because the handler did not prevent that.
    window.__requestClose = async () => {
      let prevented = false;
      await window.__closeHandler({ preventDefault: () => { prevented = true; } });
      return !prevented;
    };
    window.__log.length = 0;
  });
});

test('the pane menu moves a tab, saving it first', async ({ page }) => {
  await page.evaluate(() => window.__edit('b.md', 'typed'));
  await page.locator('[data-action="open-pane-menu"]:visible').first().click();
  await page.getByText('Move to new window').click();
  await expect.poll(() => page.evaluate(() => window.__open())).toEqual(['a.md']);
  const got = await page.evaluate(() => [
    window.__log, window.__disk['b.md'], state.workspace.floatingWindows.map(f => [f.label, f.tree.tabs[0].path])]);
  expect(got).toEqual([['write b.md', 'open_floating_leaf'], 'typed', [['floating-0', 'b.md']]]);
});

test('a tab that cannot be saved is not moved', async ({ page }) => {
  const got = await page.evaluate(async () => {
    window.__failing.add('b.md');
    window.__edit('b.md', 'typed');
    await window.__popOut('b.md');
    return [window.__open(), window.__tab('b.md').content, window.__log, window.__toasts.length];
  });
  expect(got).toEqual([['a.md', 'b.md'], 'typed', [], 1]);
});

test('text typed while the window opens is saved before the tab goes', async ({ page }) => {
  const got = await page.evaluate(async () => {
    const open = api.openFloatingLeaf;
    api.openFloatingLeaf = async function (...a) { window.__edit('b.md', 'late'); return open.apply(this, a); };
    await window.__popOut('b.md');
    return [window.__open(), window.__disk['b.md']];
  });
  expect(got).toEqual([['a.md'], 'late']);
});

test('closing the window closes its pop-outs first and keeps their place', async ({ page }) => {
  const got = await page.evaluate(async () => {
    await window.__popOut('b.md');
    registerCloseFlush();
    window.__log.length = 0;
    window.__outcome = () => ({
      outcome: 'closed',
      closed: [{ label: 'floating-0', state: {
        tree: { kind: 'leaf', id: 'l', activeTabId: 't', tabs: [{ id: 't', title: 'c', type: 'md', path: 'c.md' }] },
        bounds: { x: 7, y: 8, width: 500, height: 400 }, maximized: false } }],
    });
    window.__edit('a.md', 'typed');
    const destroyedByTauri = await window.__requestClose();
    const [fw] = serializeWorkspace(state.workspace).floatingWindows;
    return [destroyedByTauri, window.__log, fw.tree.tabs[0].path, fw.x, fw.width];
  });
  expect(got).toEqual([false, ['close_popouts', 'write a.md', 'destroy'], 'c.md', 7, 500]);
});

test('unsaved text kept in a pop-out keeps the window and the vault', async ({ page }) => {
  const got = await page.evaluate(async () => {
    await window.__popOut('b.md');
    registerCloseFlush();
    window.__outcome = () => ({ outcome: 'kept', closed: [] });
    await window.__requestClose();
    const switched = await _prepareVaultSwitch();
    return [window.__log.includes('destroy'), switched, !!state.vaultSwitching, state.popoutsClosing];
  });
  expect(got).toEqual([false, false, false, false]);
});

test('a vault switch closes the pop-outs, and one that fails opens them again', async ({ page }) => {
  const got = await page.evaluate(async () => {
    state.vaultOpen = true;
    await window.__popOut('b.md');
    window.__outcome = () => ({ outcome: 'closed', closed: [{ label: 'floating-0', state: null }] });
    window.__log.length = 0;
    const switched = await _prepareVaultSwitch();
    const during = window.__log.slice();
    await window.__popOut('a.md'); // too late for another one
    await _abortVaultSwitch();
    await new Promise(r => setTimeout(r, 20));
    return [switched, during, window.__log.slice(during.length), state.workspace.floatingWindows.map(f => f.label)];
  });
  expect(got).toEqual([true, ['close_popouts'], ['open_floating_leaf'], ['floating-1']]);
});

test('a pop-out that does not answer is only dropped when the user says so', async ({ page }) => {
  const got = await page.evaluate(async () => {
    await window.__popOut('b.md');
    const forced = [];
    window.__outcome = ({ force }) => { forced.push(force); return { outcome: force ? 'closed' : 'stuck', closed: [] }; };
    const kept = await closePopouts();
    window.__answer = true;
    const dropped = await closePopouts();
    return [kept, dropped, forced];
  });
  expect(got).toEqual([false, true, [false, false, true]]);
});

test('a second close request while the first one asks does not end the window', async ({ page }) => {
  const got = await page.evaluate(async () => {
    registerCloseFlush();
    window.__failing.add('b.md');
    window.__edit('b.md', 'typed');
    let answer;
    window.confirm = () => new Promise(r => { answer = r; });
    const first = window.__requestClose();
    await new Promise(r => setTimeout(r, 60));
    const second = await window.__requestClose();
    answer(false);
    return [await first, second, window.__log.includes('destroy'), window.__tab('b.md').content];
  });
  expect(got).toEqual([false, false, false, 'typed']);
});

test('the layout follows a pop-out, and drops one the user closed', async ({ page }) => {
  const got = await page.evaluate(async () => {
    registerPopoutListeners();
    await window.__popOut('b.md');
    window.__heard['popout://changed']({ payload: { label: 'floating-0', state: {
      tree: { kind: 'leaf', id: 'l', activeTabId: 't', tabs: [{ id: 't', title: 'c', type: 'md', path: 'c.md' }] },
      bounds: null, maximized: true } } });
    const [fw] = state.workspace.floatingWindows;
    const seen = [fw.tree.tabs[0].path, fw.maximized, fw.width];
    window.__heard['popout://closed']({ payload: 'floating-0' });
    return [...seen, state.workspace.floatingWindows.length];
  });
  expect(got).toEqual(['c.md', true, 760, 0]);
});

test('a save never replaces what the other window wrote', async ({ page }) => {
  const got = await page.evaluate(async () => {
    await window.__popOut('b.md');
    window.__edit('a.md', 'typed here');
    window.__disk['a.md'] = 'typed in the pop-out';
    await saveActiveTab(window.__tab('a.md').id, _activeLeaf().id);
    return [window.__disk['a.md'], window.__tab('a.md').content, hasHeldConflicts()];
  });
  expect(got).toEqual(['typed in the pop-out', 'typed here', true]);
});

test('the file tree picks up a note a pop-out created or renamed', async ({ page }) => {
  const got = await page.evaluate(async () => {
    let reads = 0;
    api.readVaultTree = async () => { reads++; return [{ kind: 'file', name: 'a.md', rel_path: 'a.md', depth: 0 }]; };
    await reloadVaultTree();
    registerOwnWriteListeners();
    const own = (...paths) => window.__heard['vault://own-changes']({ payload: paths });
    own('new.md');
    const before = reads; // no pop-out: this window reloads after its own work
    await window.__popOut('b.md');
    own('a.md', '.jasper/workspace.json');
    const known = reads;
    own('new.md');
    const created = reads;
    window.__heard['vault://entry-renamed']({ payload: { from: 'a.md', to: 'z.md' } });
    return [before, known, created, reads];
  });
  expect(got).toEqual([1, 1, 2, 3]);
});

test.describe('inside a pop-out', () => {
  test.beforeEach(({ page }) => page.evaluate(() => {
    state.isFloatingWindow = true;
    state.sharesVault = true;
    registerCloseFlush();
  }));

  test('closing saves, reports what it showed, then goes', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__edit('b.md', 'typed');
      await window.__requestClose();
      return window.__log;
    });
    expect(got).toEqual(['saving', 'write b.md', 'saving', 'popout_report', 'destroy']);
  });

  test('its owner hears that unsaved text was kept', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__failing.add('b.md');
      window.__edit('b.md', 'typed');
      await window.__requestClose();
      return window.__log;
    });
    expect(got).toEqual(['saving', 'asking', 'ask', 'kept']);
  });

  test('commands that belong to the main window do nothing but say so', async ({ page }) => {
    const got = await page.evaluate(() => {
      for (const a of ['toggle-bookmark', 'open-settings', 'open-vault-manager', 'split-right']) handleAction(a, null);
      return [window.__toasts.length, state.bookmarks.size, state.workspace.root.kind,
        document.getElementById('vault-manager-modal').classList.contains('hidden')];
    });
    expect(got).toEqual([4, 0, 'leaf', true]);
  });

  test('closing the last tab closes the window', async ({ page }) => {
    const got = await page.evaluate(async () => {
      const leaf = _activeLeaf();
      leaf.tabs = leaf.tabs.filter(t => t.path); // the page's own welcome tabs
      await closeActiveTab();
      const after = window.__log.includes('close');
      await closeActiveTab();
      return [after, window.__log.includes('close')];
    });
    expect(got).toEqual([false, true]);
  });
});
