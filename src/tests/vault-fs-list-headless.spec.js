// Plugin file-system answers that must agree with the disk, against the real
// index.html script order:
// - adapter.list() lists one folder from disk (list_dir), dot-folders too
//   (Iconize lists its icon packs under configDir);
// - the sync fs shim (existsSync/statSync/readdirSync) agrees with the async
//   adapter for dot-paths;
// - a watcher 'renamed' entry never becomes a vault 'rename' without an old
//   path (Kanban/Excalidraw/Templater call oldPath.startsWith).
const { test, expect } = require('@playwright/test');
const { freshApp } = require('./fixtures/vault-disk-stub.js');

const LIST = ['Projects/', 'Projects/Alpha.md', 'Top.md'];

test('api.listDir invokes list_dir with the vault-relative path', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const calls = [];
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      calls.push([cmd, args]);
      if (args.rel === 'gone') throw { code: 'NotFound', message: 'not found' };
      return { entries: [], truncated: false };
    } } };
    const ok = await api.listDir('.jasper/icons');
    const err = await api.listDir('gone').catch(e => e);
    return { calls, ok, err };
  });
  expect(r.calls).toEqual([['list_dir', { rel: '.jasper/icons' }], ['list_dir', { rel: 'gone' }]]);
  expect(r.ok).toEqual({ entries: [], truncated: false });
  expect(r.err).toEqual({ code: 'NotFound', message: 'not found' });
});

test('adapter.list lists one folder from disk, dot-folders included', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const a = window.__pluginApp.vault.adapter;
    for (const p of ['.obsidian', '.obsidian/icons', '.obsidian/icons/pack']) window.__disk.set(p, 'dir');
    window.__disk.set('.obsidian/icons/a.svg', '<svg/>');
    window.__disk.set('.obsidian/icons/pack/b.svg', '<svg/>');
    window.__disk.set('Projects/Outside.md', 'not in the file list yet');
    const code = p => p.then(() => 'resolved', e => (e instanceof Error ? e.code : 'not an Error'));
    return {
      icons: await a.list('.obsidian/icons/'),
      root: await a.list('/'),
      projects: await a.list('Projects'),
      missing: await code(a.list('.obsidian/nope')),
      file: await code(a.list('Top.md')),
    };
  });
  expect(r.icons).toEqual({ files: ['.obsidian/icons/a.svg'], folders: ['.obsidian/icons/pack'] });
  expect(r.root).toEqual({ files: ['Top.md'], folders: ['.obsidian', 'Projects'] });
  expect(r.projects).toEqual({ files: ['Projects/Alpha.md', 'Projects/Outside.md'], folders: [] });
  expect(r.missing).toBe('ENOENT');
  expect(r.file).toBe('ENOTDIR');
});

test('sync fs calls agree with the async adapter for dot-paths', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const a = app.vault.adapter;
    const fs = window._createVaultFsShim(app);
    const out = {};
    const view = p => ({
      exists: fs.existsSync(p),
      isDir: fs.existsSync(p) ? fs.statSync(p).isDirectory() : null,
    });
    for (const p of ['.jasper', '.jasper/plugins', '.jasper/plugins/p']) window.__disk.set(p, 'dir');
    window.__disk.set('.jasper/plugins/p/cache.json', '{"a":1}');

    // Never touched by an async call: the documented approximation.
    out.untouched = fs.existsSync('.jasper/plugins/p/cache.json');
    // Once the adapter has seen it, the sync calls say the same.
    out.asyncExists = await a.exists('.jasper/plugins/p/cache.json');
    out.file = view('/vault/.jasper/plugins/p/cache.json');
    out.size = fs.statSync('.jasper/plugins/p/cache.json').size;
    out.parent = view('.jasper/plugins/p');
    out.dir = fs.readdirSync('.jasper/plugins/p');
    // A listing teaches every child, and drops what left the folder.
    window.__disk.set('.jasper/plugins/p/more.json', '[]');
    window.__disk.set('.jasper/plugins/p/sub', 'dir');
    await fs.promises.readdir('.jasper/plugins/p');
    out.listed = fs.readdirSync('.jasper/plugins/p').sort();
    out.sub = view('.jasper/plugins/p/sub');
    window.__disk.delete('.jasper/plugins/p/more.json');
    await a.list('.jasper/plugins/p');
    out.relisted = fs.readdirSync('.jasper/plugins/p').sort();
    out.moreGone = fs.existsSync('.jasper/plugins/p/more.json');
    // Deleted outside the app: the next async answer is the sync answer too.
    window.__disk.delete('.jasper/plugins/p/cache.json');
    out.asyncAfterDelete = await a.exists('.jasper/plugins/p/cache.json');
    out.syncAfterDelete = fs.existsSync('.jasper/plugins/p/cache.json');
    // The adapter's own writes, folders and deletes.
    await a.write('.jasper/plugins/p/new.json', 'é');
    out.written = view('.jasper/plugins/p/new.json');
    out.writtenSize = fs.statSync('.jasper/plugins/p/new.json').size;
    await a.mkdir('.obsidian/icons');
    out.made = [view('.obsidian'), view('.obsidian/icons')];
    await a.remove('.jasper/plugins/p/new.json');
    await a.rmdir('.obsidian', true);
    out.removed = [fs.existsSync('.jasper/plugins/p/new.json'), fs.existsSync('.obsidian/icons')];
    out.statMissing = (() => { try { fs.statSync('.obsidian'); return 'no throw'; } catch (e) { return e.code; } })();
    // A visible folder lists its seen dot-children next to the file list.
    await a.list('');
    out.root = fs.readdirSync('/vault').sort();
    // Visible paths still answer from the file list.
    out.visible = [view('Top.md'), view('Projects')];
    return out;
  });
  expect(r).toEqual({
    untouched: false,
    asyncExists: true,
    file: { exists: true, isDir: false },
    size: 7,
    parent: { exists: true, isDir: true },
    dir: ['cache.json'],
    listed: ['cache.json', 'more.json', 'sub'],
    sub: { exists: true, isDir: true },
    relisted: ['cache.json', 'sub'],
    moreGone: false,
    asyncAfterDelete: false,
    syncAfterDelete: false,
    written: { exists: true, isDir: false },
    writtenSize: 2,
    made: [{ exists: true, isDir: true }, { exists: true, isDir: true }],
    removed: [false, false],
    statMissing: 'ENOENT',
    root: ['.jasper', 'Projects', 'Top.md'],
    visible: [{ exists: true, isDir: false }, { exists: true, isDir: true }],
  });
});

