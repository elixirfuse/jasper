/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_common.js
   Toast, context menu, error dialogs, confirm-delete dialog,
   and custom tooltips.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Toast ─────────────────────────────────────────────────
let toastTimer = null;
function showToast(msg, durationMs = 2500) {
  const toast = $('toast');
  if (!toast) return;
  toast.textContent = msg;
  toast.classList.add('show');
  clearTimeout(toastTimer);
  if (durationMs !== 0) {
    const delay = typeof durationMs === 'number' && durationMs > 0 ? durationMs : 2500;
    toastTimer = setTimeout(() => toast.classList.remove('show'), delay);
  }
}

// ── Context menu ──────────────────────────────────────────
// `items[].label` and `items[].shortcut` are escaped HERE, at the sink — pass
// RAW (unescaped) text. Escaping at the sink means a menu can gain a
// vault-derived label (a file or tag name) without every caller having to
// remember `_escapeHtml`.
// `items[].checked` marks an entry that is on (plugin menus: MenuItem.setChecked).
// opts.onHide (optional) is called once when THIS menu goes away: dismissed,
// an item picked, or replaced by another showContextMenu call. The plugin Menu
// shim uses it for Menu.onHide.
let _contextMenuOnHide = null;
function _fireContextMenuOnHide() {
  const cb = _contextMenuOnHide;
  _contextMenuOnHide = null;
  if (typeof cb !== 'function') return;
  try { cb(); } catch (err) { console.error('[context-menu] onHide callback failed:', err); }
}

let _contextMenuPrevFocus = null;
let _ctxMenuKeyBound = false;

function _bindContextMenuKeyboard(menu) {
  if (_ctxMenuKeyBound || !menu) return;
  _ctxMenuKeyBound = true;
  menu.addEventListener('keydown', e => {
    const enabled = Array.from(menu.querySelectorAll('.context-menu-item:not(:disabled)'));
    const idx = enabled.indexOf(document.activeElement);
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (enabled.length) enabled[(idx + 1) % enabled.length].focus({ preventScroll: true });
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (enabled.length) enabled[(idx <= 0 ? enabled.length : idx) - 1].focus({ preventScroll: true });
    } else if (e.key === 'Home') {
      e.preventDefault();
      enabled[0]?.focus({ preventScroll: true });
    } else if (e.key === 'End') {
      e.preventDefault();
      enabled[enabled.length - 1]?.focus({ preventScroll: true });
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      hideContextMenu();
    } else if (e.key === 'Tab') {
      hideContextMenu();
    }
  });
}

function showContextMenu(x, y, items, opts) {
  const menu = $('context-menu');
  if (!menu) return;
  _bindContextMenuKeyboard(menu);
  _fireContextMenuOnHide(); // the menu being replaced has closed
  _contextMenuPrevFocus = (document.activeElement && !menu.contains(document.activeElement))
    ? document.activeElement
    : _contextMenuPrevFocus;
  _contextMenuOnHide = (opts && typeof opts.onHide === 'function') ? opts.onHide : null;
  menu.innerHTML = '';

  items.forEach(item => {
    if (!item) {
      const sep = document.createElement('div');
      sep.className = 'context-menu-separator';
      sep.setAttribute('role', 'separator');
      menu.appendChild(sep);
    } else {
      const el = document.createElement('button');
      el.type = 'button';
      el.setAttribute('role', 'menuitem');
      el.className = 'context-menu-item' + (item.danger ? ' danger' : '') + (item.disabled ? ' disabled' : '');
      const label = _escapeHtml(item.label);
      const shortcut = item.shortcut ? _escapeHtml(item.shortcut) : '';
      const check = item.checked
        ? '<svg class="context-menu-check" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>'
        : '';
      el.innerHTML = `<span>${label}</span>${shortcut ? `<span class="context-menu-shortcut">${shortcut}</span>` : ''}${check}`;
      if (item.checked) {
        el.setAttribute('role', 'menuitemcheckbox');
        el.setAttribute('aria-checked', 'true');
      }
      if (item.disabled) {
        el.disabled = true;
        el.setAttribute('aria-disabled', 'true');
      } else {
        el.addEventListener('click', () => { item.action?.(); hideContextMenu(); });
      }
      menu.appendChild(el);
    }
  });

  menu.classList.remove('hidden');
  const rect = menu.getBoundingClientRect();
  const vw = window.innerWidth, vh = window.innerHeight;
  menu.style.left = Math.max(8, Math.min(x, vw - rect.width - 8)) + 'px';
  menu.style.top  = Math.max(8, Math.min(y, vh - rect.height - 8)) + 'px';
  menu.querySelector('.context-menu-item:not(:disabled)')?.focus({ preventScroll: true });
}

