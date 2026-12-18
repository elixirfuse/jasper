// Obsidian vault/file API shim (obsidian/files.js, obsidian/adapter.js),
// checked against the real index.html so the script order is the shipped one.
// Each case maps to a gap found in the 2026-12-18 top-25 plugin run:
// Dataview FROM "folder" (empty TFolder.children), identity checks on TFile,
// Excalidraw (getAbstractFileByPathInsensitive), adapter answers from a stale
// file list, and Iconize's raw { code: 'Io' } rejection.
const { test, expect } = require('@playwright/test');

// A fake disk behind the api.* wrappers the shim calls. `disk` maps a
// vault-relative path to 'dir' or file text. Missing parents fail the way
// the backend does (resolve_in_vault canonicalizes the parent: Io ENOENT).
const DISK_STUB = () => {
  window.__disk = new Map();
  window.__calls = [];
  const disk = window.__disk;
  const parentOf = p => (p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '');
  const missingParent = p => {
    const parent = parentOf(p);
    return parent && disk.get(parent) !== 'dir';
  };
  const ioMissing = () => Promise.reject({ code: 'Io', message: 'No such file or directory (os error 2)' });
  api.getFileStat = async rel => {
    if (!disk.has(rel)) {
      if (missingParent(rel)) return ioMissing();
      throw { code: 'NotFound', message: 'not found' };
    }
    const v = disk.get(rel);
    return { size: v === 'dir' ? 64 : v.length, mtime_ms: 5, ctime_ms: 4, is_dir: v === 'dir' };
  };
  api.readFile = async rel => {
    window.__calls.push(['readFile', rel]);
    if (!disk.has(rel)) {
      if (missingParent(rel)) return ioMissing();
      throw { code: 'NotFound', message: 'not found' };
    }
    return disk.get(rel);
  };
  api.writeFile = async (rel, text) => {
    window.__calls.push(['writeFile', rel]);
    if (!disk.has(rel)) throw { code: 'NotFound', message: 'not found' };
    disk.set(rel, text);
  };
  api.createNote = async (rel, text) => {
    window.__calls.push(['createNote', rel]);
    if (missingParent(rel)) return ioMissing();
    if (disk.has(rel)) throw { code: 'AlreadyExists', message: 'exists' };
    disk.set(rel, text);
    return { rel_path: rel };
  };
  api.createFolder = async rel => {
    window.__calls.push(['createFolder', rel]);
    if (missingParent(rel)) return ioMissing();
    if (disk.has(rel)) throw { code: 'AlreadyExists', message: 'exists' };
    disk.set(rel, 'dir');
    return { rel_path: rel };
  };
  api.renameEntry = async (from, to) => {
    for (const [k, v] of [...disk]) {
      if (k === from || k.startsWith(from + '/')) { disk.delete(k); disk.set(to + k.slice(from.length), v); }
    }
    return { old_rel: from, new_rel: to };
  };
  // Modes as fsio::delete_at: 'permanent-empty' refuses a file or a
  // non-empty folder; every mode refuses a path that names the root.
  api.deleteEntry = async (rel, mode = 'trash') => {
    window.__calls.push(['deleteEntry', rel, mode]);
    if (!rel) throw { code: 'InvalidPath', message: 'path names the vault root' };
    if (!disk.has(rel)) throw { code: 'NotFound', message: 'not found' };
    if (mode === 'permanent-empty') {
      if (disk.get(rel) !== 'dir') throw { code: 'InvalidPath', message: 'not a folder: ' + rel };
      if ([...disk.keys()].some(k => k.startsWith(rel + '/'))) {
        throw { code: 'Io', message: 'Directory not empty (os error 66)' };
      }
    }
    for (const k of [...disk.keys()]) if (k === rel || k.startsWith(rel + '/')) disk.delete(k);
  };
};

async function freshApp(page, list) {
  await page.goto('/index.html');
  await page.evaluate(DISK_STUB);
  await page.evaluate(l => {
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', l, '', '/vault');
    for (const p of l) window.__disk.set(p.replace(/\/$/, ''), p.endsWith('/') ? 'dir' : 'text');
  }, list);
}

const LIST = ['Projects/', 'Projects/Alpha.md', 'Projects/sub/', 'Projects/sub/Beta.md', 'Top.md'];

