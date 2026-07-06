/* ═══════════════════════════════════════════════════════
   JASPER UI — actions.js
   Central data-action dispatcher.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Central action handler ──────────────────────────────
function handleAction(action, btn) {
  switch (action) {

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

    // ── Ribbon actions
    case 'create-new-note':
      openNewNoteModal();
      break;

    case 'open-quick-switcher':
      openQuickSwitcher();
      break;

    case 'open-graph-view': {
      // Graph view opens as a new tab
      const leaf = _activeLeaf();
      const existing = leaf.tabs.find(t => t.type === 'graph');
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
        })
        .catch(e => {
          if (e && e.code === 'AlreadyExists') openCanvas(fileName);
          else showToast(`Create failed: ${e && (e.message || e.code) || e}`);
        });
      break;
    }

    case 'open-daily-note': {
      const today = new Date().toISOString().slice(0,10);
      const noteName = `Daily Note ${today}.md`;
      const displayName = `Daily Note ${today}`;
      createAndOpenNote(noteName, displayName);
      break;
    }

    case 'open-command-palette':
      openCommandPalette();
      break;

    case 'show-toast': {
      const msgKey = btn?.dataset?.msg;
      showToast(msgKey ? I18n.t(msgKey) : 'Action triggered');
      break;
    }

    // ── Reading view toggle
    case 'toggle-reading-view':
      toggleReadingView();
      break;

    // ── Settings
    case 'open-settings':
      openSettings();
      break;
    case 'close-settings':
      closeSettings();
      break;

    // ── Hotkey-bound commands wired up by §7 (EH-0016)
    case 'close-tab':
      closeActiveTab();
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
        showContextMenu(r.left, r.bottom + 4, [
          { label: 'Close', action: () => {
            closeTabInLeaf(state.workspace, leafId, tabId);
            _afterTreeMutation(leafId);
            requestSaveWorkspace();
          } },
          { label: 'Close others', action: () => {
            closeOtherTabs(state.workspace, leafId, tabId);
            renderTabs(leafId);
            renderEditorForActiveTab(leafId);
            requestSaveWorkspace();
          } },
          { label: 'Close all', action: () => {
            closeAllTabsInLeaf(state.workspace, leafId);
            _afterTreeMutation(leafId);
            requestSaveWorkspace();
          } },
          null,
          { label: 'Split right', action: () => {
            splitLeaf(state.workspace, leafId, 'horizontal');
            renderWorkspaceTree();
            requestSaveWorkspace();
          } },
          { label: 'Split down', action: () => {
            splitLeaf(state.workspace, leafId, 'vertical');
            renderWorkspaceTree();
            requestSaveWorkspace();
          } },
          null,
          { label: 'Move to new window', action: () => showToast('Floating windows are not yet supported.') },
          {
            label: activeTab && activeTab.pinned ? 'Unpin' : 'Pin',
            action: () => { togglePinTab(state.workspace, leafId, tabId); requestSaveWorkspace(); },
          },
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
      closeLeaf(state.workspace, leafId);
      // closeLeaf always structurally replaces/removes the leaf, so unmount
      // its CM6 instance unconditionally (unmountEditor is a no-op if there
      // was none) — otherwise it leaks in editorHandles forever.
      unmountEditor(leafId);
      disposeGraphLeaf(leafId); // drop any graph state for the closed pane
      renderWorkspaceTree();
      requestSaveWorkspace();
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
  }
}
