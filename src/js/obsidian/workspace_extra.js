/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/workspace_extra.js
   Part of the Obsidian API shim: the Workspace and App members the most used
   plugins call beyond the documented core (splitting by direction, unpinned
   leaves, link menus, saving the layout). Loads after obsidian/app.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Only these reach the system browser from a plugin's link menu. An anchor
// click with `javascript:` would run in the app itself.
const _MENU_URL_SCHEMES = new Set(['http:', 'https:', 'mailto:']);

function _opensExternally(url) {
  try { return _MENU_URL_SCHEMES.has(new URL(String(url)).protocol); } catch (_) { return false; }
}

Object.defineProperties(Workspace.prototype, Object.getOwnPropertyDescriptors({
  // direction: Obsidian's. 'vertical' (the default) puts the new pane to the
  // right, 'horizontal' puts it below.
  splitActiveLeaf(direction) {
    return this.getLeaf('split', direction);
  },
  createLeafBySplit(leaf, direction, before) {
    if (leaf?._side) return leaf._side === 'left' ? this.getLeftLeaf(true) : this.getRightLeaf(true);
    return window._splitRootLeaf?.(leaf?._jasperLeafId, direction, !!before) || this.getLeaf('split', direction);
  },
  // Jasper's pop-out windows run no plugins, so the leaf opens as a tab here,
  // as getLeaf('window') does.
  openPopoutLeaf() {
    return this.getLeaf('tab');
  },
  // The active leaf, or when it is pinned another pane that is not, or a new
  // tab. Obsidian prefers the most recently used one; Jasper keeps no order.
  getUnpinnedLeaf(focus) {
    const active = this.activeLeaf;
    if (!active?.pinned) return active;
    let other = null;
    this.iterateRootLeaves(leaf => { if (!other && !leaf.pinned && leaf.view?.navigation !== false) other = leaf; });
    if (!other) return window._getLeaf('tab');
    if (focus !== false) this.setActiveLeaf(other);
    return other;
  },
  async ensureSideLeaf(type, side, options = {}) {
    const { active, split, reveal = true, state: viewState } = options;
    const leaf = this.getLeavesOfType(type)[0]
      || (side === 'left' ? this.getLeftLeaf(split) : this.getRightLeaf(split));
    if (viewState || leaf.getViewState().type !== type) {
      await leaf.setViewState({ type, state: viewState || {}, active: !!(reveal || active) });
    }
    if (reveal || active) this.revealLeaf(leaf);
    return leaf;
  },
  // Obsidian's debounced save: call it to save soon, `.run()` to save now.
  // cancel() leaves the timer alone: Jasper's own pending save shares it.
  get requestSaveLayout() {
    if (!this._requestSaveLayout) {
      const request = () => { if (typeof requestSaveWorkspace === 'function') requestSaveWorkspace(); return request; };
      request.run = () => (typeof flushWorkspaceNow === 'function' ? flushWorkspaceNow() : Promise.resolve());
      request.cancel = () => request;
      this._requestSaveLayout = request;
    }
    return this._requestSaveLayout;
  },
  // Always empty: a plugin cannot see Jasper's pop-out windows.
  get floatingSplit() {
    return (this._floatingSplit ||= {
      id: 'floating', type: 'floating', children: [], doc: document, win: window,
      getRoot() { return this; }, getContainer() { return this; },
    });
  },
  // Adds the entries Obsidian shows for an internal link. False without a link.
  handleLinkContextMenu(menu, linktext, sourcePath, leaf) {
    if (!menu || !linktext) return false;
    const from = sourcePath || '';
    const entry = (key, icon, where) => menu.addItem(item => item.setSection('open')
      .setTitle(I18n.t(key)).setIcon(icon).onClick(() => this.openLinkText(linktext, from, where)));
    entry('menu.open_new_tab', 'lucide-file-plus', 'tab');
    entry('menu.open_right', 'lucide-separator-vertical', 'split');
    const file = this._app?.metadataCache?.getFirstLinkpathDest?.(parseLinktext(String(linktext)).path, from);
    if (file) this.trigger('file-menu', menu, file, 'link-context-menu', leaf);
    return true;
  },
  handleExternalLinkContextMenu(menu, url) {
    if (!menu || !url) return false;
    menu.addItem(item => item.setSection('open').setTitle(I18n.t('webviewer.copy_url')).setIcon('lucide-copy')
      .onClick(() => navigator.clipboard?.writeText(String(url))));
    if (_opensExternally(url)) {
      menu.addItem(item => item.setSection('open').setTitle(I18n.t('webviewer.open_external')).setIcon('lucide-globe')
        .onClick(() => {
          const a = document.createElement('a'); // goes through the navigation policy
          a.href = url;
          a.rel = 'noopener noreferrer';
          a.click();
        }));
    }
    this.trigger('url-menu', menu, url);
    return true;
  },
}));

Object.defineProperties(App.prototype, Object.getOwnPropertyDescriptors({
  // A link to a note, in the form Obsidian copies. Jasper opens these when
  // clicked inside the app.
  getObsidianUrl(file) {
    const path = String(file?.path || '').replace(/\.md$/i, '');
    return `obsidian://open?vault=${encodeURIComponent(this.vault.getName?.() || this.vaultName)}&file=${encodeURIComponent(path)}`;
  },
  // Homepage wraps this so its page opens after an update. Jasper has no
  // release notes tab.
  async showReleaseNotes() {},
}));
