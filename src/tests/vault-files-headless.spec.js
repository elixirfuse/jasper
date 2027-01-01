// Obsidian vault/file API shim (obsidian/files.js, obsidian/adapter.js),
// checked against the real index.html so the script order is the shipped one.
// Each case maps to a gap found in the 2026-12-18 top-25 plugin run:
// Dataview FROM "folder" (empty TFolder.children), identity checks on TFile,
// Excalidraw (getAbstractFileByPathInsensitive), adapter answers from a stale
// file list, and Iconize's raw { code: 'Io' } rejection.
const { test, expect } = require('@playwright/test');

const { freshApp } = require('./fixtures/vault-disk-stub.js');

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

// Smart Connections appends its event log many times without awaiting: the
// live app reported EEXIST for each, and the lines were lost.
test('adapter changes to one path run in call order (append, write, mkdir)', async ({ page }) => {
  await freshApp(page, LIST);
  const r = await page.evaluate(async () => {
    const a = window.__pluginApp.vault.adapter;
    const settled = await Promise.allSettled([
      a.mkdir('.env/logs'), a.mkdir('.env/multi'), a.mkdir('.env/logs'),
    ]);
    const appends = await Promise.allSettled(['1', '2', '3', '4'].map(n => a.append('.env/logs/x.ajson', n)));
    const bad = await a.write('Projects', 'x').then(() => 'ok', e => e.code);
    await a.append('Top.md', '+a');
    return {
      failed: [...settled, ...appends].filter(x => x.status === 'rejected').map(x => String(x.reason)),
      text: window.__disk.get('.env/logs/x.ajson'), bad,
      top: window.__disk.get('Top.md').endsWith('+a'), queues: a._queues.size,
    };
  });
  expect(r).toEqual({ failed: [], text: '1234', bad: 'EISDIR', top: true, queues: 0 });
});

// Dataview, Tasks and Omnisearch key their index by TFile.path and read the
// cache right after 'rename'.
test('a rename moves cached metadata and links, for a file and for a folder', async ({ page }) => {
  await freshApp(page, [...LIST, 'Projects/subway.md']);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const v = app.vault;
    const mc = app.metadataCache;
    const dto = (link) => ({ headings: [{ heading: 'H', level: 1 }], links: link ? [{ link, original: `[[${link}]]` }] : [] });
    mc._loadSnapshot({
      files: { 'Top.md': dto('Alpha'), 'Projects/Alpha.md': dto('Beta'), 'Projects/sub/Beta.md': dto('Nope'), 'Projects/subway.md': dto() },
      fileStats: { 'Projects/Alpha.md': { ctime: 1, mtime: 2, size: 3 }, 'Projects/sub/Beta.md': { ctime: 4, mtime: 5, size: 6 } },
      resolvedLinks: { 'Top.md': { 'Projects/Alpha.md': 1 }, 'Projects/Alpha.md': { 'Projects/sub/Beta.md': 2 } },
      unresolvedLinks: { 'Projects/sub/Beta.md': { Nope: 1 } },
    });
    // The backend rewrote the links; its cache has the new text of Top.md.
    const asked = [];
    api.getFileCachedMetadata = async rel => {
      asked.push(rel);
      return rel === 'Top.md' ? { cache: dto('Gamma'), resolved: { 'Projects/Gamma.md': 1 }, unresolved: {} } : { cache: null };
    };
    const seen = [];
    v.on('rename', (f, old) => seen.push([f.path, old, !!mc.getFileCache(f), mc.getCache(old), f.stat.size]));
    const alpha = v.getAbstractFileByPath('Projects/Alpha.md');
    await v.rename(alpha, 'Projects/Gamma.md');
    v._noteRenamed('Projects/Alpha.md', 'Projects/Gamma.md'); // the event for the same rename
    await new Promise(res => setTimeout(res, 20));
    const afterFile = {
      asked: [...asked],
      top: mc.getCache('Top.md').links[0].link,
      backlinks: [...mc.getBacklinksForFile(alpha).data.keys()],
      resolved: JSON.parse(JSON.stringify(mc.resolvedLinks)),
      stat: mc._fileStats.has('Projects/Alpha.md') || !mc._fileStats.has('Projects/Gamma.md'),
    };
    await v.rename(v.getAbstractFileByPath('Projects/sub'), 'Archive');
    await new Promise(res => setTimeout(res, 20));
    return {
      afterFile, seen,
      beta: [!!mc.getCache('Archive/Beta.md'), mc.getCache('Projects/sub/Beta.md'), mc._fileStats.get('Archive/Beta.md')?.size],
      sibling: !!mc.getCache('Projects/subway.md'),
      resolved: JSON.parse(JSON.stringify(mc.resolvedLinks)),
      unresolved: JSON.parse(JSON.stringify(mc.unresolvedLinks)),
    };
  });
  expect(r.afterFile).toEqual({
    asked: ['Top.md'],
    top: 'Gamma',
    backlinks: ['Top.md'],
    resolved: { 'Top.md': { 'Projects/Gamma.md': 1 }, 'Projects/Gamma.md': { 'Projects/sub/Beta.md': 2 } },
    stat: false,
  });
  expect(r.seen).toEqual([
    ['Projects/Gamma.md', 'Projects/Alpha.md', true, null, 3],
    ['Archive', 'Projects/sub', false, null, 0],
  ]);
  expect(r.beta).toEqual([true, null, 6]);
  expect(r.sibling).toBe(true);
  expect(r.resolved['Projects/Gamma.md']).toEqual({ 'Archive/Beta.md': 2 });
  expect(r.unresolved).toEqual({ 'Archive/Beta.md': { Nope: 1 } });
});

