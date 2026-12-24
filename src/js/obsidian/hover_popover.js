/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/hover_popover.js
   Part of the Obsidian API shim: HoverPopover, and the note preview Obsidian
   shows when a plugin triggers `hover-link` for a link in its own view.
   Loads after obsidian.js; the preview itself is ui/page_preview.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

const PopoverState = Object.freeze({ Showing: 0, Shown: 1, Hiding: 2, Hidden: 3 });

const _POPOVER_HIDE_DELAY_MS = 300;

// A box next to `targetEl` that stays while the pointer is on either. The
// plugin fills `hoverEl`. `parent.hoverPopover` is the one that is open.
class HoverPopover extends Component {
  constructor(parent, targetEl, waitTime = 300, staticPos = null) {
    super();
    this.parent = parent || null;
    this.targetEl = targetEl || null;
    this.staticPos = staticPos;
    this.state = PopoverState.Showing;
    this.hoverEl = document.createElement('div');
    // page-preview: Jasper's popover look, and it marks the content as not
    // allowed to run app commands (core/events.js).
    this.hoverEl.className = 'page-preview popover hover-popover';
    if (parent) {
      if (parent.hoverPopover && parent.hoverPopover !== this) parent.hoverPopover.hide?.();
      parent.hoverPopover = this;
    }
    this._leave = () => this._scheduleHide();
    this._enter = () => this._keep();
    for (const el of [this.targetEl, this.hoverEl]) {
      el?.addEventListener('mouseleave', this._leave);
      el?.addEventListener('mouseenter', this._enter);
    }
    this._timer = setTimeout(() => this.show(), waitTime ?? 300);
  }
  get containerEl() { return this.hoverEl; }
  _keep() {
    if (this.state === PopoverState.Hiding) {
      clearTimeout(this._timer);
      this.state = PopoverState.Shown;
    }
  }
  _scheduleHide() {
    if (this.state === PopoverState.Hidden) return;
    clearTimeout(this._timer);
    if (this.state === PopoverState.Showing) { this.hide(); return; }
    this.state = PopoverState.Hiding;
    this._timer = setTimeout(() => this.hide(), _POPOVER_HIDE_DELAY_MS);
  }
  show() {
    if (this.state !== PopoverState.Showing) return;
    if (this.targetEl && !this.targetEl.isConnected) { this.hide(); return; }
    this.state = PopoverState.Shown;
    document.body.appendChild(this.hoverEl);
    this.position();
    this.load();
  }
  position() {
    if (this.staticPos) {
      this.hoverEl.style.left = `${this.staticPos.x}px`;
      this.hoverEl.style.top = `${this.staticPos.y}px`;
    } else if (this.targetEl && typeof _positionPreview === 'function') {
      _positionPreview(this.hoverEl, this.targetEl);
    }
  }
  hide() {
    if (this.state === PopoverState.Hidden) return;
    clearTimeout(this._timer);
    this.state = PopoverState.Hidden;
    for (const el of [this.targetEl, this.hoverEl]) {
      el?.removeEventListener('mouseleave', this._leave);
      el?.removeEventListener('mouseenter', this._enter);
    }
    this.hoverEl.remove();
    this.unload();
    if (this.parent?.hoverPopover === this) this.parent.hoverPopover = null;
  }
}

// ── hover-link ────────────────────────────────────────────────────────

// Jasper's own page preview, as the popover object the plugin reads off its
// hoverParent. The preview stack closes it, links inside it included.
class _NotePreviewPopover extends HoverPopover {
  constructor(parent, targetEl, link) {
    super(parent, targetEl, 300);
    this._link = link;
  }
  show() {
    if (this.state !== PopoverState.Showing) return;
    if (!this.targetEl.isConnected) { this.hide(); return; }
    this.state = PopoverState.Shown;
    openPagePreview(this.targetEl, this._link, (entry) => {
      if (this.state === PopoverState.Hidden) { closePagePreviews(_previewStack.indexOf(entry)); return; }
      this.hoverEl = entry.el;
      this._entry = entry;
      entry.onClose = () => { this._entry = null; this.hide(); };
      this.load();
    });
  }
  // The stack keeps the box while the pointer is in it or in one it opened.
  _scheduleHide() {
    if (this._entry) _scheduleHidePreviews();
    else this.hide();
  }
  hide() {
    const entry = this._entry;
    this._entry = null;
    if (entry) {
      entry.onClose = null;
      closePagePreviews(_previewStack.indexOf(entry));
    }
    super.hide();
  }
}

// Obsidian asks for Mod+hover unless the source says otherwise. 'preview', the
// reading view, does not; a plugin's own source sets `defaultMod`.
function _hoverNeedsMod(workspace, source) {
  if (source === 'preview') return false;
  return workspace.hoverLinkSources.find(s => s.source === source)?.info?.defaultMod !== false;
}

const _HOVER_MOD_WAIT_MS = 2000;

function _onHoverLink(app, info) {
  const { event, source, hoverParent, targetEl, linktext, sourcePath } = info || {};
  if (!(targetEl instanceof Element) || !linktext || !_pagePreviewEnabled()) return;
  const open = hoverParent?.hoverPopover;
  if (open && open.targetEl === targetEl && open.state !== PopoverState.Hidden) return; // mouseover repeats
  const { path, subpath } = parseLinktext(String(linktext));
  const file = app.metadataCache.getFirstLinkpathDest(path, sourcePath || '');
  const link = { target: file?.path || path, subpath: String(subpath || '').replace(/^#/, '') };
  if (!link.target) return;
  const openIt = () => new _NotePreviewPopover(hoverParent, targetEl, link);
  if (!_hoverNeedsMod(app.workspace, source) || event?.metaKey || event?.ctrlKey) { openIt(); return; }
  // The key may come after the pointer.
  if (targetEl._jasperHoverWait) return;
  const stop = () => {
    clearTimeout(timer);
    targetEl._jasperHoverWait = false;
    document.removeEventListener('keydown', onKey);
    targetEl.removeEventListener('mouseleave', stop);
  };
  const onKey = (e) => {
    if (e.key !== 'Meta' && e.key !== 'Control') return;
    stop();
    openIt();
  };
  targetEl._jasperHoverWait = true;
  document.addEventListener('keydown', onKey);
  targetEl.addEventListener('mouseleave', stop);
  const timer = setTimeout(stop, _HOVER_MOD_WAIT_MS);
}

// Every App listens to its own workspace.
window._listenForHoverLinks = (app) => app.workspace.on('hover-link', info => _onHoverLink(app, info));

Object.assign(window.__obsidianModule, { HoverPopover, PopoverState });
