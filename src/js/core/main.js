/* ═══════════════════════════════════════════════════════
   JASPER UI — main.js
   Entry point. Wires the initial render once the DOM is ready.
   Loaded last so every function above is already defined.
   ═══════════════════════════════════════════════════════ */

'use strict';



// ── Floating-window boot detection (EH-0002) ─────────────
// A window spawned by commands/window.rs::open_floating_leaf carries a
// "floating-<n>" label instead of the main window's default label. Detect it
// and take a much smaller boot path: mount the single handed-off leaf
// standalone (no file tree, no sidebars, no vault auto-open — the vault is
// already open in the shared backend process the main window started).
// Returns true if this window took the floating path (caller should skip the
// normal main-window boot sequence entirely); false to fall through — e.g.
// outside the Tauri runtime (headless/dev-browser boot), or the main window.
async function _bootFloatingWindow() {
  const winApi = window.__TAURI__ && window.__TAURI__.window;
  if (!winApi || typeof winApi.getCurrentWindow !== 'function') return false;
  const label = winApi.getCurrentWindow().label;
  if (!label || !label.startsWith('floating-')) return false;

  state.isFloatingWindow = true;
  state.sharesVault = true;
  document.body.classList.add('is-popout-window');

  // Hotkeys still need seeding for in-pane commands (save, toggle-bold, ...).
  await initHotkeys();

  let subtree = null;
  try {
    subtree = await api.takeFloatingSubtree(label);
  } catch (err) {
    console.warn('[floating] takeFloatingSubtree failed:', err);
  }
  const leaf = subtree && typeof subtree === 'object' ? _deserializeNode(subtree) : null;
  // A missing/corrupt subtree (backend restarted, double-boot, ...) falls
  // back to a single fresh empty leaf rather than a blank/broken window.
  state.workspace = leaf
    ? { root: leaf, activeLeafId: leaf.id, leftSidebar: { collapsed: true }, rightSidebar: { collapsed: true }, floatingWindows: [] }
    : createEmptyWorkspace();

  // Apply the vault's appearance + hotkey overrides directly — deliberately
  // NOT _loadAndApplyVaultConfig(), which also calls loadWorkspace() and would
  // overwrite state.workspace above with the vault's full multi-pane layout.
  try {
    const cfg = await api.getVaultConfig();
    state.vaultConfig = cfg;
    applySettingsToDom(cfg);
  } catch (err) {
    console.warn('[floating] getVaultConfig failed:', err);
  }
  await loadHotkeys();
  try {
    state.corePluginStates = await api.getCorePlugins();
  } catch (err) {
    console.warn('[floating] getCorePlugins failed:', err);
  }

  try {
    const s = await api.getSettings();
    state.settings = s;
    state.settingsLoaded = true;
  } catch (err) {
    console.warn('[floating] getSettings failed, using defaults:', err);
  }
  // Apply the global theme + color scheme now that state.settings is loaded.
  if (typeof applyTheme === 'function') applyTheme();
  if (typeof applyColorScheme === 'function') applyColorScheme();
  await I18n.ensureLocale((state.settings && state.settings.locale) || 'auto');

  setLeftPanel(false, { silent: true });
  setRightPanel(false, { silent: true });
  renderWorkspaceTree();
  bindEvents();
  updateWordCount();
  translateDOMTree(document.body);

  // Config/hotkey hot-reload keeps this window's appearance in sync with the
  // main window. The full vault-tree and workspace watchers are deliberately
  // not registered here: there's no file tree to refresh (open tabs follow
  // changes through the tab-only listener), and the workspace watcher would overwrite this window's single-leaf state.workspace with
  // the vault's full layout the next time the main window saves it.
  registerConfigWatcherListener();
  registerHotkeysWatcherListener();
  registerThemesWatcherListener();
  registerTabOnlyWatcherListener();
  registerOwnWriteListeners();
  if (typeof registerSnippetsWatcherListener === 'function') registerSnippetsWatcherListener();
  if (typeof registerPluginDataWatcherListener === 'function') registerPluginDataWatcherListener();
  if (typeof registerSettingsChangedListener === 'function') registerSettingsChangedListener();
  registerCloseFlush();

  // Not shown anywhere: links to a name that two files share need the full path.
  try {
    VAULT = (await api.readVaultTree()).map(n => toVaultNode(n, null));
  } catch (err) {
    console.warn('[floating] readVaultTree failed:', err);
  }
  if (typeof syncVaultWatchState === 'function') syncVaultWatchState();

  return true;
}