// Make sure hideContextMenu is globally accessible
function hideContextMenu() {
  const menu = $('context-menu');
  const wasInside = menu && menu.contains(document.activeElement);
  if (menu) menu.classList.add('hidden');
  _fireContextMenuOnHide();
  const prev = _contextMenuPrevFocus;
  _contextMenuPrevFocus = null;
  if (wasInside && prev && prev.isConnected && typeof prev.focus === 'function') {
    prev.focus({ preventScroll: true });
  }
}

// ── Error dialog (EH-0012) ────────────────────────────────
// Show a small blocking error dialog with a single OK button.
// Used for errors that a transient toast would not make obvious
// (NoVault, OutsideVault, InvalidPath).
function showErrorDialog(msg) {
  const el = $('error-dialog-message');
  if (el) el.textContent = msg;
  $('error-dialog')?.classList.remove('hidden');
}

function closeErrorDialog() {
  $('error-dialog')?.classList.add('hidden');
}

// ── Confirm-delete dialog (EH-0012) ──────────────────────
// Returns a Promise<boolean>: true if the user confirmed, false if cancelled.
// The `name` param is the vault-relative path shown in the prompt.
// Dialog element must exist in HTML (#confirm-delete-dialog).
let _confirmDeleteResolve = null;

function showConfirmDeleteDialog(name) {
  const label = $('confirm-delete-name');
  if (label) label.textContent = name;

  const msgEl = document.querySelector('#confirm-delete-dialog .confirm-dialog-message');
  const subEl = document.querySelector('#confirm-delete-dialog .confirm-dialog-sub');
  
  if (msgEl) {
    msgEl.innerHTML = I18n.t('dialog.confirm_delete', { name: `<strong id="confirm-delete-name">${_escapeHtml(name)}</strong>` });
  }
  if (subEl) {
    const mode = (state.vaultConfig && state.vaultConfig.delete_mode) || 'system';
    if (mode === 'permanent') {
      subEl.setAttribute('data-i18n-text', 'dialog.confirm_delete_sub_permanent');
      subEl.textContent = I18n.t('dialog.confirm_delete_sub_permanent');
    } else {
      subEl.setAttribute('data-i18n-text', 'dialog.confirm_delete_sub_trash');
      subEl.textContent = I18n.t('dialog.confirm_delete_sub_trash');
    }
  }

  $('confirm-delete-dialog')?.classList.remove('hidden');
  return new Promise(resolve => {
    _confirmDeleteResolve = resolve;
  });
}

function _resolveConfirmDelete(confirmed) {
  $('confirm-delete-dialog')?.classList.add('hidden');
  if (_confirmDeleteResolve) {
    _confirmDeleteResolve(confirmed);
    _confirmDeleteResolve = null;
  }
}

// Called by the "Delete" button in the confirm-delete dialog.
function confirmDeleteAccept() {
  _resolveConfirmDelete(true);
}

// Called by the "Cancel" button in the confirm-delete dialog.
function confirmDeleteCancel() {
  _resolveConfirmDelete(false);
}

// ── Text prompt ───────────────────────────────────────────
// In-app stand-in for window.prompt, which returns null without showing
// anything in the macOS webview. Resolves to the text, or null when cancelled.
let _promptDialogFinish = null;

function cancelPromptDialog() {
  if (_promptDialogFinish) _promptDialogFinish(null);
}

function showPromptDialog(message, defaultValue = '') {
  cancelPromptDialog(); // a second prompt replaces the first
  const modal = $('prompt-dialog');
  const input = $('prompt-dialog-input');
  $('prompt-dialog-message').textContent = message;
  input.value = defaultValue;
  modal.classList.remove('hidden');
  input.focus();
  input.select();

  return new Promise(resolve => {
    const finish = value => {
      _promptDialogFinish = null;
      modal.classList.add('hidden');
      resolve(value);
    };
    _promptDialogFinish = finish;
    $('prompt-dialog-ok').onclick = () => finish(input.value);
    $('prompt-dialog-cancel').onclick = () => finish(null);
    modal.onclick = e => { if (e.target === modal) finish(null); };
    input.onkeydown = e => {
      // Enter that commits an IME composition is not a submit.
      if (e.key !== 'Enter' || e.isComposing || e.keyCode === 229) return;
      e.preventDefault();
      finish(input.value);
    };
  });
}

