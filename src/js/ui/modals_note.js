/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_note.js
   New note dialog and untitled note helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── New Note Modal ────────────────────────────────────────
function openNewNoteModal() {
  $('new-note-modal').classList.remove('hidden');
  const input = $('new-note-input');
  input.value = '';
  setTimeout(() => input.focus(), 50);
}

function closeNewNoteModal() {
  $('new-note-modal').classList.add('hidden');
}

async function confirmNewNote() {
  const input = $('new-note-input');
  let name = input.value.trim();
  if (!name) return;
  if (!name.endsWith('.md')) name += '.md';
  closeNewNoteModal();
  const title = name.replace('.md','');
  const seed = await _blankNoteContent(title);
  await createAndOpenNote(name, title, seed.content);
  if (seed.warning) showToast(seed.warning);
}

// First free root-level "Untitled.md", "Untitled 1.md", … (case-insensitive,
// matching the backend's containment checks). Bounded loop with a timestamp
// fallback so it can never spin forever.
// Unique "Untitled[ N].md" within `folder` ('' = vault root). Returns the
// bare file name; callers join it to the folder.
function _uniqueUntitledName(folder) {
  folder = folder || '';
  const taken = new Set(VAULT.filter(n => n.type === 'file')
    .filter(n => {
      const rel = n.rel_path || n.name;
      const slash = rel.lastIndexOf('/');
      return (slash >= 0 ? rel.slice(0, slash) : '') === folder;
    })
    .map(n => n.name.toLowerCase()));
  if (!taken.has('untitled.md')) return 'Untitled.md';
  for (let i = 1; i < 1000; i++) {
    const n = `Untitled ${i}.md`;
    if (!taken.has(n.toLowerCase())) return n;
  }
  return `Untitled ${Date.now()}.md`;
}

// Settings > Files and links > Default location for new notes:
//   vault (default) -> root; current -> the active note's folder;
//   specific -> new_note_folder (backend-validated safe subfolder, '' = root).
function _newNoteFolder() {
  const cfg = (typeof state !== 'undefined' && state.vaultConfig) || {};
  if (cfg.default_note_location === 'specific') {
    return typeof cfg.new_note_folder === 'string' ? cfg.new_note_folder.replace(/\/+$/, '') : '';
  }
  if (cfg.default_note_location === 'current') {
    const tab = typeof _activeTab === 'function' ? _activeTab() : null;
    const p = tab && typeof tab.path === 'string' ? tab.path : '';
    const slash = p.lastIndexOf('/');
    return slash >= 0 ? p.slice(0, slash) : '';
  }
  return '';
}

// Obsidian-style new note: create an Untitled file, open it, then focus its
// inline title so typing a name renames the file (see _commitInlineTitleRename).
async function createUntitledNote() {
  const folder = _newNoteFolder();
  const name = _uniqueUntitledName(folder);
  const title = name.replace(/\.md$/, '');
  const seed = await _blankNoteContent(title);
  const created = await createAndOpenNote(folder ? `${folder}/${name}` : name, title, seed.content);
  if (seed.warning) showToast(seed.warning);
  // Not created: the title on screen is another note's, and typing would rename it.
  if (created) _focusInlineTitleForRename(_activeLeaf().id);
}

// Seed content for a user-initiated BLANK note: the configured default
// template (templates.js), else ''. typeof-guarded so fixtures that load this
// file without templates.js keep creating plain blank notes.
async function _blankNoteContent(title) {
  return typeof _newNoteTemplateContent === 'function'
    ? _newNoteTemplateContent(title)
    : { content: '', warning: null };
}

// Shared post-create rename affordance for .md tabs (EH-0011 bite 1): select
// the inline title so the very next keystroke replaces it. Used by both
// createUntitledNote and the daily-note flow (open-daily-note in actions.js),
// which only calls this when the note was actually newly created — not when
// reopening today's existing daily note.
function _focusInlineTitleForRename(leafId) {
  const el = _leafEl(leafId, 'inline-title');
  if (!el) return;
  // Defer: openFileInEditor -> renderEditorForActiveTab just wrote the title.
  setTimeout(() => {
    el.focus();
    const range = document.createRange();
    range.selectNodeContents(el);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }, 60);
}

// Create a root-level file on disk (via the backend) then open it by its real
// rel_path. Shared by the new-note dialog, daily-note, and canvas actions so a
// tab has a valid backing path from the start, ensuring files survive the next tree refresh.
// `content` seeds a new file; an existing file is opened as-is.
// Returns true when a new file was created on disk, false when it already
// existed (or the create failed) — callers use this to gate rename affordances
// (EH-0011) to genuinely new files, not re-opens of an existing note.
async function createAndOpenNote(name, displayName, content = '') {
  // `name` may be a vault-relative path (new-note folder setting); the tree
  // node keeps the bare file name and its depth.
  const rel = name;
  const parts = rel.split('/');
  try {
    // Make sure every parent folder exists (create_note needs the parent).
    for (let i = 1; i < parts.length; i++) {
      try { await api.createFolder(parts.slice(0, i).join('/')); }
      catch (e) { if (!e || e.code !== 'AlreadyExists') throw e; }
    }
    const node = await api.createNote(rel, content);
    if (parts.length > 1) {
      // Nested: the folder may be new, so reload the tree from the backend.
      const nodes = await api.readVaultTree();
      const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
      VAULT = nodes.map(n => toVaultNode(n, openFolders));
    } else {
      VAULT.push({ type: 'file', name, depth: 0, rel_path: node.rel_path });
    }
    renderFileTree();
    openFileInEditor(displayName, node.rel_path);
    showToast(I18n.t('toast.created', { name: parts[parts.length - 1] }));
    return true;
  } catch (e) {
    if (e && e.code === 'AlreadyExists') {
      openFileInEditor(displayName, rel); // already on disk — just open it
    } else {
      showToast(I18n.t('toast.create_failed', { reason: e && (e.message || e.code) || e }));
    }
    return false;
  }
}
