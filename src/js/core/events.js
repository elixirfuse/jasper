/* ═══════════════════════════════════════════════════════
   JASPER UI — events.js
   Event wiring: delegated clicks, keyboard shortcuts, and
   other DOM event bindings.
   ═══════════════════════════════════════════════════════ */

'use strict';

// True when `el` sits inside note content rendered from the vault (a reading
// view body or a hover-preview popover). That content is untrusted: the
// delegated `[data-action]` / `[data-table-action]` dispatch below must never
// run app commands for it. Both sanitizers strip raw `data-*` from notes
// (render.rs + reading_view.js allowlist exactly four attributes), so this is
// the second layer — it holds even if a `data-action` survives them through a
// plugin post-processor or a sanitizer regression. The editor's live-preview
// widgets that hold rendered note HTML (raw HTML, callout bodies, note embeds)
// count too, and so does anything else inside the editor's `.cm-content`:
// plugin editor extensions draw inline widgets there from note text (Dataview
// inline queries) with no wrapper class of ours. No app control lives in it.
function _isRenderedNoteContent(el) {
  return !!(el && typeof el.closest === 'function' && el.closest(
    '.reading-view-body, .page-preview, .canvas-node-markdown, .wv-reader, .cm-lp-html, .cm-callout .callout-content, .cm-lp-note-embed-body, .cm-lp-plugin-block, .cm-content',
  ));
}