// Tag <body> with the OS so macOS-only chrome (the overlay-titlebar traffic
// light inset) can be gated in CSS. No tauri-plugin-os dependency — the
// webview's navigator is enough for a coarse platform check.
function _detectPlatform() {
  const isMac = /Mac|iPhone|iPad/.test(navigator.platform || '')
    || /Macintosh/.test(navigator.userAgent || '');
  if (isMac) document.body.classList.add('platform-mac');
  // Obsidian's own body classes, which community themes and plugin CSS branch
  // on: one of mod-macos / mod-windows / mod-linux, and is-focused while the
  // window has focus.
  const isWin = /Win/.test(navigator.platform || '') || /Windows/.test(navigator.userAgent || '');
  document.body.classList.add(isMac ? 'mod-macos' : isWin ? 'mod-windows' : 'mod-linux');
  const syncFocus = () => document.body.classList.toggle('is-focused', document.hasFocus());
  window.addEventListener('focus', syncFocus);
  window.addEventListener('blur', syncFocus);
  syncFocus();
}

document.addEventListener('DOMContentLoaded', async () => {
  _detectPlatform();
  // The Vim setting (EH-0010), before anything mounts an editor: opening the
  // vault below restores its notes, and a pop-out returns right here.
  try {
    if (localStorage.getItem('jasper.vim') === '1') state.vimMode = true;
  } catch (_) { /* localStorage may be unavailable in some contexts */ }
  if (await _bootFloatingWindow()) return;

  // Overlay titlebar inset (tauri.conf.json sets titleBarStyle:Overlay).
  // Floating windows return above and keep a native titlebar.
  document.body.classList.add('titlebar-overlay');

  // ── Seed the hotkey registry (EH-0016) ─────────────────
  // Initialise state.hotkeys from DEFAULT_HOTKEYS before any keydown fires
  // (and before the auto-open below), so global bindings work even on the
  // no-vault screen. This MUST run before _loadAndApplyVaultConfig() (called
  // from the auto-open path just below), not after: loadHotkeys() ->
  // mergeHotkeys() correctly merges a vault's persisted overrides on top of
  // these defaults, but initHotkeys() unconditionally re-seeds every default
  // command — calling it afterwards would silently clobber the merge back to
  // factory defaults on every single-vault auto-open.
  await initHotkeys();

  // ── Fast workspace-first startup (startup.js) ──────────
  // Subscribe to background-index events BEFORE the first open_vault, and
  // pre-fetch global settings so the snapshot pre-paint below is themed and
  // translated. The settings block further down re-fetches after open (cheap,
  // in-memory), so post-open behavior is unchanged.
  if (typeof registerIndexStatusListener === 'function') registerIndexStatusListener();
  try {
    state.settings = await api.getSettings();
    state.settingsLoaded = true;
    if (typeof applyTheme === 'function') applyTheme();
    if (typeof applyColorScheme === 'function') applyColorScheme();
    await I18n.ensureLocale((state.settings && state.settings.locale) || 'auto');
  } catch (_) { /* outside Tauri: the later block logs and falls back */ }

  let noVaultMode = false;
  try {
    if (typeof api.getStartupFlags === 'function') {
      const flags = await api.getStartupFlags();
      noVaultMode = !!(flags && flags.no_vault_mode);
    }
  } catch (_) { /* outside Tauri */ }

  // ── Cold-start reopen (one vault per window) ──
  // The backend hands each window the vault it should open: on a cold start
  // "main" gets the most recently used `open: true` vault and every other one
  // gets its own `vault-*` window; "Open in new window" uses the same handoff.
  // Without a handoff, pickBootVault (boot_select.js) is the fallback for
  // "main" (e.g. the sole registered vault); a spawned `vault-*` window never
  // guesses. Errors here are non-fatal: we fall through to the readVaultTree
  // path, which shows the "Open vault" placeholder when no vault is open.
  if (!noVaultMode) {
    try {
      const vaults = await api.listVaults();
      let bootId = null;
      try {
        if (typeof api.takeWindowBootVault === 'function') bootId = await api.takeWindowBootVault();
      } catch (_) { /* outside Tauri */ }
      const winApi = window.__TAURI__ && window.__TAURI__.window;
      const label = winApi && typeof winApi.getCurrentWindow === 'function' ? winApi.getCurrentWindow().label : '';
      const target = bootId
        ? ((vaults || []).find(v => v && v.id === bootId) || null)
        // The page was reloaded (restricted mode): the session still has a vault.
        : (vaults || []).find(v => v && v.here)
          || (label && label.startsWith('vault-') ? null : pickBootVault(vaults));
      if (target && typeof bootOpenVault === 'function') {
        // Snapshot pre-paint -> open_vault -> real tree + config + workspace.
        // The metadata index keeps building in the background (status bar).
        await bootOpenVault(target);
        await _bootPlugins(target.path);
      } else if (target) {
        const nodes = await api.openVault(target.id);
        state.activeVaultId = target.id;
        state.activeVaultPath = target.path;
        state.vaultOpen = true;
        if (typeof updateVaultNameLabel === 'function') updateVaultNameLabel(target.path);
        VAULT = nodes.map(n => toVaultNode(n, null));
        // Load the per-vault config (EH-0015 §2) and apply appearance immediately
        // so the first paint of an auto-opened vault uses its accent/font.
        await _loadAndApplyVaultConfig();
        // Load enabled plugins after the vault is fully open and config is loaded.
        await _bootPlugins(target.path);
      }
    } catch (err) {
      // NoVault/NotFound/NotFound are benign on first launch; log others quietly.
      if (err && err.code !== 'NoVault' && err.code !== 'NotFound') {
        console.warn('[startup] auto-open registered vault failed:', err);
      }
    }
  }

  // Load the real vault tree from the backend before rendering (only if the
  // auto-open above didn't already populate VAULT / open a vault).
  // api.readVaultTree() returns Vec<FileNode> with shape { kind, name, rel_path, depth }.
  // We normalise to the frontend VAULT shape ({ type, name, rel_path, depth, open }).
  // On NoVault the catch block leaves VAULT empty; renderFileTree() shows the placeholder.
  if (!noVaultMode && !state.vaultOpen) {
    try {
      const nodes = await api.readVaultTree();
      state.vaultOpen = true;
      VAULT = nodes.map(n => ({
        type:     n.kind,          // 'file' | 'folder' (Rust field is `kind`)
        name:     n.name,
        rel_path: n.rel_path,
        depth:    n.depth,
        open:     n.kind === 'folder' ? false : undefined,
      }));
    } catch (err) {
      // NoVault is expected on first launch; other errors are surfaced as a toast.
      if (err.code !== 'NoVault') {
        console.error('readVaultTree failed:', err);
      }
      // VAULT stays [] — renderFileTree will show the "Open vault" placeholder.
    }
  }

  // ── Load and apply persisted settings (EH-0009) ────────
  // Global settings (vault_path, insider, …). Appearance now lives per-vault
  // (EH-0015 §2): if a vault was auto-opened above, state.vaultConfig was
  // already applied; otherwise the no-vault state keeps the stylesheet defaults.
  try {
    const s = await api.getSettings();
    state.settings = s;
    state.settingsLoaded = true;
    if (typeof syncPeriodicWeekStart === 'function') syncPeriodicWeekStart();
  } catch (err) {
    // Outside Tauri runtime (Playwright headless, dev browser) or first-run:
    // leave the stylesheet defaults in place.
    console.warn('[settings] getSettings failed, using defaults:', err);
  }

  // Apply the global theme (data-theme) + color scheme (.theme-dark/.theme-light)
  // now that state.settings is loaded, so the app reflects the saved choice
  // before the settings panel is ever opened.
  if (typeof applyTheme === 'function') applyTheme();
  if (typeof applyColorScheme === 'function') applyColorScheme();

  // Initialize Localization State immediately following settings lookup
  await I18n.ensureLocale((state.settings && state.settings.locale) || 'auto');

  // Build the workspace split-tree DOM (EH-0013) before renderTabs()/
  // bindEvents() look up #tab-bar — those elements now live inside the
  // per-leaf template this clones, not statically in index.html.
  renderWorkspaceTree();
  renderFileTree();
  renderTabs();
  bindEvents();
  updateWordCount();

  // Compile Language Layer across initial Static Strings
  translateDOMTree(document.body);

  // No vault open on boot (unless launched with --no-vault): surface the vault
  // manager as the primary UI (non-dismissable — with a "Browse without a vault"
  // bypass). The empty-state placeholder still renders behind it as fallback.
  if (!state.vaultOpen && !noVaultMode && typeof openVaultManager === 'function') {
    openVaultManager({ dismissable: false });
  }

  // ── Warm the resource-prefix cache (§3 frontend URL translation) ────
  // Pre-fetch the jasper-vault:// session token so the first reading-view
  // render doesn't pay a round-trip when rewriting media embed srcs. Failure
  // is non-fatal: api.getResourceUrl() returns the vault-relative path
  // unchanged when no prefix is cached, so embeds degrade to a broken-image
  // icon rather than crashing — and a later getResourcePrefix() call can
  // still populate the cache. Outside the Tauri runtime this just throws and
  // is swallowed, matching how getSettings above degrades.
  try {
    await api.getResourcePrefix();
  } catch (err) {
    if (err && err.code !== 'NoVault') {
      console.warn('[startup] getResourcePrefix warm-up failed:', err);
    }
  }

  renderSettingsPanel(state.activeSettingsTab);

  // Register the filesystem-watcher event listeners after initial render.
  registerWatcherListener();
  registerOwnWriteListeners();
  registerConfigWatcherListener();
  registerHotkeysWatcherListener();
  registerWorkspaceWatcherListener();
  registerThemesWatcherListener();
  if (typeof registerSnippetsWatcherListener === 'function') registerSnippetsWatcherListener();
  if (typeof registerPluginDataWatcherListener === 'function') registerPluginDataWatcherListener();
  if (typeof registerSettingsChangedListener === 'function') registerSettingsChangedListener();
  registerCliListener();
  // Guarded: headless fixtures that load main.js don't all load external_open.js.
  if (typeof registerExternalOpenListener === 'function') registerExternalOpenListener();
  if (typeof syncCorePluginUi === 'function') syncCorePluginUi();
  else if (typeof syncPublishPluginUi === 'function') syncPublishPluginUi();
  if (typeof registerPopoutListeners === 'function') registerPopoutListeners();
  if (typeof registerRestartListeners === 'function') registerRestartListeners();
  registerCloseFlush();
  // A launch that names a file or a link opens that, not a plugin's home note.
  if (!(await _replayPendingCliEvents())) _runPluginOpeningBehavior();
  if (typeof maybeAutoCheckForUpdate === 'function') maybeAutoCheckForUpdate();
});

