/* ═══════════════════════════════════════════════════════
   JASPER UI — random_note.js
   Obsidian Random Note parity: opens a random markdown note
   from the vault (avoiding the active note when >= 2 notes).
   ═══════════════════════════════════════════════════════ */

'use strict';

function isRandomNoteEnabled() {
  return !!(state.corePluginStates && state.corePluginStates['random-note']);
}

function pickRandomNote(vaultNodes, activePath, rng) {
  const mdFiles = (Array.isArray(vaultNodes) ? vaultNodes : [])
    .filter(n => n && n.type === 'file' && /\.md$/i.test(n.name) && n.rel_path);
  if (!mdFiles.length) return null;
  const pool = mdFiles.length >= 2 && activePath
    ? mdFiles.filter(n => n.rel_path !== activePath)
    : mdFiles;
  const rand = typeof rng === 'function' ? rng() : Math.random();
  const idx = Math.min(pool.length - 1, Math.max(0, Math.floor(rand * pool.length)));
  return pool[idx] || null;
}

function openRandomNote(opts) {
  if (!isRandomNoteEnabled()) return null;
  const activeTab = typeof _activeTab === 'function' ? _activeTab() : null;
  const activePath = activeTab && activeTab.path ? activeTab.path : null;
  const pick = pickRandomNote(VAULT, activePath);
  if (!pick) {
    showToast(I18n.t('random_note.no_notes'));
    return null;
  }
  openFileInEditor(displayName(pick.rel_path), pick.rel_path, null, {
    newTab: !!(opts && opts.newTab),
  });
  return pick;
}