test('folders expose real children and every entry a parent (Dataview FROM "folder")', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(() => {
    const { TFile, TFolder } = window.__obsidianModule;
    const v = window.__pluginApp.vault;
    const projects = v.getAbstractFileByPath('Projects');
    const alpha = v.getAbstractFileByPath('Projects/Alpha.md');
    const beta = v.getAbstractFileByPath('Projects/sub/Beta.md');
    const root = v.getRoot();
    return {
      isFolder: projects instanceof TFolder,
      children: projects.children.map(c => c.path),
      childIsFile: projects.children[0] instanceof TFile,
      alphaParent: alpha.parent === projects,
      betaParentParent: beta.parent.parent === projects,
      projectsParentIsRoot: projects.parent === root && root.isRoot(),
      rootChildren: root.children.map(c => c.path),
      folderByPath: v.getFolderByPath('Projects/sub') === beta.parent,
      fileByPathRejectsFolder: v.getFileByPath('Projects') === null,
      folders: v.getAllFolders().map(f => f.path),
      markdown: v.getMarkdownFiles().map(f => f.path),
    };
  });
  expect(r).toEqual({
    isFolder: true,
    children: ['Projects/Alpha.md', 'Projects/sub'],
    childIsFile: true,
    alphaParent: true,
    betaParentParent: true,
    projectsParentIsRoot: true,
    rootChildren: ['Projects', 'Top.md'],
    folderByPath: true,
    fileByPathRejectsFolder: true,
    folders: ['Projects', 'Projects/sub'],
    markdown: ['Projects/Alpha.md', 'Projects/sub/Beta.md', 'Top.md'],
  });
});

test('one stable instance per path across lookups, reloads, renames and deletes', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const v = app.vault;
    const alpha = v.getAbstractFileByPath('Projects/Alpha.md');
    const out = {};
    out.sameCall = alpha === v.getAbstractFileByPath('Projects/Alpha.md');
    out.sameInList = v.getMarkdownFiles().includes(alpha) && v.getFiles().includes(alpha);
    out.metadataLookup = app.metadataCache.getFirstLinkpathDest('Alpha', '') === alpha;
    // Watcher reload: reloadVaultTree replaces the whole array.
    app._fileList = [...app._fileList, 'New.md'];
    out.sameAfterReload = alpha === v.getAbstractFileByPath('Projects/Alpha.md');
    out.newVisible = !!v.getAbstractFileByPath('New.md');
    // Rename keeps the object and moves its key.
    const renamed = [];
    v.on('rename', (f, old) => renamed.push([f, old]));
    await v.rename(v.getAbstractFileByPath('Projects/Alpha.md'), 'Projects/Gamma.md');
    out.renameSame = v.getAbstractFileByPath('Projects/Gamma.md') === alpha && alpha.basename === 'Gamma';
    out.oldGone = v.getAbstractFileByPath('Projects/Alpha.md') === null;
    out.renameEvent = renamed[0][0] === alpha && renamed[0][1] === 'Projects/Alpha.md';
    // Folder rename moves the children with it.
    const sub = v.getAbstractFileByPath('Projects/sub');
    const beta = v.getAbstractFileByPath('Projects/sub/Beta.md');
    await v.rename(sub, 'Archive');
    out.folderRename = v.getAbstractFileByPath('Archive') === sub
      && v.getAbstractFileByPath('Archive/Beta.md') === beta
      && beta.parent === sub && sub.parent === v.getRoot()
      && !v.getAbstractFileByPath('Projects').children.includes(sub);
    // Delete hands out the held instance, then forgets it.
    const deleted = [];
    v.on('delete', f => deleted.push(f));
    await v.delete(alpha, true);
    out.deleteEvent = deleted[0] === alpha;
    out.deletedGone = v.getAbstractFileByPath('Projects/Gamma.md') === null;
    out.removedFromParent = !v.getAbstractFileByPath('Projects').children.includes(alpha);
    // After one more rebuild nothing holds the deleted instance (no leak).
    app._fileList = [...app._fileList];
    v.getRoot();
    out.notRetained = typeof v._tree === 'function'
      && ![...v._tree().byPath.values(), ...v._recentlyRemoved.values()].includes(alpha);
    return out;
  });
  expect(r).toEqual({
    sameCall: true, sameInList: true, metadataLookup: true, sameAfterReload: true, newVisible: true,
    renameSame: true, oldGone: true, renameEvent: true, folderRename: true,
    deleteEvent: true, deletedGone: true, removedFromParent: true, notRetained: true,
  });
});

