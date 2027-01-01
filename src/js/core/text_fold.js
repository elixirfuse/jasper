/* ═══════════════════════════════════════════════════════
   JASPER — text_fold.js
   The ONE accent/transliteration folding helper for the frontend (quick
   switcher, command palette, file-tree filter, search highlighting, and the
   CM6 find panel via window.foldSearchPattern). Mirrors
   src-tauri/src/unicode_fold.rs::fold so frontend and backend matching agree
   (`cafe` ~ `Café`, `lodz` ~ `Łódź`, `strasse` ~ `Straße`).
   Scope: diacritics (Latin, Greek, Cyrillic: `й`→`и`) + the common
   non-decomposing Latin letters below, plus Greek final sigma (ς→σ, so
   `Σ`/`σ`/`ς` all match). Kana voicing marks are kept, no transliteration. Keep the table in
   sync with crates/jasper-core/src/unicode_fold.rs::translit.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _FOLD_TRANSLIT = { 'ß': 'ss', 'æ': 'ae', 'œ': 'oe', 'ø': 'o', 'đ': 'd', 'ð': 'd', 'ħ': 'h', 'ı': 'i', 'þ': 'th', 'ł': 'l', 'ς': 'σ' };
const _FOLD_TRANSLIT_RE = /[ßæœøđðħıþłς]/g;
const _FOLD_MARKS_RE = /[̀-ͯ]/g;
const _ASCII_RE = /^[\x00-\x7f]*$/;

// Lowercase, strip combining marks, transliterate. For comparison only.
function foldText(s) {
  const str = String(s == null ? '' : s);
  if (_ASCII_RE.test(str)) return str.toLowerCase();
  return str.toLowerCase().normalize('NFD').replace(_FOLD_MARKS_RE, '')
    .replace(_FOLD_TRANSLIT_RE, ch => _FOLD_TRANSLIT[ch]);
}

// Fold `s` keeping an offset map so a match found in folded text can be
// mapped back to ORIGINAL (unfolded) offsets for highlighting.
// starts[i] / ends[i] = original [start, end) of the source code point that
// produced folded char i. A source char folding to '' (a bare combining mark
// in NFD text) is absorbed into the previous char's range.
function foldTextWithMap(s) {
  const str = String(s == null ? '' : s);
  let text = '';
  const starts = [], ends = [];
  let i = 0;
  for (const ch of str) {
    const f = foldText(ch);
    if (!f && ends.length) ends[ends.length - 1] = i + ch.length;
    for (let k = 0; k < f.length; k++) { starts.push(i); ends.push(i + ch.length); }
    text += f;
    i += ch.length;
  }
  return { text, starts, ends };
}

// Original-text [start, end) ranges of every folded occurrence of each
// whitespace-separated query term, sorted and merged.
function foldedMatchRanges(original, query) {
  const terms = foldText(query).split(/\s+/).filter(Boolean);
  if (!terms.length) return [];
  const { text, starts, ends } = foldTextWithMap(original);
  const raw = [];
  for (const t of terms) {
    let at = text.indexOf(t);
    while (at >= 0) {
      raw.push([starts[at], ends[at + t.length - 1]]);
      at = text.indexOf(t, at + t.length);
    }
  }
  raw.sort((a, b) => a[0] - b[0]);
  const merged = [];
  for (const r of raw) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push([r[0], r[1]]);
  }
  return merged;
}

// HTML for `original` with folded query matches wrapped in <mark>. Every
// segment goes through the shared _escapeHtml (file_tree.js) at call time.
function highlightFoldedHtml(original, query) {
  const str = String(original == null ? '' : original);
  let out = '', pos = 0;
  for (const [a, b] of foldedMatchRanges(str, query)) {
    out += _escapeHtml(str.slice(pos, a)) + '<mark class="fold-match">' + _escapeHtml(str.slice(a, b)) + '</mark>';
    pos = b;
  }
  return out + _escapeHtml(str.slice(pos));
}

// ── CM6 find support ─────────────────────────────────────
// CM6's SearchQuery has no folding hook, so the find panel searches with a
// regex built from the folded query: every letter becomes a class of all
// Latin chars that fold to it (plus optional NFD combining marks), and the
// two-letter transliterations (ss/ae/oe/th) also accept their single source
// letter. The regex runs on the original document, so match ranges are
// original offsets by construction. Linear: classes never overlap the
// trailing marks class, so there is no nested-quantifier backtracking.
const FOLD_SEARCH_MAX_LEN = 256;
let _foldVariantCache = null;

function _foldVariants() {
  if (_foldVariantCache) return _foldVariantCache;
  const single = new Map(), multi = new Map();
  const add = (m, k, ch) => { if (!m.has(k)) m.set(k, []); m.get(k).push(ch); };
  for (const [lo, hi] of [[0xC0, 0x24F], [0x1E00, 0x1EFF]]) {
    for (let cp = lo; cp <= hi; cp++) {
      const ch = String.fromCodePoint(cp);
      const f = foldText(ch);
      if (/^[a-z]$/.test(f)) add(single, f, ch);
      else if (/^[a-z]{2}$/.test(f)) add(multi, f, ch);
    }
  }
  _foldVariantCache = { single, multi };
  return _foldVariantCache;
}

function _escapeRegexChar(c) {
  // Syntax chars only: under CM6's `u` flag an identity escape of anything
  // else (e.g. `\-`) is a SyntaxError.
  return /[\\^$.*+?()[\]{}|/]/.test(c) ? '\\' + c : c;
}

// Regex source matching `query` accent/translit-insensitively. Pair with the
// `i` flag (CM6 caseSensitive:false). Returns '' for an empty query.
function foldSearchPattern(query) {
  const q = foldText(String(query || '').slice(0, FOLD_SEARCH_MAX_LEN));
  const { single, multi } = _foldVariants();
  const marks = '[\\u0300-\\u036f]*';
  const cls = c => single.has(c) ? `[${c}${single.get(c).join('')}]${marks}`
    : /[a-z]/.test(c) ? c + marks : _escapeRegexChar(c);
  let out = '';
  for (let i = 0; i < q.length;) {
    const two = q.slice(i, i + 2);
    if (multi.has(two)) {
      out += `(?:${cls(two[0])}${cls(two[1])}|[${multi.get(two).join('')}]${marks})`;
      i += 2;
    } else {
      // Surrogate pairs (emoji etc.) pass through whole.
      const cp = q.codePointAt(i);
      const ch = String.fromCodePoint(cp);
      out += ch.length === 1 ? cls(ch) : ch;
      i += ch.length;
    }
  }
  return out;
}
