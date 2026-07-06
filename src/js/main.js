/* ═══════════════════════════════════════════════════════
   JASPER UI — main.js
   Entry point. Wires the initial render once the DOM is ready.
   Loaded last so every function above is already defined.
   ═══════════════════════════════════════════════════════ */

'use strict';



document.addEventListener('DOMContentLoaded', async () => {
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

  // ── Auto-open a registered vault if exactly one exists (EH-0009) ──
  // On startup the backend reconciles and prunes jasper.json. If a single vault
  // is registered we open it directly (basic convenience; multi-vault UI is a
  // later card). Errors here are non-fatal — we fall through to the readVaultTree
  // path which shows the "Open vault" placeholder when no vault is open.
  try {
    const vaults = await api.listVaults();
    if (vaults && vaults.length === 1) {
      const nodes = await api.openVault(vaults[0].id);
      VAULT = nodes.map(n => ({
        type:     n.kind,
        name:     n.name,
        rel_path: n.rel_path,
        depth:    n.depth,
        open:     n.kind === 'folder' ? false : undefined,
      }));
      // Load the per-vault config (EH-0015 §2) and apply appearance immediately
      // so the first paint of an auto-opened vault uses its accent/font.
      await _loadAndApplyVaultConfig();
    }
  } catch (err) {
    // NoVault/NotFound/NotFound are benign on first launch; log others quietly.
    if (err && err.code !== 'NoVault' && err.code !== 'NotFound') {
      console.warn('[startup] auto-open registered vault failed:', err);
    }
  }

  // Load the real vault tree from the backend before rendering (only if the
  // auto-open above didn't already populate VAULT).
  // api.readVaultTree() returns Vec<FileNode> with shape { kind, name, rel_path, depth }.
  // We normalise to the frontend VAULT shape ({ type, name, rel_path, depth, open }).
  // On NoVault the catch block leaves VAULT empty; renderFileTree() shows the placeholder.
  if (VAULT.length === 0) {
    try {
      const nodes = await api.readVaultTree();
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
  } catch (err) {
    // Outside Tauri runtime (Playwright headless, dev browser) or first-run:
    // leave the stylesheet defaults in place.
    console.warn('[settings] getSettings failed, using defaults:', err);
  }

  // Initialize Localization State immediately following settings lookup
  I18n.init((state.settings && state.settings.locale) || 'auto');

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

  // ── Restore Vim keymap setting (EH-0010) ───────────────
  // Read the persisted toggle before any editor mounts so the first edit tab
  // starts in the right mode.
  try {
    if (localStorage.getItem('jasper.vim') === '1') {
      state.vimMode = true;
    }
  } catch (_) { /* localStorage may be unavailable in some contexts */ }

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
  registerConfigWatcherListener();
  registerHotkeysWatcherListener();
  registerWorkspaceWatcherListener();
  registerCliListener();
  registerCloseFlush();
  await _replayPendingCliEvents();
});
