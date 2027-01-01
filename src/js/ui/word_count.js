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

// Obsidian's counting rules, so a note shows the same numbers in both apps:
// the frontmatter block is left out of both counts; a word is a run of
// letters, digits (`1,000.5` is one number), hyphens and apostrophes (so a
// bullet's lone `-` is a word and `|` or `#` is not); each CJK character is a
// word of its own; characters are the length of the rest of the text.
const _FRONTMATTER_RE = /^\uFEFF?---\r?\n[\s\S]*?\r?\n(?:---|\.\.\.)[ \t]*(?:\r?\n|$)/;
const _CJK = '\\u3041-\\u3096\\u30A0-\\u30FF\\u3400-\\u4DB5\\u4E00-\\u9FCB\\uF900-\\uFA6A\\u2E80-\\u2FD5\\uFF5F-\\uFF9F\\u31F0-\\u31FF\\u3220-\\u3243\\u3280-\\u337F';
const _WORD_RE = new RegExp(
  `(?:[0-9]+(?:[.,][0-9]+)*|(?![${_CJK}])[\\-'\u2019\\p{L}\\p{M}])+|[${_CJK}]`,
  'gu',
);

function _countWords(text) {
  const body = text.replace(_FRONTMATTER_RE, '');
  let words = 0;
  _WORD_RE.lastIndex = 0;
  while (_WORD_RE.exec(body) !== null) words++;
  return { words, chars: body.length };
}

function _renderWordCount(text) {
  const { words, chars } = _countWords(text || '');
  const fmt = (n) => n.toLocaleString(I18n.currentLocale || undefined);
  const wc = $('word-count');
  const cc = $('char-count');
  if (wc) wc.textContent = I18n.t('status.words', { count: fmt(words) });
  if (cc) cc.textContent = I18n.t('status.characters', { count: fmt(chars) });
}