function bindEvents() {
  // Call helper event binders from split events modules
  bindTabDragEvents();
  bindInlineTitleEvents();
  bindSettingsEvents();
  // Sidebar ItemViews (sidebar_views.js). Guarded: headless fixtures that
  // load events.js without the sidebar view scripts must keep working.
  if (typeof setupSidebarViewEvents === 'function') {
    setupSidebarViewEvents();
    setupSidebarViewRowEvents();
    mountSidebarViews();
  }
  if (typeof setupPagePreview === 'function') setupPagePreview();
  if (typeof bindSnippetsControlEvents === 'function') bindSnippetsControlEvents();
  if (typeof bindFileRecoveryEvents === 'function') bindFileRecoveryEvents();
  if (typeof setupDeepLinkClicks === 'function') setupDeepLinkClicks();
  // Asks once whether this build has sync; shows nothing when it does not.
  if (typeof initSyncUi === 'function') initSyncUi();

  // ── SINGLE delegated click handler for ALL data-action buttons
  document.addEventListener('click', e => {
    // Context menu dismiss
    if (!e.target.closest('.context-menu')) hideContextMenu();

    const btn = e.target.closest('[data-action]');
    if (!btn) return;
    if (_isRenderedNoteContent(btn)) return;
    const action = btn.dataset.action;

    // Settings nav items handled separately below
    if (btn.classList.contains('settings-nav-item')) return;

    btn._modClick = !!(e.metaKey || e.ctrlKey);
    try {
      handleAction(action, btn);
    } finally {
      delete btn._modClick;
    }
  });

  // ── Settings nav (needs its own delegation for active state)
  document.addEventListener('click', e => {
    const btn = e.target.closest('.settings-nav-item');
    if (!btn) return;
    // Picking a panel leaves search mode (settings_search.js) first.
    if (typeof _resetSettingsSearchInput === 'function') _resetSettingsSearchInput();
    selectSettingsTab(btn.dataset.tab);
  });

  // ── Tab bar clicks (delegated; scoped to whichever leaf's tab-bar was
  // clicked — every pane clones its own #workspace-leaf-template, so
  // .tab-bar is never a globally-unique id).
  document.addEventListener('click', e => {
    const tab = e.target.closest('.tab');
    // A note can carry class="tab": rendered content is never a real tab.
    if (!tab || _isRenderedNoteContent(tab)) return;
    const leafEl = tab.closest('.workspace-leaf');
    const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    const leaf = findNodeById(state.workspace.root, leafId);
    if (!leaf) return;
    state.workspace.activeLeafId = leafId; // clicking a pane's tabs focuses that pane
    const closeBtn = e.target.closest('.tab-close');
    if (closeBtn) {
      const tabId = tab.dataset.tab;
      closeWhenSaved(leafId, t => t.id === tabId, () => {
        closeTabInLeaf(state.workspace, leafId, tabId);
        _afterTreeMutation(leafId);
        requestSaveWorkspace();
      });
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
      if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
      window._emitWorkspaceActiveChange?.();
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
  $('help-modal')?.addEventListener('click', e => {
    if (e.target === $('help-modal')) $('help-modal').classList.add('hidden');
  });
  $('vault-manager-modal')?.addEventListener('click', e => {
    if (e.target === $('vault-manager-modal') && typeof closeVaultManager === 'function') {
      closeVaultManager();
    }
  });
  $('update-dialog')?.addEventListener('click', e => {
    if (e.target === $('update-dialog') && typeof closeUpdateDialog === 'function') closeUpdateDialog();
  });

  // ── Input events
  $('qs-input')?.addEventListener('input', e => renderQuickSwitcherResults(e.target.value));
  $('cp-input')?.addEventListener('input', e => renderCommandResults(e.target.value));
  $('cp-input')?.addEventListener('keydown', e => onCommandPaletteKeydown(e));
  $('new-note-input')?.addEventListener('keydown', e => { if (e.key === 'Enter') confirmNewNote(); });

  // ── Search panel: debounced live search (EH-0010)
  _bindSearchInput();

  // ── Native modal focus trap & focus restoration ──────────
  let _lastOutsideModalFocus = null;
  document.addEventListener('focusin', e => {
    const t = e.target;
    if (t && typeof t.closest === 'function' && !t.closest('.modal-overlay, .transfer-overlay, .context-menu')) {
      _lastOutsideModalFocus = t;
    }
  });
  const _getTopNativeModal = () => {
    const open = Array.from(document.querySelectorAll('.modal-overlay:not(.hidden), .transfer-overlay:not(.hidden)'));
    return open.length ? open[open.length - 1] : null;
  };
  const _getModalFocusables = (modal) => Array.from(modal.querySelectorAll(
    'button:not(:disabled), [href], input:not(:disabled):not([type="hidden"]), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
  )).filter(el => el.offsetParent !== null || el.getClientRects().length > 0);
  const _modalHiddenState = new WeakMap();
  const _modalObserver = typeof MutationObserver === 'function' ? new MutationObserver(mutations => {
    for (const m of mutations) {
      const overlay = m.target;
      const wasHidden = _modalHiddenState.get(overlay);
      const isHidden = overlay.classList.contains('hidden');
      if (wasHidden === isHidden) continue;
      _modalHiddenState.set(overlay, isHidden);
      if (wasHidden && !isHidden) {
        overlay._returnFocus = _lastOutsideModalFocus;
        if (!overlay.contains(document.activeElement)) {
          _getModalFocusables(overlay)[0]?.focus({ preventScroll: true });
        }
      } else if (!wasHidden && isHidden) {
        const prev = overlay._returnFocus;
        overlay._returnFocus = null;
        const active = document.activeElement;
        const canRestore = !active || active === document.body || active === document.documentElement || overlay.contains(active);
        if (canRestore && !_getTopNativeModal() && prev && prev.isConnected && typeof prev.focus === 'function') {
          prev.focus({ preventScroll: true });
        }
      }
    }
  }) : null;
  if (_modalObserver) {
    document.querySelectorAll('.modal-overlay, .transfer-overlay').forEach(overlay => {
      _modalHiddenState.set(overlay, overlay.classList.contains('hidden'));
      _modalObserver.observe(overlay, { attributes: true, attributeFilter: ['class'] });
    });
  }

  // ── Keyboard shortcuts (EH-0016)
  // Single registry-driven matcher replaces the previously-hardcoded if-chain.
  // The registry lives in hotkeys.js (state.hotkeys); dispatchCommand applies
  // the input guard (bare keys don't fire from text inputs) and returns the
  // matched command id, which handleAction dispatches. Escape still closes any
  // open modal/context-menu regardless of the registry.
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      if (typeof isSlashCommandsOpen === 'function' && isSlashCommandsOpen()) {
        closeSlashCommands();
        return;
      }
      const overlayIds = [
        'settings-modal',
        'quick-switcher-modal',
        'command-palette-modal',
        'new-note-modal',
        'vault-manager-modal',
        'help-modal',
        'note-composer-confirm-modal',
        'prompt-dialog',
        'wv-clear-data-modal',
        'update-dialog',
        'context-menu',
        'sync-log-modal',
        'sync-deleted-modal',
      ];
      const hadOverlay = overlayIds.some(id => {
        const el = $(id);
        return el && !el.classList.contains('hidden');
      });
      if (hadOverlay) {
        closeSettings();
        closeQuickSwitcher();
        closeCommandPalette();
        closeNewNoteModal();
        if (typeof closeVaultManager === 'function') closeVaultManager();
        $('help-modal')?.classList.add('hidden');
        if (typeof cancelNoteComposerConfirm === 'function') cancelNoteComposerConfirm();
        else $('note-composer-confirm-modal')?.classList.add('hidden');
        if (typeof cancelPromptDialog === 'function') cancelPromptDialog();
        if (typeof closeWebViewerClearDataModal === 'function') closeWebViewerClearDataModal();
        else $('wv-clear-data-modal')?.classList.add('hidden');
        if (typeof closeUpdateDialog === 'function') closeUpdateDialog();
        if (typeof closeSyncDialogs === 'function') closeSyncDialogs();
        hideContextMenu();
        return;
      }
    }
    if (e.key === 'Tab') {
      const modal = _getTopNativeModal();
      if (modal) {
        const focusables = _getModalFocusables(modal);
        if (focusables.length === 0) { e.preventDefault(); return; }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const active = document.activeElement;
        if (!modal.contains(active)) {
          e.preventDefault();
          (e.shiftKey ? last : first).focus();
          return;
        }
        if (e.shiftKey && active === first) { e.preventDefault(); last.focus(); return; }
        if (!e.shiftKey && active === last) { e.preventDefault(); first.focus(); return; }
      }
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
  if (typeof setupResponsiveDrawers === 'function') setupResponsiveDrawers();

  // ── Tooltips
  setupTooltips();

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
    if (!btn || _isRenderedNoteContent(btn)) return;
    const action = btn.dataset.tableAction;
    _handleTableAction(action);
  });
}
