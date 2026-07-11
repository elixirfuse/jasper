/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_common.js
   Toast, context menu, error dialogs, confirm-delete dialog,
   and custom tooltips.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Toast ─────────────────────────────────────────────────
let toastTimer = null;
function showToast(msg) {
  const toast = $('toast');
  if (!toast) return;
  toast.textContent = msg;
  toast.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.remove('show'), 2500);
}

// ── Context menu ──────────────────────────────────────────
function showContextMenu(x, y, items) {
  const menu = $('context-menu');
  if (!menu) return;
  menu.innerHTML = '';

  items.forEach(item => {
    if (!item) {
      const sep = document.createElement('div');
      sep.className = 'context-menu-separator';
      menu.appendChild(sep);
    } else {
      const el = document.createElement('div');
      el.className = 'context-menu-item' + (item.danger ? ' danger' : '');
      el.innerHTML = `<span>${item.label}</span>${item.shortcut ? `<span class="context-menu-shortcut">${item.shortcut}</span>` : ''}`;
      el.addEventListener('click', () => { item.action?.(); hideContextMenu(); });
      menu.appendChild(el);
    }
  });

  menu.classList.remove('hidden');
  const rect = menu.getBoundingClientRect();
  const vw = window.innerWidth, vh = window.innerHeight;
  menu.style.left = Math.min(x, vw - rect.width - 8) + 'px';
  menu.style.top  = Math.min(y, vh - rect.height - 8) + 'px';
}

// Make sure hideContextMenu is globally accessible
function hideContextMenu() {
  const menu = $('context-menu');
  if (menu) menu.classList.add('hidden');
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
    const mode = (state.vaultConfig && state.vaultConfig.delete_mode) || 'trash';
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
    if (saved) {
      _activeEl.setAttribute('title', saved);
      _activeEl.removeAttribute('data-tooltip-title');
    }
    _activeEl = null;
  }

  document.addEventListener('mouseover', e => {
    const el = e.target.closest('[title]');
    // If the cursor moved directly from one [title] element to another
    // (no mouseout in between), restore the old element's title first.
    if (!el || el !== _activeEl) _restoreTitle();
    if (!el) return;
    const title = el.getAttribute('title');
    if (!title) return;

    // Suppress the native browser tooltip by removing the title attribute
    // while our custom tooltip is showing.
    el.setAttribute('data-tooltip-title', title);
    el.removeAttribute('title');
    _activeEl = el;

    timer = setTimeout(() => {
      tip.textContent = title;
      tip.classList.remove('hidden');
      const r = el.getBoundingClientRect();
      tip.style.left = r.left + r.width / 2 - tip.offsetWidth / 2 + 'px';
      tip.style.top  = r.bottom + 6 + 'px';
    }, 600);
  });

  document.addEventListener('mouseout', e => {
    clearTimeout(timer);
    tip.classList.add('hidden');
    _restoreTitle();
  });
}