test('deleting a folder drops the cached metadata of every note in it', async ({ page }) => {
  await freshApp(page, [...LIST, 'Projects/subway.md']);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const mc = app.metadataCache;
    const paths = ['Top.md', 'Projects/Alpha.md', 'Projects/sub/Beta.md', 'Projects/subway.md'];
    mc._loadSnapshot({
      files: Object.fromEntries(paths.map(p => [p, { headings: [] }])),
      resolvedLinks: { 'Top.md': { 'Projects/sub/Beta.md': 1, 'Projects/Alpha.md': 1 } },
    });
    const beta = app.vault.getAbstractFileByPath('Projects/sub/Beta.md');
    const dropped = [];
    mc.on('deleted', f => dropped.push(f === beta ? 'held Beta' : f.path));
    await app.vault.delete(app.vault.getAbstractFileByPath('Projects/sub'), true);
    return { left: mc.getCachedFiles().sort(), dropped, links: { ...mc.resolvedLinks['Top.md'] } };
  });
  expect(r).toEqual({
    left: ['Projects/Alpha.md', 'Projects/subway.md', 'Top.md'],
    dropped: ['held Beta'],
    links: { 'Projects/Alpha.md': 1 },
  });
});

// As link_path.rs: a target written from the note's folder is looked for there.
test('getFirstLinkpathDest follows ./ and ../ from the source note', async ({ page }) => {
  await freshApp(page, ['Note.md', 'A/', 'A/Index.md', 'A/Note.md', 'B/', 'B/Spec.md']);
  const r = await page.evaluate(() => {
    const mc = window.__pluginApp.metadataCache;
    const to = (link) => mc.getFirstLinkpathDest(link, 'A/Index.md')?.path ?? null;
    return ['./Note', '../Note', '../B/Spec#H|x', '../b/spec.md', './Spec', '../../Note'].map(to);
  });
  expect(r).toEqual(['A/Note.md', 'Note.md', 'B/Spec.md', 'B/Spec.md', null, null]);
});

// Cases and answers from link_resolver.rs, which the app's own links follow.
test('getFirstLinkpathDest finds partial paths, and forgets them on a rename', async ({ page }) => {
  await freshApp(page, ['Home.md', 'Projects/', 'Projects/Deep/', 'Projects/Deep/Spec.md', 'Archive/Old/Deep/Spec.md',
    'x/art/Plan.canvas', 'x/art/Plan.md', 'v/notes/release.notes.md', 'z/notes/Release.md', 'a/notes/Release.md']);
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    const mc = app.metadataCache;
    const to = (link, src = '') => mc.getFirstLinkpathDest(link, src)?.path ?? null;
    const out = {
      links: ['Deep/Spec', 'deep/spec.md', 'Deep/Spec#H|x', 'eep/Spec', 'Nope/Home', 'Projects/Deep/Spec', 'art/Plan', 'art/Plan.canvas',
        'notes/release.notes', 'notes/Release', 'Spec'].map(l => to(l)),
    };
    mc._indexLocal('Home.md', 'See [[Deep/Spec]] and [[eep/Spec]]');
    out.resolved = { ...mc.resolvedLinks['Home.md'] };
    out.unresolved = { ...mc.unresolvedLinks['Home.md'] };
    await app.vault.rename(app.vault.getAbstractFileByPath('Projects/Deep'), 'Projects/Flat');
    out.renamed = [to('Deep/Spec'), to('Flat/Spec')];
    app._fileList.push('New/Page.md');
    out.added = to('New/Page');
    return out;
  });
  expect(r).toEqual({
    links: ['Projects/Deep/Spec.md', 'Projects/Deep/Spec.md', 'Projects/Deep/Spec.md', null, null, 'Projects/Deep/Spec.md',
      'x/art/Plan.md', 'x/art/Plan.canvas', 'v/notes/release.notes.md', 'a/notes/Release.md', 'Projects/Deep/Spec.md'],
    resolved: { 'Projects/Deep/Spec.md': 1 },
    unresolved: { 'eep/Spec': 1 },
    renamed: ['Archive/Old/Deep/Spec.md', 'Projects/Flat/Spec.md'],
    added: 'New/Page.md',
  });
});

