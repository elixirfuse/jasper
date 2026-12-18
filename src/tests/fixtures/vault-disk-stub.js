// Shared fake disk for the vault adapter specs (vault-files-headless,
// vault-fs-list-headless). DISK_STUB runs in the page.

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
  // As fsio::list_dir_at: names one level down, a file is not a folder.
  api.listDir = async rel => {
    window.__calls.push(['listDir', rel]);
    if (rel && !disk.has(rel)) {
      if (missingParent(rel)) return ioMissing();
      throw { code: 'NotFound', message: 'not found' };
    }
    if (rel && disk.get(rel) !== 'dir') throw { code: 'InvalidPath', message: 'not a folder: ' + rel };
    const prefix = rel ? rel + '/' : '';
    const entries = [];
    for (const [k, v] of disk) {
      if (!k.startsWith(prefix)) continue;
      const rest = k.slice(prefix.length);
      if (!rest || rest.includes('/')) continue;
      entries.push({ name: rest, kind: v === 'dir' ? 'folder' : 'file', size: v === 'dir' ? 64 : v.length, mtime_ms: 5 });
    }
    entries.sort((x, y) => (x.name < y.name ? -1 : 1));
    return { entries, truncated: false };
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

module.exports = { DISK_STUB, freshApp };