// ── Rename: update links? ─────────────────────────────────
// Settings > Files and links > Automatically update internal links. On:
// rewrite without asking. Off (the default, as in Obsidian): ask, but for a
// file only when something actually links to it. Folder renames always ask
// (backlinks are per file), and so do attachments: the backlink index holds
// notes and canvases only, so its 0 says nothing about an image. A failed
// backlink lookup asks rather than guessing.
async function _shouldUpdateLinksOnRename(rel, newRel, isFolder) {
  const cfg = (typeof state !== 'undefined' && state.vaultConfig) || {};
  if (cfg.auto_update_links === true) return true;
  const name = rel.split('/').pop();
  if (isFolder) return window.confirm(I18n.t('dialog.update_links_prompt_folder', { name }));
  let count = null;
  if (/\.(md|canvas)$/i.test(rel)) {
    try {
      const hits = await api.getBacklinks(rel, false);
      count = new Set((hits || []).map(h => h.source_path)).size;
    } catch (_) { /* unknown: ask */ }
  }
  // Nothing links here, so only the note's own links can change, and they only
  // break when it leaves its folder.
  if (count === 0) return rel.split('/').slice(0, -1).join('/') !== newRel.split('/').slice(0, -1).join('/');
  return window.confirm(I18n.t('dialog.update_links_prompt', { name, count: count == null ? '?' : count }));
}

// ── Tooltip ───────────────────────────────────────────────
// Custom tooltip that replaces native browser tooltips. The browser shows its
// own native tooltip for any element with a `title` attribute, which clashes
// with our custom one (double tooltip) and can clip off-screen near the left
// edge. We temporarily strip `title` on hover so only our custom tooltip
// appears, and restore it on mouseout so screen readers / aria still see it.
function setupTooltips() {
  const tip = $('tooltip');
  if (!tip) return;
  let timer;
  let _activeEl = null;

  function _restoreTitle() {
    if (!_activeEl) return;
    const saved = _activeEl.getAttribute('data-tooltip-title');
    // A title set while hovering is newer than the saved one: keep it.
    if (saved && !_activeEl.hasAttribute('title')) _activeEl.setAttribute('title', saved);
    _activeEl.removeAttribute('data-tooltip-title');
    _activeEl = null;
  }

  function _showTooltipFor(el, delayMs) {
    if (!el || el !== _activeEl) _restoreTitle();
    if (!el) return;
    const title = el.getAttribute('title');
    if (!title) return;

    // Suppress the native browser tooltip by removing the title attribute
    // while our custom tooltip is showing.
    el.setAttribute('data-tooltip-title', title);
    el.removeAttribute('title');
    _activeEl = el;

    clearTimeout(timer);
    timer = setTimeout(() => {
      tip.textContent = title;
      tip.classList.remove('hidden');
      const r = el.getBoundingClientRect();
      const EDGE_MARGIN = 8;
      // Extra inward nudge applied on top of the edge margin so a clamped
      // tooltip clears the rail/edge instead of sitting flush against it
      // (e.g. left-rail icons whose tooltip would otherwise touch the rail).
      const EDGE_NUDGE = 4;
      // Batch all layout reads before any writes to avoid forced reflow
      // (writing style.left then reading offsetHeight triggers synchronous
      // layout).
      const tipWidth = tip.offsetWidth;
      const tipHeight = tip.offsetHeight;
      const rawLeft = r.left + r.width / 2 - tipWidth / 2;
      const maxLeft = window.innerWidth - tipWidth - EDGE_MARGIN;
      let left = Math.min(Math.max(rawLeft, EDGE_MARGIN), Math.max(maxLeft, EDGE_MARGIN));
      if (left !== rawLeft) {
        left += rawLeft < left ? EDGE_NUDGE : -EDGE_NUDGE;
        left = Math.min(Math.max(left, EDGE_MARGIN), Math.max(maxLeft, EDGE_MARGIN));
      }
      tip.style.left = left + 'px';
      // Flip above the element when there isn't room below (e.g. bottom toolbar
      // icons), otherwise the tooltip would render off the bottom of the window.
      const top = r.bottom + tipHeight + 6 > window.innerHeight
        ? r.top - tipHeight - 6
        : r.bottom + 6;
      tip.style.top = Math.max(top, 8) + 'px';
    }, delayMs);
  }

  function _hideTooltip() {
    clearTimeout(timer);
    tip.classList.add('hidden');
    _restoreTitle();
  }

  document.addEventListener('mouseover', e => {
    _showTooltipFor(e.target.closest('[title]'), 600);
  });

  document.addEventListener('mouseout', _hideTooltip);

  document.addEventListener('focusin', e => {
    if (e.target && typeof e.target.matches === 'function' && e.target.matches(':focus-visible')) {
      _showTooltipFor(e.target.closest('[title]'), 400);
    }
  });

  document.addEventListener('focusout', _hideTooltip);

  document.addEventListener('keydown', e => {
    if (e.key === 'Escape') _hideTooltip();
  });
}