// The backend's read_file refuses bytes that are not UTF-8.
const BINARY_DISK = () => {
  const disk = window.__disk;
  const asBytes = v => (typeof v === 'string' ? new TextEncoder().encode(v) : v);
  api.readFile = async rel => {
    if (!disk.has(rel)) throw { code: 'NotFound', message: 'not found' };
    const v = disk.get(rel);
    return typeof v === 'string' ? v : new TextDecoder('utf-8', { fatal: true }).decode(v);
  };
  api.readFileBinary = async rel => {
    if (!disk.has(rel)) throw { code: 'NotFound', message: 'not found' };
    return asBytes(disk.get(rel)).slice();
  };
  // As fsio::create_attachment_at and write_file_binary_at.
  api.createAttachment = async (rel, bytes) => {
    if (rel.split('/').some(c => c.startsWith('.'))) throw { code: 'InvalidPath', message: 'hidden folder' };
    disk.set(rel, bytes);
    return { rel_path: rel };
  };
  api.writeFileBinary = async (rel, bytes) => {
    if (!disk.has(rel)) throw { code: 'NotFound', message: 'not found' };
    disk.set(rel, bytes);
  };
  window.__png = new Uint8Array([0x89, 0x50, 0xff, 0x00, 0xfe]);
  disk.set('Projects/pic.png', window.__png);
};

test('copy works on images and folders, and never replaces through vault.copy', async ({ page }) => {
  await freshApp(page, [...LIST, 'Projects/pic.png']);
  await page.evaluate(BINARY_DISK);
  const r = await page.evaluate(async () => {
    const v = window.__pluginApp.vault;
    const disk = window.__disk;
    const at = p => (disk.get(p) instanceof Uint8Array ? [...disk.get(p)] : disk.get(p));
    const code = p => p.then(f => f?.path || 'ok', e => String(e.message || e.code || e));
    const pic = v.getAbstractFileByPath('Projects/pic.png');
    const out = {};
    out.vault = [await code(v.copy(pic, 'copy.png')), at('copy.png')];
    out.adapter = [await code(v.adapter.copy('Projects/pic.png', 'two.png')), at('two.png')];
    out.note = [await code(v.copy(v.getAbstractFileByPath('Top.md'), 'Top 2.md')), at('Top 2.md'), !!v.getFileByPath('Top 2.md')];
    out.existing = [await code(v.copy(pic, 'Top.md')), at('Top.md')];
    out.folder = [await code(v.copy(v.getAbstractFileByPath('Projects'), 'Again')), at('Again/pic.png'), at('Again/sub/Beta.md')];
    out.inside = await code(v.copy(v.getAbstractFileByPath('Projects'), 'Projects/sub/Again'));
    // Node's copyFile replaces the target.
    await v.adapter.copy('Top.md', 'Projects/Alpha.md');
    out.over = at('Projects/Alpha.md');
    return out;
  });
  const png = [0x89, 0x50, 0xff, 0x00, 0xfe];
  expect(r).toEqual({
    vault: ['copy.png', png],
    adapter: ['ok', png],
    note: ['Top 2.md', 'text', true],
    existing: ['File already exists: Top.md', 'text'],
    folder: ['Again', png, 'text'],
    inside: 'Cannot copy a folder into itself.',
    over: 'text',
  });
});