test('getAbstractFileByPathInsensitive (Excalidraw folder check)', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(() => {
    const v = window.__pluginApp.vault;
    return {
      file: v.getAbstractFileByPathInsensitive('projects/ALPHA.md') === v.getAbstractFileByPath('Projects/Alpha.md'),
      folder: v.getAbstractFileByPathInsensitive('PROJECTS/Sub') === v.getAbstractFileByPath('Projects/sub'),
      root: v.getAbstractFileByPathInsensitive('/') === v.getRoot(),
      missing: v.getAbstractFileByPathInsensitive('Excalidraw'),
    };
  });
  expect(r).toEqual({ file: true, folder: true, root: true, missing: null });
});

test('adapter answers from disk, not the cached file list', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const a = app.vault.adapter;
    const out = {};
    // Deleted outside the app: still in _fileList, gone from disk.
    window.__disk.delete('Top.md');
    out.existsAfterExternalDelete = await a.exists('Top.md');
    window.__calls.length = 0;
    await a.write('Top.md', 'again');
    out.writeRecreates = window.__calls.map(c => c[0]).join(',') === 'createNote' && window.__disk.get('Top.md') === 'again';
    // Created outside the app: on disk, not in the list yet.
    window.__disk.set('Fresh.md', 'x');
    window.__calls.length = 0;
    await a.write('Fresh.md', 'y');
    out.writeModifies = window.__calls.map(c => c[0]).join(',') === 'writeFile' && window.__disk.get('Fresh.md') === 'y';
    // Dot-paths (plugin data under configDir) never appear in the list.
    window.__disk.set('.jasper', 'dir');
    window.__disk.set('.jasper/plugins', 'dir');
    window.__disk.set('.jasper/plugins/p', 'dir');
    window.__disk.set('.jasper/plugins/p/cache.json', '{}');
    out.dotExists = await a.exists('.jasper/plugins/p/cache.json');
    out.dotStat = await a.stat('.jasper/plugins/p');
    const before = app._fileList.length;
    await a.write('.jasper/plugins/p/cache.json', '{"a":1}');
    await a.write('.jasper/plugins/p/new.json', '[]');
    out.dotWrites = window.__disk.get('.jasper/plugins/p/cache.json') === '{"a":1}'
      && window.__disk.get('.jasper/plugins/p/new.json') === '[]'
      && app._fileList.length === before;
    out.missingStat = await a.stat('nope.md');
    return out;
  });
  expect(r).toEqual({
    existsAfterExternalDelete: false,
    writeRecreates: true,
    writeModifies: true,
    dotExists: true,
    dotStat: { type: 'folder', ctime: 4, mtime: 5, size: 64 },
    dotWrites: true,
    missingStat: null,
  });
});

test('adapter.mkdir is recursive and errors are Node-shaped (Iconize onload)', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const a = window.__pluginApp.vault.adapter;
    const out = {};
    // Iconize: exists('.obsidian/icons/') then mkdir it, in a vault with no .obsidian.
    out.iconsExists = await a.exists('.obsidian/icons/');
    window.__calls.length = 0;
    await a.mkdir('.obsidian/icons/');
    out.created = window.__calls.filter(c => c[0] === 'createFolder').map(c => c[1]);
    await a.mkdir('.obsidian/icons'); // existing folder: no error
    out.listUntouched = !window.__pluginApp._fileList.some(p => p.startsWith('.obsidian'));
    // A nested visible path goes through the vault, so the tree sees each level.
    window.__calls.length = 0;
    await a.mkdir('zz-probe-a/b/c/');
    out.nested = window.__calls.filter(c => c[0] === 'createFolder').map(c => c[1]);
    out.nestedInTree = !!window.__pluginApp.vault.getFolderByPath('zz-probe-a/b/c');
    const err = await a.read('.obsidian/missing/x.svg').catch(e => e);
    out.err = { isError: err instanceof Error, code: err.code, msg: err.message };
    return out;
  });
  expect(r.iconsExists).toBe(false);
  expect(r.created).toEqual(['.obsidian', '.obsidian/icons']);
  expect(r.listUntouched).toBe(true);
  expect(r.nested).toEqual(['zz-probe-a', 'zz-probe-a/b', 'zz-probe-a/b/c']);
  expect(r.nestedInTree).toBe(true);
  expect(r.err.isError).toBe(true);
  expect(r.err.code).toBe('ENOENT');
  expect(r.err.msg).toBe("ENOENT: no such file or directory, open '/vault/.obsidian/missing/x.svg'");
});