// ── Plugin boot / shutdown (TODO.md §11) ──────────────────────────────────

// Load every plugin enabled in core + community enable-state. Called after
// vault open + config load. Safe to call multiple times (idempotent per
// plugin). Outside the Tauri runtime this is a no-op.
// Build the plugin App's file list from VAULT. Folders MUST carry a trailing
// '/' — the obsidian.js shim (getRoot/getAllFiles/getFolderByPath) uses that
// suffix as its folder marker, and rel_path never carries one, so a bare
// VAULT.map(n => n.rel_path) makes every folder look like a file. Shared by
// _bootPlugins (boot) and reloadVaultTree (watcher re-sync).
function _vaultPluginFileList() {
  return VAULT.map(n => (n.type === 'folder' ? n.rel_path + '/' : n.rel_path));
}

// Without `vaultPathHint` (a plugin was switched on or off, an aborted vault
// switch) the plugins get the open vault's path from state.activeVaultPath.
// Never settings.vault_path: that is a migrated profile's old vault.
async function _bootPlugins(vaultPathHint) {
  if (typeof window._loadPlugins !== 'function') return; // loader not loaded

  // Create the App singleton for plugin use.
  if (!window.__pluginApp) {
    window.__pluginApp = new window.__obsidianModule.App();
  }
  const app = window.__pluginApp;
  // Set again below only if a plugin loads; _onIndexReady (startup.js) reads it.
  app._metadataSnapshotWanted = false;

  // Sync App state from Jasper's current context.
  const vaultRoot = vaultPathHint || state.activeVaultPath || '';
  const vaultName = vaultRoot.split(/[\\/]/).filter(Boolean).pop() || '';
  const fileList = _vaultPluginFileList();
  try {
    const prefix = await api.getResourcePrefix();
    app._syncFromJasper(vaultName, fileList, prefix || '', vaultRoot);
  } catch (_) {
    app._syncFromJasper(vaultName, fileList, '', vaultRoot);
  }

  // Read core + community enable-state and collect enabled plugin dirs.
  let coreStates = {};
  let communityIds = [];
  let installedPlugins = [];
  try {
    [coreStates, communityIds, installedPlugins] = await Promise.all([
      api.getCorePlugins(),
      api.getCommunityPlugins(),
      api.listPlugins(),
    ]);
    app._syncPluginManifests?.(installedPlugins);
    // Sidebar views gate on core-plugin enable state (sidebar_views.js).
    state.corePluginStates = coreStates;
    if (typeof mountSidebarViews === 'function') mountSidebarViews();
    if (typeof syncCorePluginUi === 'function') syncCorePluginUi();
    else {
      if (typeof syncPublishPluginUi === 'function') syncPublishPluginUi();
      if (typeof syncSlashCommandsUi === 'function') syncSlashCommandsUi();
    }
  } catch (err) {
    console.warn('[plugins] failed to read enable-state, skipping plugin load:', err);
    return;
  }

  // Build the list of enabled plugin dirs from the manifest scan, applying
  // the consent gate. Core plugins are native features (never loaded from the
  // vault). Community plugins (user-installed, synced) require per-device trust recorded in the global
  // jasper.json (api.isPluginTrusted, keyed by vault id) before their main.js
  // is evaluated — a synced .jasper/community-plugins.json enable-state alone
  // must NOT trigger code execution. Untrusted community plugins are skipped
  // with a notice so the user knows to review them in Settings.
  // Consent gate lives in the pure _selectEnabledPlugins (plugin_loader.js) so
  // the RCE-relevant partition is headless-testable. isTrusted resolves false
  // outside Tauri so a non-Tauri context never loads community plugins.
  const { enabledDirs, untrustedIds } = await window._selectEnabledPlugins(
    installedPlugins,
    coreStates,
    communityIds,
    state.activeVaultId,
    (vid, id) => (window.__TAURI__ ? api.isPluginTrusted(vid, id) : Promise.resolve(false)),
  );

  if (untrustedIds.length > 0) {
    // Split "never trusted" from "trusted, but main.js changed since" (e.g. a
    // sync pulled an update): the latter needs a re-review, not a first trust.
    let changedIds = [];
    if (window.__TAURI__ && state.activeVaultId && typeof api.pluginTrustStatus === 'function') {
      const statuses = await Promise.all(untrustedIds.map(id =>
        api.pluginTrustStatus(state.activeVaultId, id).catch(() => 'untrusted')));
      changedIds = untrustedIds.filter((_, i) => statuses[i] === 'changed');
    }
    const neverTrusted = untrustedIds.length - changedIds.length;
    const msgs = [];
    if (neverTrusted > 0) msgs.push(I18n.t('notice.untrusted_plugins_skipped', { count: neverTrusted }));
    if (changedIds.length > 0) msgs.push(I18n.t('notice.changed_plugins_skipped', { names: changedIds.join(', ') }));
    for (const msg of msgs) {
      if (typeof showToast === 'function') showToast(msg);
      else console.warn('[plugins]', msg, untrustedIds);
    }
  }

  if (enabledDirs.length === 0) return;

  // Ensure moment and js-yaml are loaded before snapshot parse (CORE_SCHEMA)
  // and plugin onload() evaluation.
  if (typeof window._ensurePluginVendorBundles === 'function') {
    await window._ensurePluginVendorBundles();
  }

  // Pre-load the synchronous JS MetadataCache mirror before plugins run onload().
  // Only when a plugin will load: the snapshot read waits behind the index
  // build's write lock, and the rest of boot (sidebar views, settings,
  // hotkeys) used to wait on it even in a vault with no plugins.
  app._metadataSnapshotWanted = true;
  app._loadAssignedTypes?.();
  if (window.__TAURI__ && app.metadataCache && typeof api.getVaultMetadataSnapshot === 'function') {
    try {
      const snap = await api.getVaultMetadataSnapshot();
      app.metadataCache._loadSnapshot(snap);
    } catch (err) {
      console.warn('[plugins] getVaultMetadataSnapshot failed:', err);
    }
  }

  try {
    await window._loadPlugins(enabledDirs, app);
    window._emitWorkspaceActiveChange?.(true);
  } catch (err) {
    console.error('[plugins] _bootPlugins failed:', err);
  }
}

// Once per vault opened in this window, after its tabs are restored. Never from
// _bootPlugins: that also runs when a plugin is switched on or off, and
// Homepage closes every open tab here.
function _runPluginOpeningBehavior() {
  const app = window.__pluginApp;
  if (!state.vaultOpen || typeof app?.runOpeningBehavior !== 'function') return;
  Promise.resolve().then(() => app.runOpeningBehavior(''))
    .catch(err => console.error('[plugins] runOpeningBehavior failed:', err));
}

// Unload all loaded plugins. Called on vault close or when the user
// changes enable-state. Idempotent.
async function _shutdownPlugins() {
  if (typeof window._unloadAllPlugins !== 'function') return;
  const app = window.__pluginApp;
  if (!app) return;
  // Read by workspace_bridge.js _detachPluginLeaf: a detachLeavesOfType in
  // onunload must not close tabs the reload (or the next launch) restores.
  window._pluginsShuttingDown = true;
  try {
    await window._unloadAllPlugins(app);
  } catch (err) {
    console.error('[plugins] _shutdownPlugins failed:', err);
  } finally {
    window._pluginsShuttingDown = false;
  }
}