test('writeBinary makes a new file in a hidden folder (Smart Connections vectors)', async ({ page }) => {
  await freshApp(page, LIST);
  await page.evaluate(BINARY_DISK);
  const r = await page.evaluate(async () => {
    const a = window.__pluginApp.vault.adapter;
    const at = p => (window.__disk.has(p) ? [...window.__disk.get(p)] : null);
    await a.mkdir('.env');
    await a.writeBinary('.env/v', new Uint8Array([1, 0, 255]).buffer);
    const made = at('.env/v');
    await a.writeBinary('.env/v', new Uint8Array([9]).buffer);
    const out = { made, replaced: at('.env/v'), size: (await a.stat('.env/v')).size };
    out.noFolder = await a.writeBinary('.nope/v', new Uint8Array([1]).buffer).catch(e => e.code);
    // A write that fails leaves no empty file, and never removes an old one.
    api.writeFileBinary = async () => { throw { code: 'Io', message: 'disk full' }; };
    const fails = p => a.writeBinary(p, new Uint8Array([1]).buffer).then(() => false, () => true);
    out.failed = [await fails('.env/new'), await fails('.env/v')];
    out.left = [at('.env/new'), at('.env/v')];
    return out;
  });
  expect(r).toEqual({
    made: [1, 0, 255], replaced: [9], size: 1, noFolder: 'ENOENT',
    failed: [true, true], left: [null, [9]],
  });
});

test('adapter.process, appendBinary, trashLocal and trashSystem', async ({ page }) => {
  await freshApp(page, [...LIST, 'Projects/pic.png']);
  await page.evaluate(BINARY_DISK);
  const r = await page.evaluate(async () => {
    const v = window.__pluginApp.vault;
    const a = v.adapter;
    const code = p => p.then(x => x, e => e.code);
    const deleted = [];
    v.on('delete', f => deleted.push(f.path));
    await a.mkdir('.env');
    await a.write('.env/n.txt', '0');
    const results = await Promise.all([1, 2, 3].map(n => a.process('.env/n.txt', t => t + n)));
    const visible = await a.process('Top.md', t => t + '!');
    await a.appendBinary('Projects/pic.png', new Uint8Array([7]).buffer);
    window.__calls.length = 0;
    const out = {
      results, visible, top: window.__disk.get('Top.md'), pic: [...window.__disk.get('Projects/pic.png')],
      missing: await code(a.process('Nope.md', t => t)),
      local: await a.trashLocal('Top.md'),
      system: await a.trashSystem('Projects/sub'),
      gone: await a.trashSystem('Top.md'),
      goneLocal: await code(a.trashLocal('Top.md')),
    };
    out.calls = window.__calls.filter(c => c[0] === 'deleteEntry').map(c => c.slice(1));
    out.deleted = deleted;
    return out;
  });
  expect(r).toEqual({
    results: ['01', '012', '0123'], visible: 'text!', top: 'text!', pic: [0x89, 0x50, 0xff, 0x00, 0xfe, 7],
    missing: 'ENOENT', local: undefined, system: true, gone: false, goneLocal: 'ENOENT',
    calls: [['Top.md', 'trash'], ['Projects/sub', 'system']],
    deleted: ['Top.md', 'Projects/sub'],
  });
});

test('adapter.getFilePath and vault.getResourcePath are URLs a browser can load', async ({ page }) => {
  await freshApp(page, []);
  const r = await page.evaluate(() => {
    const app = window.__pluginApp;
    const { TFile } = window.__obsidianModule;
    const a = app.vault.adapter;
    const file = new TFile(app.vault, 'My #1/50% a?.png');
    app._resourceToken = 'jasper-vault://tok/';
    const out = {
      res: app.vault.getResourcePath(file),
      adapterRes: a.getResourcePath('My #1/50% a?.png'),
      posix: a.getFilePath('My #1/a b.png'),
      tfile: a.getFilePath(file),
    };
    app._vaultRoot = 'C:\\Notes dir';
    out.windows = a.getFilePath('a b.png');
    app._vaultRoot = '\\\\srv\\share';
    out.unc = a.getFilePath('a.png');
    return out;
  });
  expect(r).toEqual({
    res: 'jasper-vault://tok/My%20%231/50%25%20a%3F.png',
    adapterRes: 'jasper-vault://tok/My%20%231/50%25%20a%3F.png',
    posix: 'file:///vault/My%20%231/a%20b.png',
    tfile: 'file:///vault/My%20%231/50%25%20a%3F.png',
    windows: 'file:///C:/Notes%20dir/a%20b.png',
    unc: 'file://srv/share/a.png',
  });
});