test("a watcher 'renamed' entry fires create/modify/delete, never rename without an old path", async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    let batch = null;
    window.__TAURI__ = { event: { listen: (name, cb) => {
      if (name === 'vault://changed-batch') batch = cb;
      return Promise.resolve(() => {});
    } } };
    registerWatcherListener();
    // The tree the reload reads back is the fake disk.
    api.readVaultTree = async () => [...window.__disk.entries()]
      .filter(([k]) => !k.split('/').some(s => s.startsWith('.')))
      .sort(([x], [y]) => (x < y ? -1 : 1))
      .map(([k, v]) => ({
        kind: v === 'dir' ? 'folder' : 'file',
        name: k.split('/').pop(),
        rel_path: k,
        depth: k.split('/').length - 1,
      }));
    api.getFileCachedMetadata = async () => null;
    // The plugin list mirrors the tree, as after boot.
    VAULT = (await api.readVaultTree()).map(n => toVaultNode(n, new Set()));
    app._fileList = _vaultPluginFileList();

    const events = [];
    const thrown = [];
    for (const ev of ['create', 'modify', 'delete', 'rename']) {
      app.vault.on(ev, (file, oldPath) => {
        events.push([ev, file.path, oldPath === undefined ? 'no old path' : oldPath]);
        // What Kanban / Excalidraw / Templater do with it.
        if (ev === 'rename') try { oldPath.startsWith('x'); } catch (e) { thrown.push(e.message); }
      });
    }
    const top = app.vault.getAbstractFileByPath('Top.md');
    // macOS atomic save over Top.md (temp side filtered), a new note written
    // the same way, an outside rename of Projects/Alpha.md (both sides), and
    // a temp-like path that came and went within the batch.
    window.__disk.set('Fresh.md', 'x');
    window.__disk.delete('Projects/Alpha.md');
    window.__disk.set('Projects/Moved.md', 'text');
    await batch({ payload: [
      { kind: 'renamed', rel_path: 'Top.md' },
      { kind: 'renamed', rel_path: 'Fresh.md' },
      { kind: 'renamed', rel_path: 'Projects/Alpha.md' },
      { kind: 'renamed', rel_path: 'Projects/Moved.md' },
      { kind: 'renamed', rel_path: 'Never.md' },
      { kind: 'modified', rel_path: 'Projects/Moved.md' },
    ] });
    return { events, thrown, sameTop: events[0] && app.vault.getAbstractFileByPath('Top.md') === top };
  });
  expect(r.thrown).toEqual([]);
  expect(r.events).toEqual([
    ['modify', 'Top.md', 'no old path'],
    ['create', 'Fresh.md', 'no old path'],
    ['delete', 'Projects/Alpha.md', 'no old path'],
    ['create', 'Projects/Moved.md', 'no old path'],
    ['modify', 'Projects/Moved.md', 'no old path'],
  ]);
  expect(r.sameTop).toBe(true);
});
