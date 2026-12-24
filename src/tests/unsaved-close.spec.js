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

// Two buttons that end the page without asking the window to close.
test.describe('install an update, restricted mode', () => {
  test.beforeEach(({ page }) => page.evaluate(() => {
    state.activeVaultId = 'vault-1';
    window.__log = [];
    window.reopenPopouts = () => window.__log.push('reopen');
    const inner = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = async (cmd, args) => {
      if (cmd === 'get_restricted_mode') return false;
      if (cmd === 'set_restricted_mode') {
        window.__log.push([cmd, args.vaultId, args.restricted]);
        return true;
      }
      const out = await inner(cmd, args);
      if (/^(write_file|install_update|set_community_plugins)$/.test(cmd)) window.__log.push(cmd);
      return out;
    };
  }));
  const enter = async (page) => {
    await page.evaluate(() => { openSettings('community-plugins'); });
    await page.locator('#setting-community-restricted-btn').waitFor({ state: 'attached' });
    await page.waitForFunction(() => document.getElementById('setting-community-restricted-btn').dataset.bound);
  };

  test('installing an update saves the note first', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__edit('b.md', 'typed');
      await confirmInstallUpdate();
      return [window.__disk['b.md'], window.__log, window.__asked];
    });
    expect(got).toEqual(['typed', ['write_file', 'install_update'], 0]);
  });

  test('installing an update asks before dropping text that cannot be saved', async ({ page }) => {
    const got = await page.evaluate(async () => {
      window.__toasts = [];
      window.__failing.add('b.md');
      window.__edit('b.md', 'typed');
      await window.__save('b.md'); // tells the user about the disk
      showToast = (m) => window.__toasts.push(m);
      await confirmInstallUpdate();
      const kept = [window.__asked, [...window.__log], document.getElementById('update-dialog-install').disabled,
        window.__toasts.some(t => t.includes(I18n.t('updater.install_failed', { message: '' })))];
      window.__answer = true;
      await confirmInstallUpdate();
      return [...kept, window.__log];
    });
    expect(got).toEqual([1, ['reopen'], false, false, ['reopen', 'install_update']]);
  });

  test('text typed while the update downloads is saved before it is installed', async ({ page }) => {
    const got = await page.evaluate(async () => {
      api.downloadUpdate = async () => { window.__log.push('download'); window.__edit('b.md', 'typed late'); };
      await confirmInstallUpdate();
      return [window.__disk['b.md'], window.__log];
    });
    expect(got).toEqual(['typed late', ['download', 'write_file', 'install_update']]);
  });

  // The other vault windows end with the app. `answers`: what each one says
  // when it is asked to save, null for a window that is hung.
  const install = (page, answers) => page.evaluate(async (said) => {
    const heard = {};
    window.__TAURI__.event = {
      listen: async (name, fn) => { (heard[name] ||= new Set()).add(fn); return () => heard[name].delete(fn); },
      emit: async (name) => { window.__log.push(name); },
      emitTo: async (label, name) => {
        window.__log.push(`${label} ${name}`);
        for (const [event, phase] of said[label]) {
          await window.__wait(5);
          for (const fn of [...(heard[event] || [])]) fn({ payload: { label, phase } });
        }
      },
    };
    window.__wait = ms => new Promise(r => setTimeout(r, ms));
    window.__TAURI__.window = { getAllWindows: async () => ['main', 'floating-0', ...Object.keys(said)].map(label => ({ label })) };
    const real = window.setTimeout;
    window.setTimeout = (fn, ms) => real(fn, ms === 5000 ? 50 : ms); // the wait for a hung window
    window.__edit('b.md', 'typed');
    await confirmInstallUpdate();
    window.setTimeout = real;
    const left = Object.values(heard).reduce((n, set) => n + set.size, 0);
    return [window.__log, window.__asked, left, document.getElementById('update-dialog-install').disabled];
  }, answers);
  const reply = (...phases) => phases.map(phase => ['app://restart-reply', phase]);
  const ask = label => `${label} app://save-for-restart`;

  test('installing an update waits until the other vault windows have saved', async ({ page }) => {
    const got = await install(page, { 'vault-1': reply('saving', 'saved'), 'vault-2': [...reply('saving'), ['tauri://destroyed']] });
    expect(got).toEqual([[ask('vault-1'), ask('vault-2'), 'write_file', 'install_update'], 0, 0, true]);
  });

  test('unsaved text kept in another vault window stops the update', async ({ page }) => {
    const got = await install(page, { 'vault-1': reply('saving', 'kept'), 'vault-2': reply('saved') });
    expect(got).toEqual([[ask('vault-1'), 'app://restart-cancelled'], 0, 0, false]);
  });

  test('a window that does not answer is only ended when the user says so', async ({ page }) => {
    const got = await install(page, { 'vault-1': [] });
    expect(got).toEqual([[ask('vault-1'), 'app://restart-cancelled'], 1, 0, false]);
  });

  test('pop-outs closed for an install that fails open again, once', async ({ page }) => {
    const got = await page.evaluate(async () => {
      api.installUpdate = async () => { throw { message: 'no' }; };
      await confirmInstallUpdate();
      return window.__log;
    });
    expect(got).toEqual(['reopen']);
  });

  test('a vault window asked to save for a restart does, and says how it went', async ({ page }) => {
    const got = await page.evaluate(async () => {
      const heard = {};
      window.__TAURI__.event = {
        listen: async (name, fn) => { heard[name] = fn; return () => {}; },
        emitTo: async (to, name, p) => { window.__log.push([to, name, p.label, p.phase].join(' ')); },
      };
      window.__TAURI__.window = { getCurrentWindow: () => ({ label: 'vault-1' }) };
      registerRestartListeners();
      window.__edit('b.md', 'typed');
      await heard['app://save-for-restart']({});
      heard['app://restart-cancelled']({});
      window.__failing.add('b.md');
      window.__edit('b.md', 'more');
      await heard['app://save-for-restart']({});
      heard['app://restart-cancelled']({}); // its pop-outs are open again by now
      return [window.__log, window.__disk['b.md'], window.__asked];
    });
    const says = phase => `main app://restart-reply vault-1 ${phase}`;
    expect(got).toEqual([[says('saving'), 'write_file', says('saved'), 'reopen', says('saving'), 'reopen', says('kept')], 'typed', 1]);
  });

  test('restricted mode saves the note before the page reloads', async ({ page }) => {
    await enter(page);
    await page.evaluate(() => {
      window.__edit('b.md', 'typed');
      sessionStorage.setItem('log', '[]');
      _runQuitHandlers = async () => {
        window.__log.push('quit handlers');
        sessionStorage.setItem('log', JSON.stringify([window.__disk['b.md'], ...window.__log]));
      };
    });
    await Promise.all([
      page.waitForEvent('load'),
      page.evaluate(() => { document.getElementById('setting-community-restricted-btn').click(); }),
    ]);
    // Without the Tauri window API the page runs the quit handlers once more.
    expect((await page.evaluate(() => JSON.parse(sessionStorage.getItem('log')))).slice(0, 4))
      .toEqual(['typed', 'write_file', ['set_restricted_mode', 'vault-1', true], 'quit handlers']);
  });

  test('restricted mode does nothing when the user keeps unsaved text', async ({ page }) => {
    await enter(page);
    const got = await page.evaluate(async () => {
      window.__failing.add('b.md');
      window.__edit('b.md', 'typed');
      document.getElementById('setting-community-restricted-btn').click();
      await window.__settle();
      return [window.__asked, window.__log, _allTabs().find(t => t.path === 'b.md').content];
    });
    expect(got).toEqual([1, ['reopen'], 'typed']);
  });
});
