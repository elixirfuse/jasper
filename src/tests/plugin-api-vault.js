// A vault of three notes and a folder, one pane, and a plugin app, in the real
// index.html. Shared by the plugin-top25-*.spec.js files.
exports.openVault = async function openVault(page, extra = {}) {
  await page.goto('/index.html');
  await page.evaluate(async (extraFiles) => {
    window._installObsidianDomHelpers(); // a real plugin load installs them,
    await window._ensurePluginVendorBundles(); // and loads moment and js-yaml
    window.__disk = { 'A.md': 'text a', 'B.md': 'text b', 'Home.md': 'home', 'Dir/C.md': 'text c', ...extraFiles };
    window.__writes = [];
    api.readFile = async (p) => {
      if (!(p in window.__disk)) throw new Error(`no ${p}`);
      return window.__disk[p];
    };
    api.writeFile = async (p, text) => { window.__writes.push([p, text]); window.__disk[p] = text; };
    api.createNote = async (p, text) => { window.__disk[p] = text; return { rel_path: p }; };
    state.vaultOpen = true;
    VAULT = [
      { type: 'folder', name: 'Dir', rel_path: 'Dir', depth: 0, open: false },
      ...Object.keys(window.__disk).map(p => ({ type: 'file', name: p.split('/').pop(), rel_path: p, depth: p.split('/').length - 1 })),
    ];
    renderFileTree();
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', _vaultPluginFileList(), '', '/v');
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    window.__tabs = () => _allTabs().map(t => t.path || t.type);
    window.__wait = ms => new Promise(r => setTimeout(r, ms));
    // Until fn() is truthy, or 3 s: then its last value.
    window.__until = async (fn) => {
      for (let i = 0; i < 150; i++) { if (fn()) break; await window.__wait(20); }
      return fn();
    };
  }, extra);
};
