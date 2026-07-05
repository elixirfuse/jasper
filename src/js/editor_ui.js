/* ═══════════════════════════════════════════════════════
   JASPER UI — editor_ui.js
   CodeMirror 6 editor handles, vim keymaps, selection actions,
   and file save debouncing.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── CodeMirror 6 editor handles (EH-0013: one per visible leaf) ─────────
// Each pane (leaf) showing an editable markdown tab gets its own live CM6
// instance, keyed by leaf id. A single shared instance (the old `editorHandle`,
// reused/reconfigured across tab switches) can't survive real splitting: two
// panes showing two files must both be simultaneously editable, and pooling
// would mean only one pane is ever actually live. A leaf has no entry outside
// Tauri (headless tests inject a stub or none) or when its active view is
// reading/graph/canvas.
const editorHandles = new Map();
function getEditorHandle(leafId) {
  return editorHandles.get(leafId) || null;
}

// Mount (or reconfigure) the CM6 editor for `docText` inside #editor-body for
// `leafId`. Returns the handle. Outside Tauri (no window.JasperEditor) this is
// a no-op and returns null — headless tests stub JasperEditor themselves.
// NOTE: #editor-body is still a single global id — correct as long as only one
// leaf is ever visible at a time (true until splitting is wired, EH-0013 step 6).
function mountEditor(leafId, docText) {
  const host = _leafEl(leafId, 'editor-body');
  if (!host) return null;
  const CM = window.JasperEditor;
  if (!CM || typeof CM.create !== 'function') return null;

  // Reuse this leaf's existing handle across tab switches when possible; tear
  // it down and recreate only if it was destroyed (e.g. after reading view).
  let handle = editorHandles.get(leafId);
  if (handle) {
    handle.setDoc(docText || '');
    return handle;
  }

  handle = CM.create(host, {
    initialDoc: docText || '',
    onChange: (doc) => onEditorDocChange(leafId, doc),
    onLinkClick: (href) => onEditorLinkClick(href),
    onPaste: (payload) => handleEditorPaste(leafId, payload),
  });
  editorHandles.set(leafId, handle);
  return handle;
}

// Tear down `leafId`'s CM6 editor (called when leaving edit mode for reading/graph).
function unmountEditor(leafId) {
  const handle = editorHandles.get(leafId);
  if (handle) {
    handle.destroy();
    editorHandles.delete(leafId);
  }
}

// Toggle Vim keymap for the active (and future) edit tabs. Persisted to
// localStorage so it survives reloads (matches EH-0010's localStorage["vim"]).
function toggleVimMode(on) {
  const enabled = on != null ? on : !state.vimMode;
  state.vimMode = enabled;
  try { localStorage.setItem('jasper.vim', enabled ? '1' : '0'); } catch (_) {}
  // Apply to every live editor instance (every open pane), and stamp every
  // open tab (across every leaf) so switching tabs or opening a new pane
  // keeps it.
  editorHandles.forEach(handle => handle.reconfigure({ vim: enabled }));
  _allTabs().forEach(t => { t.vim = enabled; });
}

// Wrap (or unwrap) the CM6 selection with a marker pair (EH-0016 ⌘B/⌘I bold/
// italic). If the selection already has the marker on both sides, it is removed
// (toggle off). Operates through the live editor handle's CM6 view dispatch; a
// no-op when no editor is mounted (e.g. reading/graph view).
function wrapSelection(marker) {
  const handle = getEditorHandle(_activeLeaf().id);
  if (!handle) return;
  const view = handle._view && handle._view();
  if (!view) return;
  const editorState = view.state;
  const changes = editorState.changeByRange((range) => {
    const { from, to } = range;
    const hasSel = to > from;
    const selText = editorState.sliceDoc(from, to);
    // Detect an existing wrap to toggle off: marker before `from` and after `to`.
    const before = editorState.sliceDoc(Math.max(0, from - marker.length), from);
    const after = editorState.sliceDoc(to, Math.min(editorState.doc.length, to + marker.length));
    let isExactWrap = before === marker && after === marker;
    // A single-char marker ('*' for italic) can false-positive inside a
    // longer same-character run ('**' bold, '***' bold+italic): e.g.
    // selecting "bold" in "**bold**" and toggling italic would otherwise
    // match `before`/`after` against one asterisk of the bold pair and
    // incorrectly strip it. Guard by checking one character further out
    // isn't the same character too — if it is, `before`/`after` are just the
    // tail/head of a longer run, not an exact match for this marker.
    if (isExactWrap && marker.length === 1) {
      const outerBefore = editorState.sliceDoc(Math.max(0, from - 2), Math.max(0, from - 1));
      const outerAfter = editorState.sliceDoc(Math.min(editorState.doc.length, to + 1), Math.min(editorState.doc.length, to + 2));
      if (outerBefore === marker || outerAfter === marker) isExactWrap = false;
    }
    if (isExactWrap) {
      // Unwrap: delete both markers, keep the inner text.
      const insert = selText;
      const newFrom = from - marker.length;
      const newTo = to + marker.length;
      const sel = hasSel
        ? editorState.selection.constructor.range(newFrom + marker.length, newTo - marker.length)
        : editorState.selection.constructor.range(newFrom, newFrom);
      return { changes: { from: newFrom, to: newTo, insert }, range: sel };
    }
    // Wrap: insert marker pair around the selection (or at the cursor for an
    // empty selection, leaving the cursor between the markers).
    const insert = marker + selText + marker;
    const sel = hasSel
      ? editorState.selection.constructor.range(from + marker.length, to + marker.length)
      : editorState.selection.constructor.range(from + marker.length, from + marker.length);
    return { changes: { from, to, insert }, range: sel };
  });
  view.dispatch(changes);
  view.focus();
}

// Debounced-save hook fired by CM6's updateListener on every doc change.
// Mirrors the old contenteditable onEditorInput path: dirty-flag the active
// tab, update word count, schedule a debounced write. One timer per leaf (not
// a single shared timer) — two panes editing concurrently must not cancel or
// delay each other's save.
const editorSaveTimers = new Map();
const EDITOR_SAVE_DELAY = 500;
// `leafId` identifies which pane's CM6 instance fired the change (threaded
// through from mountEditor's onChange closure).
function onEditorDocChange(leafId, doc) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (tab) tab.content = doc;
  updateWordCountFromDoc(doc);
  if (!tab || tab.path == null) return; // only vault-backed files persist
  if (!tab.dirty) {
    tab.dirty = true;
    renderTabs(leafId);
    const titleEl = _leafEl(leafId, 'active-file-title');
    if (titleEl) titleEl.textContent = tab.title + ' •';
  }
  clearTimeout(editorSaveTimers.get(leafId));
  editorSaveTimers.set(leafId, setTimeout(() => saveActiveTab(tab.id, leafId), EDITOR_SAVE_DELAY));
}

// Click an internal link in the editor: route through openFileInEditor.
function onEditorLinkClick(href) {
  // data-wikilink holds the raw target text; resolve to a vault file by stem.
  const target = href;
  const file = VAULT.find(f => {
    const stem = f.name.replace(/\.(md|canvas)$/i, '');
    return stem.toLowerCase() === target.toLowerCase();
  });
  if (file) {
    const displayName = file.name.replace(/\.(md|canvas)$/i, '');
    openFileInEditor(displayName, file.rel_path);
  }
}

// Paste handler (EH-0011 §8). The CM6 wrapper hands us two kinds of payloads:
//   - { kind: 'image', filename, bytes, view }  → write bytes to the vault
//     attachment store via api.createAttachment (resolving the folder per
//     `attachment_default_location`), then insert `![[filename]]` at the caret.
//   - { kind: 'html', ... }  → no-op here; the wrapper already converted the
//     HTML to Markdown and inserted it directly (synchronous paste contract).
//
// Image handling is async (blob read + IPC write). The wrapper has already
// preventDefault'd the DOM event by the time we're called, so the editor
// buffer is stable while we work; we only insert the wikilink after the write
// succeeds, so a failed write never leaves an orphan `![[…]]` pointing at a
// file that doesn't exist.
async function handleEditorPaste(leafId, payload) {
  if (!payload || payload.kind !== 'image') return;
  const { filename, bytes, view } = payload;

  // Resolve the active note's path the same way onEditorDocChange does — via
  // the leaf's active tab — so resolveAttachmentPath's 'current' mode (sibling
  // of the active note) lands the attachment next to the right file even in a
  // split pane.
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  const activeNotePath = tab && tab.path != null ? tab.path : null;

  const rel = resolveAttachmentPath(filename, activeNotePath);

  // 'subfolder' mode: ensure the configured subfolder exists before the write.
  // create_folder_at returns AlreadyExists for a present dir, which is the
  // happy path here — swallow it. Any other error aborts the paste cleanly.
  const cfg = (state && state.vaultConfig) || {};
  if (cfg.attachment_default_location === 'subfolder') {
    const sub = cfg.attachment_subfolder_path || 'attachments';
    try {
      await api.createFolder(sub);
    } catch (err) {
      if (!err || err.code !== 'AlreadyExists') {
        showToast(`Attachment folder could not be created: ${err.message || err.code}`);
        return;
      }
    }
  }

  try {
    await api.createAttachment(rel, bytes);
  } catch (err) {
    showToast(`Attachment paste failed: ${err.message || err.code}`);
    return;
  }

  // Insert the embed at the current caret. `view` is the live CM6 EditorView
  // the wrapper passed in; dispatching a changeset here is the same pattern
  // wrapSelection() uses. The wikilink target is the bare filename (Obsidian
  // resolves embeds by basename), even though the on-disk path may be deeper.
  // Wikilink target is the bare basename (api.js's _basenameOf, already global,
  // keeps the extension — the shape embeds resolve by).
  const justName = _basenameOf(filename);
  const insert = `![[${justName}]]`;
  if (view && typeof view.dispatch === 'function') {
    const sel = view.state.selection.main;
    view.dispatch({
      changes: { from: sel.from, to: sel.to, insert },
      selection: { anchor: sel.from + insert.length },
    });
  }
}

// Scroll `leafId`'s editor body to the given 1-based line number.
// Works by counting text-node newlines in the contenteditable body; when the
// target line's text node is found it is scrolled into view.
function _scrollEditorToLine(lineNo, leafId) {
  const body = _leafEl(leafId, 'editor-body');
  if (!body) return;
  const text = body.innerText || '';
  const lines = text.split('\n');
  if (lineNo > lines.length) return;

  // Sum character offsets up to the target line to find the approximate
  // vertical position. We use a Range to locate the character and call
  // scrollIntoView on the nearest element ancestor.
  let charOffset = 0;
  for (let i = 0; i < lineNo - 1; i++) {
    charOffset += lines[i].length + 1; // +1 for the '\n'
  }

  // Walk text nodes to find where charOffset lands.
  const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  let remaining = charOffset;
  let targetNode = null;
  let targetOffset = 0;
  let node;
  while ((node = walker.nextNode())) {
    if (remaining <= node.textContent.length) {
      targetNode = node;
      targetOffset = remaining;
      break;
    }
    remaining -= node.textContent.length;
  }

  if (!targetNode) return;

  try {
    const range = document.createRange();
    range.setStart(targetNode, targetOffset);
    range.collapse(true);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);

    // Scroll the selection into view.
    const el = targetNode.parentElement || body;
    el.scrollIntoView({ block: 'center', behavior: 'smooth' });
  } catch (_) {
    // Ignore range errors (e.g. offset out of bounds on edge cases).
  }
}

// Debounced write target (EH-0006). Persists a real-file tab's raw text and
// clears its dirty flag. On failure the tab stays dirty and an error surfaces.
// Never re-injects the editor body — doing so mid-typing would reset the caret.
async function saveActiveTab(tabId, leafId) {
  const leaf = leafId ? findNodeById(state.workspace.root, leafId) : _activeLeaf();
  const tab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
  if (!tab || tab.path == null || !tab.dirty) return;
  const snapshot = tab.content; // body may keep changing while the write is in flight
  try {
    await api.writeFile(tab.path, snapshot);
    // Only clear dirty if no newer edits arrived; otherwise a later debounce saves them.
    if (tab.content === snapshot) {
      tab.dirty = false;
      renderTabs(leaf.id);
      if (leaf.activeTabId === tab.id) {
        const titleEl = _leafEl(leaf.id, 'active-file-title');
        if (titleEl) titleEl.textContent = tab.title;
      }
    }
  } catch (err) {
    // Keep dirty=true so the next debounce retries; surface the failure.
    showToast(`Save failed: ${err.message || err.code}`);
  }
}
