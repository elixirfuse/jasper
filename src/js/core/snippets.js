/* ═══════════════════════════════════════════════════════
   JASPER UI — snippets.js
   CSS snippets: `.jasper/snippets/<name>.css`, toggled in Settings ->
   Appearance -> CSS snippets. Each applied snippet is injected as
   <style data-css-snippet="name"> appended at the END of <head> so snippets
   override the active theme (matching Obsidian's cascade order).

   Trust gating lives in the backend (commands/snippets.rs): a snippet is
   applied only when enabled (synced .jasper/snippets.json) AND trusted on
   this device (jasper.json), and read_css_snippet refuses anything else.
   Toggling a snippet on here is the per-device opt-in. The JS
   _containsRemoteRef check (themes.js) is belt-and-suspenders.

   Window sync: every toggle and every watcher change emits
   `vault://snippets-changed` to ALL windows; each window (main and floating
   pop-outs) re-applies from the backend, so they never drift.

   Load order: after themes.js (_containsRemoteRef) and api_settings.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _snippetApplySeq = 0;

// Pure: which snippets should be applied. Exposed for headless tests.
function _snippetsToApply(list) {
  return (Array.isArray(list) ? list : []).filter(s => s && s.enabled && s.trusted).map(s => s.name);
}

async function applyCssSnippets() {
  if (!window.__TAURI__) return;
  const seq = ++_snippetApplySeq;
  let list = [];
  try { list = await api.listCssSnippets(); } catch (_) { list = []; }
  const wanted = _snippetsToApply(list);
  const css = {};
  await Promise.all(wanted.map(async name => {
    try {
      const text = await api.readCssSnippet(name);
      if (typeof _containsRemoteRef === 'function' && _containsRemoteRef(text)) return;
      css[name] = text;
    } catch (err) {
      console.warn(`[snippets] ${name} refused:`, err);
    }
  }));
  if (seq !== _snippetApplySeq) return; // a newer apply superseded this one
  _injectSnippetStyles(css);
}

// Replace the injected snippet <style> set with `cssByName` (name -> css).
function _injectSnippetStyles(cssByName) {
  document.querySelectorAll('style[data-css-snippet]').forEach(el => el.remove());
  for (const name of Object.keys(cssByName).sort()) {
    const el = document.createElement('style');
    el.dataset.cssSnippet = name;
    el.textContent = cssByName[name];
    document.head.appendChild(el);
  }
}

// ── Settings -> Appearance control ─────────────────────────
async function _initSnippetsControl() {
  const host = document.getElementById('css-snippets-list');
  if (!host || !window.__TAURI__) return;
  let list = [];
  try { list = await api.listCssSnippets(); } catch (_) { list = []; }
  if (!list.length) {
    host.innerHTML = `<div class="settings-item-desc css-snippets-empty" data-i18n-text="settings.appearance.snippets_empty">${_escapeHtml(I18n.t('settings.appearance.snippets_empty'))}</div>`;
    return;
  }
  host.innerHTML = list.map(s => {
    const id = 'css-snippet-' + encodeURIComponent(s.name).replace(/%/g, '_');
    const name = _escapeHtml(s.name);
    // Enabled in the synced file but not opted in on this device: shown
    // unchecked with a note; turning it on records trust here.
    const pending = s.enabled && !s.trusted;
    const note = pending
      ? `<div class="settings-item-desc css-snippet-pending">${_escapeHtml(I18n.t('settings.appearance.snippet_needs_trust'))}</div>`
      : '';
    const on = s.enabled && s.trusted;
    return `<div class="settings-item css-snippet-row">
      <div class="settings-item-info">
        <div class="settings-item-label" id="${id}-lbl">${name}</div>${note}
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" data-css-snippet-toggle="${name}" aria-labelledby="${id}-lbl" ${on ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>`;
  }).join('');
}

function bindSnippetsControlEvents() {
  document.addEventListener('change', e => {
    const cb = e.target.closest && e.target.closest('input[data-css-snippet-toggle]');
    if (!cb) return;
    api.setCssSnippetEnabled(cb.dataset.cssSnippetToggle, cb.checked).catch(err => {
      cb.checked = !cb.checked;
      showToast(String(err && err.message || err));
    });
    // Re-apply happens via the vault://snippets-changed broadcast.
  });
  document.addEventListener('click', e => {
    if (e.target.closest && e.target.closest('#css-snippets-open-folder')) {
      api.openSnippetsFolder().catch(err => showToast(String(err && err.message || err)));
    } else if (e.target.closest && e.target.closest('#css-snippets-reload')) {
      applyCssSnippets();
      _initSnippetsControl();
    }
  });
}

// Subscribe to snippet changes (toggle in any window, or file/enable-state
// change on disk). Applies once immediately so a freshly booted window
// (including a floating pop-out) picks up the current set.
function registerSnippetsWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  listenThisWindow('vault://snippets-changed', () => {
    applyCssSnippets();
    if (state.settingsOpen && state.activeSettingsTab === 'appearance') _initSnippetsControl();
  });
  applyCssSnippets();
}
