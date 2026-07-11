/* ═══════════════════════════════════════════════════════
   JASPER UI — events.js
   Event wiring: delegated clicks, keyboard shortcuts, and
   other DOM event bindings.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Tab drag-to-reorder state ───────────────────────────
// The tab currently being dragged: { tabId, fromLeafId }. Null when idle.
let _dragTab = null;

// Insertion index (0..N) within a tab-bar for a pointer at clientX: the index
// of the first tab whose horizontal midpoint is right of the pointer, else N.
// Pure (DOM-measuring) so it can be unit-tested against synthetic rects.
function _dropIndex(barEl, clientX) {
  const tabs = barEl.querySelectorAll('.tab');
  for (let i = 0; i < tabs.length; i++) {
    const r = tabs[i].getBoundingClientRect();
    if (clientX < r.left + r.width / 2) return i;
  }
  return tabs.length;
}

function _clearTabDropMarkers() {
  document.querySelectorAll('.tab-drop-before').forEach(t => t.classList.remove('tab-drop-before'));
}

// ── Event bindings ──────────────────────────────────────
// Commit an inline-title edit: rename the active tab's backing file to the
// typed name. Only path-backed markdown tabs rename (pathless Welcome/empty
// titles are inert). Reverts the DOM text on no-op, cancel, or failure.
async function _commitInlineTitleRename(el) {
  const leafEl = el.closest('.workspace-leaf');
  const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (!tab || tab.path == null || tab.type !== 'md') return;

  const cancelled = el.dataset.revert === '1';
  delete el.dataset.revert;
  const typed = el.textContent.replace(/[\r\n\t]+/g, ' ').trim();
  if (cancelled || !typed || typed === tab.title) { el.textContent = tab.title; return; }

  const oldRel = tab.path;
  const ext = (oldRel.match(/\.[^/]+$/) || ['.md'])[0];
  let base = typed;
  if (base.toLowerCase().endsWith(ext.toLowerCase())) base = base.slice(0, -ext.length);
  const slash = oldRel.lastIndexOf('/');
  const dir = slash >= 0 ? oldRel.slice(0, slash + 1) : '';
  const newRel = dir + base + ext;
  if (!base || newRel === oldRel) { el.textContent = tab.title; return; }

  if (!window.__TAURI__) { // headless: reflect locally, no backend
    tab.title = base; tab.path = newRel; el.textContent = base; renderTabs(leafId);
    return;
  }
  try {
    const res = await api.renameEntry(oldRel, newRel, true);
    tab.title = base;
    tab.path = newRel;
    el.textContent = base;
    if (res && res.link_rewrite_error) {
      showToast(`Renamed, but link update failed: ${res.link_rewrite_error}`);
    } else if (res && res.links_rewritten > 0) {
      showToast(`Renamed and updated ${res.links_rewritten} link${res.links_rewritten !== 1 ? 's' : ''}.`);
    }
    // Refresh the tree from the backend (paths/links changed), then the tabs.
    const nodes = await api.readVaultTree();
    const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
    VAULT = nodes.map(n => toVaultNode(n, openFolders));
    renderFileTree();
    renderTabs(leafId);
    requestSaveWorkspace();
  } catch (err) {
    showToast(`Rename failed: ${err.message || err.code}`);
    el.textContent = tab.title; // revert
  }
}

function bindEvents() {
  // ── SINGLE delegated click handler for ALL data-action buttons
  document.addEventListener('click', e => {
    // Context menu dismiss
    if (!e.target.closest('.context-menu')) hideContextMenu();

    const btn = e.target.closest('[data-action]');
    if (!btn) return;
    const action = btn.dataset.action;

    // Settings nav items handled separately below
    if (btn.classList.contains('settings-nav-item')) return;

    handleAction(action, btn);
  });

  // ── Settings nav (needs its own delegation for active state)
  document.addEventListener('click', e => {
    const btn = e.target.closest('.settings-nav-item');
    if (!btn) return;
    $$('.settings-nav-item').forEach(b => {
      b.classList.remove('active');
      b.setAttribute('aria-selected', 'false');
    });
    btn.classList.add('active');
    btn.setAttribute('aria-selected', 'true');
    state.activeSettingsTab = btn.dataset.tab;
    renderSettingsPanel(btn.dataset.tab);
  });

  // ── Tab bar clicks (delegated; scoped to whichever leaf's tab-bar was
  // clicked — every pane clones its own #workspace-leaf-template, so
  // .tab-bar is never a globally-unique id).
  document.addEventListener('click', e => {
    const tab = e.target.closest('.tab');
    if (!tab) return;
    const leafEl = tab.closest('.workspace-leaf');
    const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    const leaf = findNodeById(state.workspace.root, leafId);
    if (!leaf) return;
    state.workspace.activeLeafId = leafId; // clicking a pane's tabs focuses that pane
    const closeBtn = e.target.closest('.tab-close');
    if (closeBtn) {
      closeTabInLeaf(state.workspace, leafId, tab.dataset.tab);
      _afterTreeMutation(leafId);
    } else {
      leaf.activeTabId = tab.dataset.tab;
      renderTabs(leafId);
      renderEditorForActiveTab(leafId);
    }
    requestSaveWorkspace();
  });

  // ── Ribbon tooltips (delegated). The ribbon is the leftmost column flush
  // against the window edge, so native `title` tooltips render clipped off the
  // left. Show a custom tooltip positioned to the RIGHT of the icon instead.
  // ponytail: ribbon-only — header icons are inset ~86px and don't clip.
  let _ribbonTip = null;      // the shared .tooltip element (lazy)
  let _ribbonTipEl = null;    // icon currently owning the tooltip
  const _showRibbonTip = (icon) => {
    if (_ribbonTipEl === icon) return;
    _hideRibbonTip();
    const label = icon.getAttribute('title');
    if (!label) return;
    icon.dataset.tipStash = label;
    icon.setAttribute('title', ''); // suppress the native tooltip
    if (!_ribbonTip) {
      _ribbonTip = document.createElement('div');
      _ribbonTip.className = 'tooltip';
      document.body.appendChild(_ribbonTip);
    }
    _ribbonTip.textContent = label;
    _ribbonTip.classList.remove('hidden');
    const r = icon.getBoundingClientRect();
    _ribbonTip.style.left = (r.right + 8) + 'px';
    _ribbonTip.style.top = Math.max(4, r.top + (r.height - _ribbonTip.offsetHeight) / 2) + 'px';
    _ribbonTipEl = icon;
  };
  function _hideRibbonTip() {
    if (_ribbonTip) _ribbonTip.classList.add('hidden');
    if (_ribbonTipEl) {
      // Restore title so l10n re-translation on language change still works.
      if (_ribbonTipEl.dataset.tipStash != null) {
        _ribbonTipEl.setAttribute('title', _ribbonTipEl.dataset.tipStash);
        delete _ribbonTipEl.dataset.tipStash;
      }
      _ribbonTipEl = null;
    }
  }
  document.addEventListener('mouseover', e => {
    const icon = e.target.closest && e.target.closest('#ribbon .ribbon-icon');
    if (icon) _showRibbonTip(icon);
    else if (_ribbonTipEl && !(e.target.closest && e.target.closest('#ribbon'))) _hideRibbonTip();
  });
  document.addEventListener('mouseout', e => {
    const icon = e.target.closest && e.target.closest('#ribbon .ribbon-icon');
    // relatedTarget is where the pointer went; only hide when leaving the icon.
    if (icon && !(e.relatedTarget && icon.contains(e.relatedTarget))) _hideRibbonTip();
  });

  // ── Inline title rename (Obsidian-style). The h1.inline-title is
  // contenteditable; Enter or blur commits the edit and renames the backing
  // file. focusout (not blur) is used because blur doesn't bubble to document.
  document.addEventListener('keydown', e => {
    const el = e.target.closest && e.target.closest('[data-role="inline-title"]');
    if (!el) return;
    if (e.key === 'Enter') { e.preventDefault(); el.blur(); }
    else if (e.key === 'Escape') { e.preventDefault(); el.dataset.revert = '1'; el.blur(); }
  });
  document.addEventListener('focusout', e => {
    const el = e.target.closest && e.target.closest('[data-role="inline-title"]');
    if (el) _commitInlineTitleRename(el);
  });

  // ── Tab drag-to-reorder (delegated). Reorders within a pane and moves tabs
  // across split panes. HTML5 DnD suppresses the trailing click after a real
  // drag, so the click handler above needs no drag guard. The dragged payload
  // is an internal tabId — never rendered as HTML.
  document.addEventListener('dragstart', e => {
    const t = e.target.closest && e.target.closest('.tab');
    if (!t) return;
    const leafEl = t.closest('.workspace-leaf');
    const fromLeafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    _dragTab = { tabId: t.dataset.tab, fromLeafId };
    e.dataTransfer.effectAllowed = 'move';
    e.dataTransfer.setData('text/plain', t.dataset.tab);
    t.classList.add('tab-dragging');
  });

  document.addEventListener('dragover', e => {
    if (!_dragTab) return;
    const bar = e.target.closest('[data-role="tab-bar"]');
    const leafEl = e.target.closest('.workspace-leaf');
    if (!bar && !leafEl) return; // not a valid drop zone
    e.preventDefault();
    e.dataTransfer.dropEffect = 'move';
    _clearTabDropMarkers();
    if (bar) {
      const idx = _dropIndex(bar, e.clientX);
      const tabs = bar.querySelectorAll('.tab');
      if (idx < tabs.length) tabs[idx].classList.add('tab-drop-before');
    }
  });

  document.addEventListener('drop', e => {
    if (!_dragTab) return;
    const bar = e.target.closest('[data-role="tab-bar"]');
    const leafEl = e.target.closest('.workspace-leaf');
    if (!bar && !leafEl) { _clearTabDropMarkers(); return; }
    e.preventDefault();
    const { tabId, fromLeafId } = _dragTab;
    const toLeafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    const toLeaf = findNodeById(state.workspace.root, toLeafId);
    if (!toLeaf) { _clearTabDropMarkers(); return; }
    const toIndex = bar ? _dropIndex(bar, e.clientX) : toLeaf.tabs.length;

    if (toLeafId === fromLeafId) {
      reorderTabInLeaf(state.workspace, toLeafId, tabId, toIndex);
      renderTabs(toLeafId);
      renderEditorForActiveTab(toLeafId);
    } else {
      moveTabToLeaf(state.workspace, tabId, fromLeafId, toLeafId, toIndex);
      // Moving the last tab out of the source collapses it (tree-shape change);
      // _afterTreeMutation renders the source or does a full rebuild if it
      // vanished (which also re-renders the destination).
      const sourceGone = !findNodeById(state.workspace.root, fromLeafId);
      _afterTreeMutation(fromLeafId);
      if (!sourceGone) {
        renderTabs(toLeafId);
        renderEditorForActiveTab(toLeafId);
      }
    }
    state.workspace.activeLeafId = toLeafId;
    _clearTabDropMarkers();
    requestSaveWorkspace();
  });

  document.addEventListener('dragend', () => {
    document.querySelectorAll('.tab-dragging').forEach(t => t.classList.remove('tab-dragging'));
    _clearTabDropMarkers();
    _dragTab = null;
  });

  // ── Pane focus tracking (EH-0013): clicking anywhere inside a leaf makes
  // it the active pane for hotkeys/global commands and the (singular)
  // footer status bar + right-panel backlinks list.
  document.addEventListener('mousedown', e => {
    const leafEl = e.target.closest('.workspace-leaf');
    if (!leafEl) return;
    const leafId = leafEl.dataset.leafId;
    if (leafId && leafId !== state.workspace.activeLeafId) {
      state.workspace.activeLeafId = leafId;
      updateWordCount();
      updateBacklinkCount();
      renderBacklinksPanel();
      requestSaveWorkspace();
    }
  });

  // ── Backlink click-to-open (EH-0019 → right-sidedock): clicking a row in
  // #backlinks-list opens the linking file at the linking line. Delegated on
  // the list container so re-rendered rows don't need re-binding. Uses the
  // same openFileInEditor entry point as the file tree / graph / search.
  $('backlinks-list')?.addEventListener('click', e => {
    const item = e.target.closest('.backlink-item');
    if (!item) return;
    const path = item.dataset.path;
    if (!path) return;
    const name = _basename(path);
    const lineNo = Number(item.dataset.line) || 0;
    openFileInEditor(name, path, lineNo > 0 ? lineNo : undefined);
  });

  // ── Modal backdrop clicks
  $('quick-switcher-modal')?.addEventListener('click', e => {
    if (e.target === $('quick-switcher-modal')) closeQuickSwitcher();
  });
  $('command-palette-modal')?.addEventListener('click', e => {
    if (e.target === $('command-palette-modal')) closeCommandPalette();
  });
  $('new-note-modal')?.addEventListener('click', e => {
    if (e.target === $('new-note-modal')) closeNewNoteModal();
  });
  $('settings-modal')?.addEventListener('click', e => {
    if (e.target === $('settings-modal')) closeSettings();
  });

  // ── Input events
  $('qs-input')?.addEventListener('input', e => renderQuickSwitcherResults(e.target.value));
  $('cp-input')?.addEventListener('input', e => renderCommandResults(e.target.value));
  $('new-note-input')?.addEventListener('keydown', e => { if (e.key === 'Enter') confirmNewNote(); });
  // CM6 editor fires its own onChange (see views.js mountEditor); no
  // contenteditable input listener is needed.

  // ── Search panel: debounced live search (EH-0010)
  _bindSearchInput();

  // ── Keyboard shortcuts (EH-0016)
  // Single registry-driven matcher replaces the previously-hardcoded if-chain.
  // The registry lives in hotkeys.js (state.hotkeys); dispatchCommand applies
  // the input guard (bare keys don't fire from text inputs) and returns the
  // matched command id, which handleAction dispatches. Escape still closes any
  // open modal/context-menu regardless of the registry.
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape') {
      closeSettings();
      closeQuickSwitcher();
      closeCommandPalette();
      closeNewNoteModal();
      hideContextMenu();
      return;
    }
    // Allow keyboard confirmation along tree scopes and custom interactive elements
    if (e.key === 'Enter' || e.key === ' ') {
      const activeEl = document.activeElement;
      if (activeEl && (activeEl.closest('.tab') || activeEl.closest('.file-item') || activeEl.closest('[data-action]:not(button)'))) {
        if (activeEl.tagName !== 'INPUT' && activeEl.tagName !== 'TEXTAREA' && !activeEl.isContentEditable) {
          e.preventDefault();
          activeEl.click();
          return;
        }
      }
    }
    // Always suppress the native window/tab-close accelerator on Cmd/Ctrl+W,
    // independent of whatever command 'close-tab' is currently bound to (or
    // even if it's been unbound) — matches the always-on guard this replaced.
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'w') e.preventDefault();
    const cmd = dispatchCommand(e);
    if (cmd) {
      e.preventDefault();
      handleAction(cmd, null);
    }
  });

  // ── Resize handles
  setupResize();
  setupSplitResize();

  // ── Tooltips
  setupTooltips();

  // ── Appearance settings (color/font-size) — apply live + persist
  // Appearance is per-vault (EH-0015 §2): updates go to state.vaultConfig via
  // setVaultConfig (Rust memory) and are flushed to disk by a 1s debounced
  // saveVaultConfig. Live CSS vars are applied immediately.
  document.addEventListener('change', e => {
    if (e.target.type === 'color') {
      document.documentElement.style.setProperty('--accent', e.target.value);
      document.documentElement.style.setProperty('--toggle-on', e.target.value);
      _setVaultConfigKey('accent_color', e.target.value);
    }
    if (e.target.id === 'font-size-slider') {
      document.documentElement.style.setProperty('--font-size', e.target.value + 'px');
      // font_size is stored as a number (matches Rust u32).
      _setVaultConfigKey('font_size', Number(e.target.value));
    }
    // Vim keymap toggle (EH-0010): reconfigure the live CM6 editor + persist.
    if (e.target.id === 'setting-vim-mode') {
      toggleVimMode(e.target.checked);
    }
    // Deleted-files mode (EH-0009): per-vault, persisted to app.json.
    if (e.target.id === 'delete-mode-select') {
      _setVaultConfigKey('delete_mode', e.target.value);
    }
    // Attachment routing: per-vault, persisted to app.json. The
    // paste/drop handlers read state.vaultConfig synchronously, so a change
    // here takes effect on the next paste without a reload. The subfolder row
    // is shown/hidden here too so the panel reacts instantly; the populate
    // side (_applySettingsToPanel) handles it on panel open.
    if (e.target.id === 'attachment-location-select') {
      _setVaultConfigKey('attachment_default_location', e.target.value);
      const subRow = document.getElementById('attachment-subfolder-row');
      if (subRow) subRow.style.display = e.target.value === 'subfolder' ? '' : 'none';
    }
    if (e.target.id === 'attachment-subfolder-input') {
      const v = e.target.value;
      // Defense in depth (finding #3): the backend containment guard
      // (resolve_in_vault) already refuses these, but reject a traversal /
      // absolute / backslash subfolder at input time so the value never reaches
      // the paste path and the user gets an immediate reason instead of a silent
      // OutsideVault on the next paste.
      const bad = /(^|[/\\])\.\.([/\\]|$)/.test(v) || v.startsWith('/') || v.includes('\\');
      if (bad) {
        e.target.setCustomValidity('Subfolder must be a relative path inside the vault (no "..", leading "/", or "\\").');
        e.target.reportValidity();
      } else {
        e.target.setCustomValidity('');
        _setVaultConfigKey('attachment_subfolder_path', v);
      }
    }
    if (e.target.id === 'attachment-format-input') {
      _setVaultConfigKey('attachment_file_format', e.target.value);
    }
    // CLI enable toggle (EH-0006): spawn/stop the socket daemon on the backend.
    if (e.target.id === 'setting-cli-enabled') {
      if (state.settings) state.settings.cli = e.target.checked;
      api.setCliEnabled(e.target.checked).catch(err => {
        showToast(`CLI toggle failed: ${err.message || err.code || err}`);
      });
    }
    // Locale select (L10n): save to state.settings.locale, persist, set attribute, and call translateDOMTree.
    if (e.target.id === 'setting-locale') {
      if (!state.settings) state.settings = {};
      state.settings.locale = e.target.value;
      _persistSettings();
      I18n.init(e.target.value);
      translateDOMTree(document.body);
    }
    // Global flags persisted to jasper.json via setSettings.
    if (e.target.id === 'setting-auto-update') {
      if (!state.settings) state.settings = {};
      state.settings.update_disabled = !e.target.checked;
      _persistSettings();
    }
    if (e.target.id === 'setting-gpu') {
      if (!state.settings) state.settings = {};
      state.settings.disable_gpu = !e.target.checked;
      _persistSettings();
    }
    if (e.target.id === 'setting-frame') {
      if (!state.settings) state.settings = {};
      state.settings.frame = e.target.checked ? 'native' : 'custom';
      _persistSettings();
    }
    // Show ribbon toggle: per-vault, persisted to app.json.
    if (e.target.id === 'toggle-ribbon-setting') {
      _setVaultConfigKey('show_ribbon', e.target.checked);
    }

    // ── Per-vault editor / files / appearance settings (app.json) ──
    // Explicit mapping from control id to vault config key, since the frontend
    // id (kebab-case label shorthand) doesn't always match the backend key.
    const EDITOR_CONFIG_MAP = {
      'setting-always-focus-tabs': 'always_focus_new_tabs',
      'setting-default-view':      'default_view_mode',
      'setting-edit-mode':         'default_edit_mode',
      'setting-show-edit-status':  'show_edit_mode_status',
      'setting-readable-lines':    'readable_line_length',
      'setting-strict-breaks':     'strict_line_breaks',
      'setting-properties-display':'properties_display',
      'setting-fold-heading':      'fold_heading',
      'setting-fold-indent':       'fold_indent',
      'setting-line-numbers':      'show_line_numbers',
      'setting-indent-guides':     'show_indentation_guides',
      'setting-spellcheck':        'spellcheck',
      'setting-auto-pair':         'auto_pair_brackets',
      'setting-smart-lists':       'smart_indent_lists',
      'setting-paste-html':        'paste_html_to_markdown',
      'setting-default-file':      'default_file_mode',
      'setting-note-location':     'default_note_location',
      'setting-link-format':       'new_link_format',
      'setting-auto-update-links': 'auto_update_links',
      'setting-use-wikilinks':     'use_wikilinks',
      'setting-confirm-delete':    'confirm_delete',
      'setting-inline-title':      'show_inline_title',
      'setting-tab-title-bar':     'show_tab_title_bar',
      'template-folder-input':     'template_folder_location',
    };
    const configKey = EDITOR_CONFIG_MAP[e.target.id];
    if (configKey) {
      _setVaultConfigKey(configKey, e.target.type === 'checkbox' ? e.target.checked : e.target.value);
    }
    // Base color scheme: global setting (light/dark/system), not per-vault.
    if (e.target.id === 'setting-color-scheme') {
      if (!state.settings) state.settings = {};
      state.settings.theme = e.target.value;
      _persistSettings();
      if (typeof applyColorScheme === 'function') applyColorScheme();
    }
  });

  // ── Register-CLI button (EH-0006) ─────────────────────
  // Delegated click so it survives settings-panel re-renders.
  document.addEventListener('click', e => {
    const btn = e.target.closest('#setting-register-cli');
    if (!btn) return;
    btn.disabled = true;
    api.registerCli()
      .then(path => showToast(`CLI registered: ${path}`))
      .catch(err => showToast(`Register CLI failed: ${err.message || err.code || err}`))
      .finally(() => { btn.disabled = false; });
  });

  // ── Right-panel tab switching ──────────────────────────
  // Clicking a .right-panel-tab shows its matching panel view and
  // activates that tab, mirroring the left panel's toggle-panel pattern.
  document.addEventListener('click', e => {
    const tab = e.target.closest('.right-panel-tab');
    if (!tab) return;
    const viewName = tab.dataset.rightPanel;
    if (!viewName) return;
    // Ensure the right panel is open
    if ($('right-panel') && $('right-panel').classList.contains('collapsed')) {
      setRightPanel(true);
    }
    switchRightPanelView(viewName);
  });

  // ── Advanced Tables toolbar actions ────────────────────
  // Clicking a [data-table-action] button in the advanced-tables panel
  // operates on the table at the cursor in the active editor leaf.
  document.addEventListener('click', e => {
    const btn = e.target.closest('[data-table-action]');
    if (!btn) return;
    const action = btn.dataset.tableAction;
    _handleTableAction(action);
  });
}
