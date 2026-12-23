/* ═══════════════════════════════════════════════════════
   JASPER UI — actions.js
   Central data-action dispatcher.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Central action handler ──────────────────────────────
function handleAction(action, btn) {
  if (state.isFloatingWindow && !popoutAllowsAction(action)) return;
  switch (action) {

    // ── Vault manager (list/open/create/remove vaults)
    case 'open-vault-manager':
      openVaultManager({ dismissable: true });
      break;
    case 'close-vault-manager':
      closeVaultManager();
      break;
    case 'vault-create':
      _showVaultCreateForm();
      break;
    case 'vault-create-cancel':
      _hideVaultCreateForm();
      break;
    case 'vault-create-browse':
      _vaultManagerBrowse();
      break;
    case 'vault-create-confirm':
      _vaultManagerCreateConfirm();
      break;
    case 'vault-create-use-existing':
      _vaultManagerCreateConfirm('use_existing');
      break;
    case 'vault-create-overwrite':
      _vaultManagerCreateConfirm('overwrite');
      break;
    case 'vault-browse-without':
      _vaultManagerBrowseWithout();
      break;
    case 'vault-open-folder':
      _vaultManagerOpenFolder();
      break;
    // "Open file from outside the vault…" (core/external_open.js)
    case 'open-external-file':
      openExternalFileFromPicker();
      break;
    // "Import notes…" (ui/modals_import.js). From the vault manager the
    // manager closes first so the import modal is not stacked under it.
    case 'import-notes':
      if (typeof closeVaultManager === 'function' && state.vaultOpen) closeVaultManager(true);
      if (typeof openImportModal === 'function') openImportModal();
      break;

    // ── Sidebar / panel toggles
    case 'toggle-left-sidebar':
      setLeftPanel(!state.leftPanelOpen);
      break;

    case 'toggle-right-sidebar':
      setRightPanel(!state.rightPanelOpen);
      break;

    case 'toggle-panel': {
      const panel = btn?.dataset?.panel;
      if (!panel) break;
      if (state.activePanel === panel && state.leftPanelOpen) {
        setLeftPanel(false);
        $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
      } else {
        setLeftPanel(true);
        state.activePanel = panel;
        $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
        btn.classList.add('active');
        // Scope to #left-panel: #panel-backlinks (EH-0013 §6 right-sidedock) is
        // also a .panel-view, and a global selector would blank it by stealing
        // its .active class every time a left-panel tab button is clicked.
        $$('#left-panel .panel-view').forEach(v => v.classList.remove('active'));
        const panelEl = $('panel-' + panel);
        if (panelEl) panelEl.classList.add('active');
      }
      break;
    }

    // ── Graph folder-color legend / filter popover (§12 directory-based coloring)
    // Wired to the gear button in .graph-controls. toggleGraphFilters resolves
    // the active leaf's panel via _leafEl (multi-leaf safe) and is a no-op if
    // that leaf has no graph state (defensive — the gear is only visible while
    // a graph tab is active).
    case 'toggle-graph-filters':
      toggleGraphFilters(_activeLeaf().id);
      break;

    case 'new-tab': {
      const id = _nextWorkspaceId('tab');
      const leaf = _activeLeaf();
      leaf.tabs.push({ id, title: 'New tab', type: 'empty' });
      leaf.activeTabId = id;
      renderTabs();
      renderEditorForActiveTab();
      requestSaveWorkspace();
      break;
    }

    // Tab-bar overflow indicator (L3 EH-0006): show a menu of tabs currently
    // hidden by the scroll viewport so they stay reachable without a hard clip.
    case 'tab-overflow':
      _showTabOverflowMenu(_activeLeaf().id, btn);
      break;

    // ── Ribbon actions
    case 'create-new-note':
      // Obsidian-style: make an Untitled note immediately and focus its title
      // for inline rename (no up-front name prompt). openNewNoteModal remains
      // for now but is unused. ponytail: remove the modal in a later pass.
      createUntitledNote();
      break;

    case 'create-base': {
      const date = new Date().toISOString().slice(0,10);
      const name = `Base ${date}`;
      const fileName = name + '.base';
      const defaultContent = 'views:\n  - name: "Table"\n    type: table\n    order:\n      - file.name\n';
      api.createNote(fileName, defaultContent)
        .then(node => {
          VAULT.push({ type: 'file', name: fileName, depth: 0, rel_path: node.rel_path });
          renderFileTree();
          // Open the .base file as a base view tab
          const leaf = _activeLeaf();
          const id = _nextWorkspaceId('tab-base');
          leaf.tabs.push({ id, title: name, type: 'base', icon: 'base', path: node.rel_path });
          leaf.activeTabId = id;
          renderTabs();
          renderEditorForActiveTab();
          requestSaveWorkspace();
          // EH-0011 bite 2: base tabs can't use the md-only inline-title rename
          // path (_commitInlineTitleRename early-returns for non-md tabs), so
          // offer the prompt-based rename affordance instead of a silent name.
          startRename({ type: 'file', name: fileName, rel_path: node.rel_path }, node.rel_path, null);
        })
        .catch(e => {
          showToast(I18n.t('toast.create_base_failed', { reason: e && (e.message || e.code) || e }));
        });
      break;
    }

    case 'open-quick-switcher':
      // Still bound to mod+o (hotkeys.js) and listed in the command palette
      // (data.js) even though the ribbon button was replaced — keep the handler.
      openQuickSwitcher();
      break;

    case 'insert-template':
      openTemplatePicker();
      break;

    case 'toggle-advanced-tables':
      toggleAdvancedTablesPanel();
      break;

    case 'open-graph-view': {
      // Graph view opens as a new tab
      const leaf = _activeLeaf();
      const existing = leaf.tabs.find(t => t.type === 'graph' && !t.center);
      if (existing) {
        leaf.activeTabId = existing.id;
      } else {
        const id = _nextWorkspaceId('tab-graph');
        leaf.tabs.push({ id, title: 'Graph view', type: 'graph', icon: 'graph' });
        leaf.activeTabId = id;
      }
      renderTabs();
      renderEditorForActiveTab();
      requestSaveWorkspace();
      break;
    }

    case 'create-canvas': {
      const date = new Date().toISOString().slice(0,10);
      const name = `Canvas ${date}`;
      const fileName = name + '.canvas';
      // Create the .canvas file on disk (backend accepts non-.md), then open a
      // canvas tab backed by its real rel_path — never an in-memory shell.
      const openCanvas = (relPath) => {
        const id = _nextWorkspaceId('tab-canvas');
        const leaf = _activeLeaf();
        leaf.tabs.push({ id, title: name, type: 'canvas', icon: 'canvas', path: relPath });
        leaf.activeTabId = id;
        renderTabs();
        renderEditorForActiveTab();
        requestSaveWorkspace();
      };
      api.createNote(fileName, '')
        .then(node => {
          VAULT.push({ type: 'file', name: fileName, depth: 0, rel_path: node.rel_path });
          renderFileTree();
          openCanvas(node.rel_path);
          // EH-0011 bite 2: canvas tabs can't use the md-only inline-title
          // rename path, so offer the prompt-based rename affordance instead
          // of a silent name. Only on genuine creation — not the AlreadyExists
          // reopen branch below, which must not hijack an existing canvas.
          startRename({ type: 'file', name: fileName, rel_path: node.rel_path }, node.rel_path, null);
        })
        .catch(e => {
          if (e && e.code === 'AlreadyExists') openCanvas(fileName);
          else showToast(I18n.t('toast.create_failed', { reason: e && (e.message || e.code) || e }));
        });
      break;
    }

    case 'export-canvas-png': {
      // Export the focused leaf's canvas viewport to a PNG. No-op (with a hint)
      // when the active tab isn't a canvas.
      const leaf = _activeLeaf();
      const tab = leaf && leaf.tabs.find(t => t.id === leaf.activeTabId);
      if (!tab || tab.type !== 'canvas') {
        showToast(I18n.t('canvas.export_needs_canvas'));
        break;
      }
      if (typeof exportCanvasPng === 'function') {
        const base = (tab.title || 'canvas').replace(/\.canvas$/i, '');
        exportCanvasPng(leaf.id, base + '.png').catch(() => showToast(I18n.t('canvas.export_failed')));
      }
      break;
    }

    // ── Canvas empty-state buttons (canvas.js's mutators, keyed by leafId —
    // bite 2 of EH-0002 implements the node-list mutation + re-render; this
    // wiring only routes the click through to them). canvas.js loads before
    // this script (index.html order) so the dispatch-map identifiers always
    // resolve; the typeof guard on the looked-up fn keeps a click harmless if
    // a handler is somehow absent. A dispatch map avoids three
    // nearly-identical switch cases differing only in the function name.
    case 'canvas-add-blank':
    case 'canvas-add-from-note':
    case 'canvas-add-media':
    case 'canvas-add-link':
    case 'canvas-add-group': {
      const CANVAS_ADD_DISPATCH = {
        'canvas-add-blank':     canvasAddBlankCard,
        'canvas-add-from-note': canvasAddFromNote,
        'canvas-add-media':     canvasAddMedia,
        'canvas-add-link':      canvasAddLink,
        'canvas-add-group':     canvasAddGroup,
      };
      const leaf = _activeLeaf();
      const fn = CANVAS_ADD_DISPATCH[action];
      if (leaf && typeof fn === 'function') fn(leaf.id);
      break;
    }

    case 'open-daily-note': {
      if (typeof openPeriodicNote === 'function') {
        openPeriodicNote('daily');
        break;
      }
      const today = new Date().toISOString().slice(0,10);
      const noteName = `Daily Note ${today}.md`;
      const displayName = `Daily Note ${today}`;
      // EH-0011 bite 1: only focus the inline title for rename when the note
      // was actually just created — reopening today's existing daily note
      // must not hijack the cursor into a rename.
      createAndOpenNote(noteName, displayName).then(created => {
        if (created) _focusInlineTitleForRename(_activeLeaf().id);
      });
      break;
    }

    case 'open-weekly-note':
      if (typeof openPeriodicNote === 'function') openPeriodicNote('weekly');
      break;

    case 'open-monthly-note':
      if (typeof openPeriodicNote === 'function') openPeriodicNote('monthly');
      break;

    case 'open-quarterly-note':
      if (typeof openPeriodicNote === 'function') openPeriodicNote('quarterly');
      break;

    case 'open-prev-periodic-note':
      if (typeof navigatePeriodicNote === 'function') navigatePeriodicNote('prev');
      break;

    case 'open-next-periodic-note':
      if (typeof navigatePeriodicNote === 'function') navigatePeriodicNote('next');
      break;

    case 'open-command-palette':
      openCommandPalette();
      break;

    // ── File explorer panel tools
    case 'new-note-panel':
      createUntitledNote();
      break;

    case 'new-folder-panel': {
      showPromptDialog(I18n.t('panel_tool.new_folder_prompt'))
        .then(async name => {
          if (!name || !name.trim()) return;
          await api.createFolder(name.trim());
          await reloadVaultTree();
        })
        .catch(err => showToast(I18n.t('toast.create_folder_failed', { reason: err.message || err.code })));
      break;
    }

    case 'cycle-sort-order': {
      // VAULT is a depth-first flat list; sorting it in place scatters
      // children away from their parent. The backend sorts per directory.
      state.treeSortMode = state.treeSortMode === 'alpha' ? 'alpha-desc' : 'alpha';
      reloadVaultTree();
      break;
    }

    case 'toggle-auto-reveal': {
      state.autoReveal = !state.autoReveal;
      if (state.autoReveal) {
        // Expand folders to reveal the active file
        _revealActiveFileInTree();
      }
      break;
    }

    case 'collapse-all-folders': {
      VAULT.forEach(n => { if (n.type === 'folder') n.open = false; });
      renderFileTree();
      break;
    }

    case 'expand-all-folders': {
      VAULT.forEach(n => { if (n.type === 'folder') n.open = true; });
      renderFileTree();
      break;
    }

    // ── Bookmarks panel tools
    case 'toggle-bookmark': {
      const leaf = _activeLeaf();
      if (!leaf) break;
      const activeTab = leaf.tabs.find(t => t.id === leaf.activeTabId);
      if (!activeTab || !activeTab.path) {
        showToast(I18n.t('bookmarks.no_file_open') || 'No file is open.');
        break;
      }
      if (typeof toggleBookmarkForPath === 'function') toggleBookmarkForPath(activeTab.path);
      break;
    }

    // ── Sidebar ItemViews (sidebar_views.js)
    case 'close-sidebar-view':
      if (btn?.dataset?.view) closeSidebarView(btn.dataset.view);
      break;
    case 'toggle-sidebar-view-pin':
      if (btn?.dataset?.view) toggleSidebarViewPin(btn.dataset.view);
      break;

    case 'close-bookmarks-panel': {
      state.activePanel = 'file-explorer';
      $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
      const filesBtn = document.querySelector('.header-icon[data-panel="file-explorer"]');
      if (filesBtn) filesBtn.classList.add('active');
      $$('#left-panel .panel-view').forEach(v => v.classList.remove('active'));
      const panelEl = $('panel-file-explorer');
      if (panelEl) panelEl.classList.add('active');
      break;
    }
    case 'toggle-reading-view':
      toggleReadingView();
      break;

    // ── Settings & Help
    case 'open-settings':
      openSettings();
      break;
    case 'close-settings':
      closeSettings();
      break;
    case 'open-help':
      $('help-modal')?.classList.remove('hidden');
      break;
    case 'close-help':
      $('help-modal')?.classList.add('hidden');
      break;
    case 'open-recent-note': {
      const path = btn?.dataset?.path;
      const fname = btn?.dataset?.file || (path ? path.split('/').pop() : '');
      if (path) {
        const displayName = fname.replace(/\.(md|canvas|base)$/i, '');
        openFileInEditor(displayName, path);
      }
      break;
    }

    // ── Hotkey-bound commands wired up by §7 (EH-0016)
    case 'close-tab':
      closeActiveTab();
      break;

    case 'open-file-recovery': {
      // Active note's history if one is open, else the all-files list.
      const t = _activeTab();
      if (typeof openFileRecovery === 'function') openFileRecovery(t && t.type === 'md' && t.path ? t.path : null);
      break;
    }

    // The menu behind the status-bar sync button (ui/sync_ui.js).
    case 'sync-menu':
      if (typeof openSyncMenu === 'function') openSyncMenu(btn);
      break;

    case 'search-in-vault':
      // Open the left panel on the search view (mirrors toggle-panel's body).
      setLeftPanel(true);
      state.activePanel = 'search';
      $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
      const searchBtn = document.querySelector('.header-icon[data-panel="search"]');
      if (searchBtn) searchBtn.classList.add('active');
      // Scope to #left-panel — see toggle-panel for why the bare .panel-view
      // selector would now clobber #panel-backlinks's .active.
      $$('#left-panel .panel-view').forEach(v => v.classList.remove('active'));
      const searchPanel = $('panel-search');
      if (searchPanel) searchPanel.classList.add('active');
      setTimeout(() => $('panel-search-input')?.focus(), 50);
      break;

    case 'toggle-bold':
      wrapSelection('**');
      break;

    case 'toggle-italic':
      wrapSelection('*');
      break;

    // ── New note dialog
    case 'cancel-new-note':
      closeNewNoteModal();
      break;
    case 'confirm-new-note':
      confirmNewNote();
      break;

    // ── Pane options menu
    case 'open-pane-menu':
      if (btn) {
        const leafEl = btn.closest('.workspace-leaf');
        const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
        const leaf = findNodeById(state.workspace.root, leafId);
        const tabId = leaf ? leaf.activeTabId : null;
        const activeTab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
        const r = btn.getBoundingClientRect();
        const tabItems = [
          { label: I18n.t('generic.close'), action: () => closeWhenSaved(leafId, t => t.id === tabId, () => {
            closeTabInLeaf(state.workspace, leafId, tabId);
            _afterTreeMutation(leafId);
            requestSaveWorkspace();
          }) },
          { label: I18n.t('menu.close_others'), action: () => closeWhenSaved(leafId, t => t.id !== tabId, () => {
            closeOtherTabs(state.workspace, leafId, tabId);
            renderTabs(leafId);
            renderEditorForActiveTab(leafId);
            requestSaveWorkspace();
          }) },
          { label: I18n.t('menu.close_all'), action: () => closeWhenSaved(leafId, () => true, () => {
            closeAllTabsInLeaf(state.workspace, leafId);
            _afterTreeMutation(leafId);
            requestSaveWorkspace();
          }) },
        ];
        // The rest needs what only the main window has.
        if (state.isFloatingWindow) { showContextMenu(r.left, r.bottom + 4, tabItems); break; }
        showContextMenu(r.left, r.bottom + 4, [
          ...tabItems,
          null,
          { label: I18n.t('commands.split-right'), action: () => {
            splitLeaf(state.workspace, leafId, 'horizontal');
            renderWorkspaceTree();
            requestSaveWorkspace();
          } },
          { label: I18n.t('commands.split-down'), action: () => {
            splitLeaf(state.workspace, leafId, 'vertical');
            renderWorkspaceTree();
            requestSaveWorkspace();
          } },
          null,
          ...(typeof canPopOut === 'function' && canPopOut(activeTab) ? [
            { label: I18n.t('menu.move_new_window'), action: () => popOutTab(leafId, tabId) },
          ] : []),
          {
            label: activeTab && activeTab.pinned ? I18n.t('menu.unpin') : I18n.t('menu.pin'),
            action: () => { togglePinTab(state.workspace, leafId, tabId); requestSaveWorkspace(); },
          },
          // The file's history: local snapshots, and its synced versions
          // when the vault syncs.
          ...(activeTab && activeTab.path ? [
            null,
            { label: I18n.t('history.open'), action: () => { if (typeof openFileRecovery === 'function') openFileRecovery(activeTab.path); } },
          ] : []),
          ...(activeTab && activeTab.type === 'md' && activeTab.path ? [
            null,
            { label: I18n.t('file_tree.export_note'), action: () => openExportModal({ scope: 'single-note', scopePath: activeTab.path }) },
            { label: I18n.t('file_tree.export_pdf'), action: () => { if (typeof exportNoteToPdf === 'function') exportNoteToPdf(activeTab.path); } },
          ] : []),
          ...(activeTab && activeTab.path && typeof isPublishEnabled === 'function' && isPublishEnabled() ? [
            null,
            { label: I18n.t('publish.action_publish_file'), action: () => publishCurrentFile(activeTab.path) },
          ] : []),
        ]);
      }
      break;

    // ── Split/close-pane commands (EH-0013 §6) — also reachable via the
    // .tab-split header button and hotkeys (hotkeys.js DEFAULT_HOTKEYS).
    case 'split-right':
    case 'split-down': {
      const leafEl = btn ? btn.closest('.workspace-leaf') : null;
      const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
      splitLeaf(state.workspace, leafId, action === 'split-right' ? 'horizontal' : 'vertical');
      renderWorkspaceTree();
      requestSaveWorkspace();
      break;
    }

    case 'close-pane': {
      const leafId = _activeLeaf().id;
      closeWhenSaved(leafId, () => true, () => {
        closeLeaf(state.workspace, leafId);
        // closeLeaf always structurally replaces/removes the leaf, so unmount
        // its CM6 instance unconditionally (unmountEditor is a no-op if there
        // was none) — otherwise it leaks in editorHandles forever.
        unmountEditor(leafId);
        disposeGraphLeaf(leafId); // drop any graph state for the closed pane
        if (typeof disposeCanvasLeaf === 'function') disposeCanvasLeaf(leafId);
        if (typeof disposeWebViewerLeaf === 'function') disposeWebViewerLeaf(leafId);
        renderWorkspaceTree();
        requestSaveWorkspace();
      });
      break;
    }

    // ── Error / confirm-delete dialog buttons (moved off inline onclick so a
    //    strict CSP with script-src 'self' can drop 'unsafe-inline').
    case 'close-error-dialog':
      closeErrorDialog();
      break;

    case 'confirm-delete-cancel':
      confirmDeleteCancel();
      break;

    case 'confirm-delete-accept':
      confirmDeleteAccept();
      break;

    case 'publish-view-changes':
      if (typeof openPublishModal === 'function') openPublishModal();
      break;

    case 'publish-current-file':
      if (typeof publishCurrentFile === 'function') publishCurrentFile();
      break;

    case 'publish-open-live':
      if (typeof openCurrentFileInPublishedSite === 'function') openCurrentFileInPublishedSite();
      break;

    case 'close-update-dialog':
      if (typeof closeUpdateDialog === 'function') closeUpdateDialog();
      break;

    case 'confirm-install-update':
      if (typeof confirmInstallUpdate === 'function') confirmInstallUpdate();
      break;

    case 'open-exporter':
      if (typeof openExportModal === 'function') openExportModal({ scope: 'vault' });
      break;

    case 'export-current-note': {
      const tab = typeof _activeTab === 'function' ? _activeTab() : null;
      if (!tab || tab.type !== 'md' || !tab.path) {
        showToast(I18n.t('pdf.no_active_note'));
      } else if (typeof openExportModal === 'function') {
        openExportModal({ scope: 'single-note', scopePath: tab.path });
      }
      break;
    }

    case 'export-pdf':
      if (typeof exportNoteToPdf === 'function') exportNoteToPdf();
      break;

    default:
      // Commands split into actions_extra.js (font size, view modes, merge).
      if (typeof handleExtraAction === 'function' && handleExtraAction(action, btn)) break;
      if (window.__pluginApp?.commands?._map?.[action]) {
        window.__pluginApp.commands.executeCommandById(action);
      }
      break;
  }
}