// Obsidian's adapter deletes for real (Node unlink / rmdir); vault.delete
// keeps going to .trash. Containment and the .jasper refusal are Rust-side
// (fsio/write_delete_tests.rs).
test('adapter.remove and rmdir delete permanently, with Node-shaped refusals', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const v = app.vault;
    const a = v.adapter;
    const out = {};
    const deletes = () => window.__calls.filter(c => c[0] === 'deleteEntry').map(c => c.slice(1));
    const code = p => p.then(() => 'resolved', e => (e instanceof Error ? e.code : 'not an Error'));
    const events = [];
    v.on('delete', f => events.push(f));
    // A throw ends the run but keeps what was measured, so a red is a diff.
    try {

    const top = v.getAbstractFileByPath('Top.md');
    window.__calls.length = 0;
    await a.remove('Top.md');
    out.removeMode = deletes();
    out.removeGone = !window.__disk.has('Top.md') && !app._fileList.includes('Top.md')
      && v.getAbstractFileByPath('Top.md') === null;
    out.removeEvent = events.length === 1 && events[0] === top;

    window.__calls.length = 0;
    out.removeMissing = await code(a.remove('Top.md'));
    out.removeFolder = await code(a.remove('Projects'));
    out.rmdirFile = await code(a.rmdir('Projects/Alpha.md', false));
    out.rmdirRoot = await code(a.rmdir('/', true));
    out.rmdirMissing = await code(a.rmdir('Nope', true));
    out.noDeleteOnRefusal = deletes().length === 0;

    window.__calls.length = 0;
    out.rmdirNotEmpty = await code(a.rmdir('Projects', false));
    out.notEmptyKept = window.__disk.get('Projects/sub/Beta.md') === 'text'
      && v.getFolderByPath('Projects')?.children.length === 2;
    await a.mkdir('Empty');
    await a.rmdir('Empty', false);
    await a.rmdir('Projects', true);
    out.rmdirModes = deletes();
    out.rmdirGone = !window.__disk.has('Projects') && !window.__disk.has('Empty')
      && v.getAbstractFileByPath('Projects') === null && v.getAbstractFileByPath('Projects/sub/Beta.md') === null
      && !app._fileList.some(p => p.startsWith('Projects') || p.startsWith('Empty'));

    // A plugin's own data under configDir: deleted, never in the list or events.
    window.__disk.set('.jasper', 'dir');
    window.__disk.set('.jasper/plugins', 'dir');
    window.__disk.set('.jasper/plugins/p', 'dir');
    window.__disk.set('.jasper/plugins/p/cache.json', '{}');
    const before = app._fileList.length;
    const evBefore = events.length;
    window.__calls.length = 0;
    await a.remove('.jasper/plugins/p/cache.json');
    await a.rmdir('.jasper/plugins/p', false);
    out.dotModes = deletes();
    out.dotQuiet = !window.__disk.has('.jasper/plugins/p') && app._fileList.length === before
      && events.length === evBefore;
    } catch (e) { out.threw = (e && (e.code || e.message)) || String(e); }
    return out;
  });
  expect(r).toEqual({
    removeMode: [['Top.md', 'permanent']],
    removeGone: true,
    removeEvent: true,
    removeMissing: 'ENOENT',
    removeFolder: 'EISDIR',
    rmdirFile: 'ENOTDIR',
    rmdirRoot: 'EPERM',
    rmdirMissing: 'ENOENT',
    noDeleteOnRefusal: true,
    rmdirNotEmpty: 'ENOTEMPTY',
    notEmptyKept: true,
    rmdirModes: [['Projects', 'permanent-empty'], ['Empty', 'permanent-empty'], ['Projects', 'permanent']],
    rmdirGone: true,
    dotModes: [['.jasper/plugins/p/cache.json', 'permanent'], ['.jasper/plugins/p', 'permanent-empty']],
    dotQuiet: true,
  });
});
