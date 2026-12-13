/* ═══════════════════════════════════════════════════════
   JASPER UI — deep_link.js
   `jasper://` deep links (Obsidian URI parity): open / new / search.

   The backend (deep_link.rs + commands/deep_link.rs) parses and validates
   every link and resolves `vault=`; this file only acts on the resulting
   `cli://deep-link` payload { action, vault_id, file, subpath, content,
   mode, silent, query }. Payloads arrive through the shared CLI dispatcher
   (_dispatchCliEvent, listeners.js) from two sources:
     - OS-delivered links (queued/emitted like OS file opens, external_open.js)
     - in-app clicks on jasper:// / obsidian:// anchors (setupDeepLinkClicks)

   Writes: `new` never overwrites. append / prepend / overwrite on an
   EXISTING note need an explicit in-app confirmation, because any web page
   (or a synced note's link) can carry such a link.

   Load order: after listeners.js, external_open.js, file_recovery.js
   (_refreshOpenTabsFor, guarded) and sidebar_views_content.js
   (_parseOutline, guarded). Everything is resolved at call time.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _DEEP_LINK_HREF_RE = /^\s*(jasper|obsidian):/i;

function _isDeepLinkHref(href) {
  return typeof href === 'string' && _DEEP_LINK_HREF_RE.test(href);
}

// Pure: 1-based line of the heading matching `subpath` (case-insensitive),
// or undefined. Exposed for headless tests.
function _deepLinkHeadingLine(text, subpath) {
  if (!subpath || typeof _parseOutline !== 'function') return undefined;
  const want = String(subpath).trim().toLowerCase();
  const hit = _parseOutline(text || '').find(h => h.text.trim().toLowerCase() === want);
  return hit ? hit.line : undefined;
}

// Pure: apply a write mode to existing note text. Prepend goes after a
// leading YAML frontmatter block so properties stay first.
function _applyDeepLinkWrite(existing, content, mode) {
  const old = existing || '';
  const add = content || '';
  if (mode === 'overwrite') return add;
  if (mode === 'prepend') {
    const fm = /^---\r?\n[\s\S]*?\r?\n(?:---|\.\.\.)\s*(?:\r?\n|$)/.exec(old);
    const head = fm ? fm[0] : '';
    const body = old.slice(head.length);
    const sep = add && body && !add.endsWith('\n') ? '\n' : '';
    return head + add + sep + body;
  }
  const sep = old && add && !old.endsWith('\n') ? '\n' : '';
  return old + sep + add;
}

// Pure: "X.md" -> "X 1.md" for the i-th collision.
function _deepLinkSuffixed(rel, i) {
  return i ? rel.replace(/\.md$/i, ` ${i}.md`) : rel;
}

function _deepLinkFail(err) {
  const detail = err && (err.message || err.code) ? `: ${err.message || err.code}` : (typeof err === 'string' ? `: ${err}` : '');
  showToast(`${I18n.t('deep_link.failed')}${detail}`);
}

async function _openDeepLinkTarget(rel, subpath) {
  let line;
  if (subpath) {
    try { line = _deepLinkHeadingLine(await api.readFile(rel), subpath); } catch (_) { line = undefined; }
  }
  openFileInEditor(displayName(rel), rel, line);
}

// Two-button confirm built on demand (textContent only: rel and the mode
// label come from an untrusted link).
function _deepLinkConfirmWrite(rel, mode) {
  return new Promise(resolve => {
    let el = document.getElementById('deep-link-confirm');
    if (el) el.remove();
    el = document.createElement('div');
    el.className = 'modal-overlay';
    el.id = 'deep-link-confirm';
    el.setAttribute('role', 'dialog');
    el.setAttribute('aria-modal', 'true');
    el.innerHTML = `<div class="confirm-dialog">
        <p class="confirm-dialog-message" data-role="msg"></p>
        <p class="confirm-dialog-sub" data-role="sub"></p>
        <div class="confirm-dialog-actions">
          <button class="settings-btn" data-deep-link="cancel"></button>
          <button class="settings-btn danger" data-deep-link="ok"></button>
        </div>
      </div>`;
    el.querySelector('[data-role="msg"]').textContent = I18n.t('deep_link.confirm_write', { path: rel });
    el.querySelector('[data-role="sub"]').textContent = I18n.t(`deep_link.mode_${mode}`);
    el.querySelector('[data-deep-link="cancel"]').textContent = I18n.t('generic.cancel');
    el.querySelector('[data-deep-link="ok"]').textContent = I18n.t('deep_link.allow');
    const done = ok => { el.remove(); resolve(ok); };
    el.addEventListener('click', e => {
      if (e.target === el || e.target.closest('[data-deep-link="cancel"]')) done(false);
      else if (e.target.closest('[data-deep-link="ok"]')) done(true);
    });
    el.addEventListener('keydown', e => { if (e.key === 'Escape') done(false); });
    document.body.appendChild(el);
    el.querySelector('[data-deep-link="cancel"]').focus();
  });
}

async function _ensureDeepLinkFolders(rel) {
  const parts = rel.split('/').slice(0, -1);
  let acc = '';
  for (const p of parts) {
    acc = acc ? `${acc}/${p}` : p;
    try { await api.createFolder(acc); } catch (e) { if (!e || e.code !== 'AlreadyExists') throw e; }
  }
}

// Periodic links (`jasper://daily?date=...`) open an existing note freely, but
// any web page can fire them, so CREATING a missing note needs the same
// in-app confirmation as a `new` write. Without it, a loop of dated links
// silently fills the vault with notes.
async function _deepLinkPeriodic(p) {
  if (typeof openPeriodicNote !== 'function') return;
  const period = p.period || 'daily';
  const date = p.date || null;
  if (typeof api.resolvePeriodicNote === 'function') {
    const res = await api.resolvePeriodicNote(period, date);
    if (res && !res.exists && !(await _deepLinkConfirmWrite(res.rel_path, 'create'))) return;
  }
  await openPeriodicNote(period, date);
}

async function _deepLinkNew(p) {
  const mode = p.mode || 'create';
  const base = p.file || (typeof _uniqueUntitledName === 'function' ? _uniqueUntitledName() : 'Untitled.md');
  const content = p.content || '';
  if (mode !== 'create') {
    let existing = null;
    try { existing = await api.readFile(base); } catch (_) { existing = null; }
    if (existing != null) {
      if (!(await _deepLinkConfirmWrite(base, mode))) return;
      await api.writeFile(base, _applyDeepLinkWrite(existing, content, mode));
      if (typeof _refreshOpenTabsFor === 'function') _refreshOpenTabsFor(base);
      if (!p.silent) await _openDeepLinkTarget(base, p.subpath);
      return;
    }
  }
  // Create: never touches an existing note; collisions get " 1", " 2", ...
  // Asks first like every other write: any web page can fire this link, and
  // without the dialog a loop of them filled the open vault with notes.
  if (!(await _deepLinkConfirmWrite(base, 'create'))) return;
  await _ensureDeepLinkFolders(base);
  let rel = null;
  for (let i = 0; i < 100 && rel == null; i++) {
    try {
      rel = (await api.createNote(_deepLinkSuffixed(base, i), content)).rel_path;
    } catch (e) {
      if (!e || e.code !== 'AlreadyExists') throw e;
    }
  }
  if (rel == null) throw new Error('no free note name');
  // create_note is watcher-echo-suppressed, so refresh the tree explicitly.
  if (typeof reloadVaultTree === 'function') await reloadVaultTree();
  if (!p.silent) await _openDeepLinkTarget(rel, p.subpath);
}

// Entry point for a `cli://deep-link` payload.
async function handleDeepLinkAction(p) {
  if (!p || typeof p !== 'object') return;
  try {
    if (p.vault_id && state.activeVaultId !== p.vault_id) {
      await _handleCliOpenVault(p.vault_id);
      if (state.activeVaultId !== p.vault_id) return; // switch failed (already toasted)
    }
    if (!state.activeVaultId) { showToast(I18n.t('deep_link.no_vault')); return; }
    if (p.action === 'open') {
      if (!p.file) return; // vault-only link: the switch above was the action
      const rel = await api.resolveWikilink(p.file);
      if (rel == null) { showToast(I18n.t('deep_link.not_found', { name: p.file })); return; }
      await _openDeepLinkTarget(rel, p.subpath);
    } else if (p.action === 'new') {
      await _deepLinkNew(p);
    } else if (p.action === 'search') {
      _handleCliSearch({ query: p.query || '' });
    } else if (p.action === 'periodic') {
      await _deepLinkPeriodic(p);
    }
  } catch (err) {
    _deepLinkFail(err);
  }
}

// In-app clicks on jasper:// and obsidian:// links (reading view, editor,
// previews). Capture phase so it runs before link handlers that would hand
// the URL to the OS. The backend re-validates; `path=` links are refused here.
function setupDeepLinkClicks() {
  document.addEventListener('click', async e => {
    const a = e.target && e.target.closest && e.target.closest('a[href]');
    if (!a || !_isDeepLinkHref(a.getAttribute('href'))) return;
    e.preventDefault();
    e.stopPropagation();
    if (!window.__TAURI__) return;
    try {
      const events = await api.handleDeepLink(a.getAttribute('href').trim());
      await _dispatchExternalOpenEvents(events);
    } catch (err) {
      _deepLinkFail(err);
    }
  }, true);
}
