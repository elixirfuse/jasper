/* ═══════════════════════════════════════════════════════
   JASPER UI — word_count.js
   Word/character count UI helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Word count ────────────────────────────────────────────
// Counts from the CM6 doc when the editor is mounted, else from the body text.
function updateWordCount() {
  let text = '';
  const leaf = _activeLeaf();
  const leafId = leaf.id;
  const tab = leaf.tabs && leaf.tabs.find(t => t.id === leaf.activeTabId);
  if (!tab || tab.type === 'md') {
    const handle = getEditorHandle(leafId);
    if (handle) {
      text = handle.getDoc();
    } else if (tab && tab.type === 'md') {
      const body = _leafEl(leafId, 'editor-body');
      text = body ? (body.innerText || '') : '';
    }
  }
  _renderWordCount(text);
}

// Count from an explicit doc string (used by CM6's onChange, before the handle
// would be re-read).
function updateWordCountFromDoc(doc) {
  _renderWordCount(doc || '');
}

function _renderWordCount(text) {
  const words = text.trim() ? text.trim().split(/\s+/).length : 0;
  const chars = text.length;
  const wc = $('word-count');
  const cc = $('char-count');
  if (wc) wc.textContent = I18n.t('status.words', { count: words });
  if (cc) cc.textContent = I18n.t('status.characters', { count: chars });
}
