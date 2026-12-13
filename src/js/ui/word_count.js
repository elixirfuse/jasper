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
// would be re-read). Coalesced to one count per frame: the split runs over the
// whole note, and doing it on every keystroke of a large note (or every key
// repeat) stalled typing. The latest doc wins.
let _pendingWordCountDoc = null;
function updateWordCountFromDoc(doc) {
  const first = _pendingWordCountDoc === null;
  _pendingWordCountDoc = doc || '';
  if (!first) return;
  const run = () => {
    const text = _pendingWordCountDoc;
    _pendingWordCountDoc = null;
    if (text !== null) _renderWordCount(text);
  };
  if (typeof requestAnimationFrame === 'function') requestAnimationFrame(run);
  else setTimeout(run, 0);
}

function _renderWordCount(text) {
  const words = text.trim() ? text.trim().split(/\s+/).length : 0;
  const chars = text.length;
  const wc = $('word-count');
  const cc = $('char-count');
  if (wc) wc.textContent = I18n.t('status.words', { count: words });
  if (cc) cc.textContent = I18n.t('status.characters', { count: chars });
}
