/* ═══════════════════════════════════════════════════════
   JASPER UI — css_guard.js
   The one pass that finds remote references in untrusted CSS, shared by
   plugin stylesheets (plugins.js) and themes/snippets (themes.js).

   Same pass as crates/jasper-ui/src/css/scan.rs: change both. The Rust side
   runs first; this is the second layer, and the CSP is the real barrier.

   It splits the text the way a browser does (CSS Syntax 3, section 4) and
   copies everything it does not replace as it is. Decoding escapes or
   dropping comments in the output breaks valid stylesheets: content:"\a",
   .\32xl, content:"/*". Names and targets are decoded only to judge them.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _CSS_IMPORT_MARKER = '/* @import removed by plugin CSS sanitizer */';
const _CSS_CLOSERS = { '(': ')', '[': ']', '{': '}' };

// The scheme of a target as the URL parser reads it: C0 controls and spaces
// trimmed, tab/CR/LF dropped, `\` as `/`. '//' for a protocol-relative target,
// '' for a relative or empty one.
function _cssTargetScheme(raw) {
  const t = String(raw)
    .replace(/^[\u0000-\u0020]+|[\u0000-\u0020]+$/g, '')
    .replace(/[\t\n\r]/g, '')
    .replace(/\\/g, '/')
    .toLowerCase();
  if (t.startsWith('//')) return '//';
  const m = /^([a-z][a-z0-9+.-]*):/.exec(t);
  return m ? m[1] : '';
}

// Replaces every @import rule, every url() target and every image-set() string
// whose scheme is not in `allowed`.
function _neutralizeCss(css, allowed) {
  const safe = (target) => {
    const scheme = _cssTargetScheme(target);
    return !scheme || allowed.includes(scheme);
  };
  let out = '';
  let last = 0;
  // Open brackets: [closer it waits for, stands inside an image-set()].
  const open = [];
  for (let i = 0; i < css.length;) {
    const t = _cssNextToken(css, i);
    let end = t.end;
    let text = null;
    if (t.type === 'at' && t.name.toLowerCase() === 'import') {
      end = _cssImportEnd(css, end);
      text = _CSS_IMPORT_MARKER;
    } else if (t.type === 'url') {
      if (!t.closed) _cssPushOpen(open, ')', false);
      if (t.target === null || !safe(t.target)) text = t.closed ? "url('')" : "url(''";
    } else if (t.type === 'string') {
      if (_cssInImageSet(open) && !safe(t.text)) text = css[i] + css[i];
    } else if (t.type === 'function') {
      // endsWith covers -webkit-image-set.
      _cssPushOpen(open, ')', t.name.toLowerCase().endsWith('image-set'));
    } else if (t.type === 'punct') {
      _cssTrack(open, css[i]);
    }
    if (text !== null) {
      out += css.slice(last, i) + text;
      last = end;
    }
    i = end;
  }
  return out + css.slice(last);
}

function _cssInImageSet(open) {
  return open.length > 0 && open[open.length - 1][1];
}

function _cssPushOpen(open, closer, imageSet) {
  open.push([closer, imageSet || _cssInImageSet(open)]);
}

// A closer that does not match the innermost bracket is plain text in CSS.
function _cssTrack(open, c) {
  if (_CSS_CLOSERS[c]) _cssPushOpen(open, _CSS_CLOSERS[c], false);
  else if (open.length && open[open.length - 1][0] === c) open.pop();
}

// Where the at-rule whose name ends at `i` stops: past its `;` or its block, or
// before the `}` of the block around it. A `;` inside a string or a url() does
// not count (Google Fonts addresses contain them).
function _cssImportEnd(css, i) {
  const open = [];
  while (i < css.length) {
    const t = _cssNextToken(css, i);
    if (t.type === 'punct') {
      const c = css[i];
      if (!open.length && c === ';') return t.end;
      if (!open.length && c === '}') return i;
      _cssTrack(open, c);
      if (!open.length && c === '}') return t.end;
    } else if (t.type === 'function' || (t.type === 'url' && !t.closed)) {
      _cssPushOpen(open, ')', false);
    }
    i = t.end;
  }
  return i;
}

function _cssNextToken(css, i) {
  if (css.startsWith('/*', i)) {
    const at = css.indexOf('*/', i + 2);
    return { type: 'other', end: at === -1 ? css.length : at + 2 };
  }
  // One token in CSS. Read as a name, its dashes would swallow a `url(`.
  if (css.startsWith('<!--', i)) return { type: 'other', end: i + 4 };
  const c = css[i];
  if (c === '"' || c === "'") {
    const s = _cssReadString(css, i);
    return { type: 'string', text: s.text, end: s.end };
  }
  // `#url(` and `@url(` are a hash or at-keyword and a plain bracket.
  if (c === '#') return { type: 'other', end: _cssReadName(css, i + 1).end };
  if (c === '@') {
    const n = _cssReadName(css, i + 1);
    return { type: 'at', name: n.name, end: n.end };
  }
  if ('()[]{};'.includes(c)) return { type: 'punct', end: i + 1 };
  const { name, end } = _cssReadName(css, i);
  if (end === i) return { type: 'other', end: i + 1 };
  if (css[end] !== '(') return { type: 'other', end };
  if (name.toLowerCase() === 'url') return _cssReadUrl(css, end + 1);
  return { type: 'function', name, end: end + 1 };
}

// `i` is just past `url(`. `target` is null when it cannot be read reliably;
// `closed` is false when more than the string stands before the `)`.
function _cssReadUrl(css, i) {
  const start = _cssSkipSpace(css, i);
  if (css[start] === '"' || css[start] === "'") {
    const s = _cssReadString(css, start);
    if (s.broken) {
      // Browsers load nothing here; drop it whole, up to the next `)`.
      const at = css.indexOf(')', s.end);
      return { type: 'url', target: null, closed: true, end: at === -1 ? css.length : at + 1 };
    }
    const end = _cssSkipSpace(css, s.end);
    const closed = css[end] === ')';
    return { type: 'url', target: s.text, closed, end: closed ? end + 1 : s.end };
  }
  // Unquoted: everything up to the first `)` that is not escaped. Quotes and
  // brackets mean nothing here, so they must not hide the end.
  let text = '';
  let k = start;
  while (k < css.length && css[k] !== ')') {
    const ch = _cssReadChar(css, k);
    text += ch.text;
    k = ch.end;
  }
  // Unterminated: err safe. A comment is no comment here, but judge the target
  // as if it were not there: nothing valid is written that way.
  const target = k < css.length ? _cssWithoutComments(text) : null;
  return { type: 'url', target, closed: true, end: Math.min(k + 1, css.length) };
}

// A loop, not a regex: `/*` repeated without a `*/` would make that quadratic.
function _cssWithoutComments(text) {
  let out = '';
  let from = 0;
  for (;;) {
    const at = text.indexOf('/*', from);
    const end = at === -1 ? -1 : text.indexOf('*/', at + 2);
    if (end === -1) return out + text.slice(from);
    out += text.slice(from, at);
    from = end + 2;
  }
}

// `broken`: ended by a line break, which CSS does not allow in a string.
function _cssReadString(css, i) {
  let text = '';
  let k = i + 1;
  while (k < css.length) {
    if (css[k] === css[i]) return { text, end: k + 1, broken: false };
    if (_cssIsNewline(css[k])) return { text, end: k, broken: true };
    const ch = _cssReadChar(css, k);
    text += ch.text;
    k = ch.end;
  }
  return { text, end: k, broken: false };
}

// Decoded name starting at `i`, and where it ends (`i` when there is none).
function _cssReadName(css, i) {
  let name = '';
  let k = i;
  while (k < css.length) {
    // NUL is read as U+FFFD, which a name may contain.
    const plain = /[A-Za-z0-9_\-\u0000\u0080-\uffff]/.test(css[k]);
    const escape = css[k] === '\\' && k + 1 < css.length && !_cssIsNewline(css[k + 1]);
    if (!plain && !escape) break;
    const ch = _cssReadChar(css, k);
    name += ch.text;
    k = ch.end;
  }
  return { name, end: k };
}

// The character at `i`, decoded if it is an escape. A backslash before a line
// break stands for nothing.
function _cssReadChar(css, i) {
  if (css[i] !== '\\') return { text: css[i], end: i + 1 };
  if (i + 1 >= css.length) return { text: '', end: i + 1 };
  if (_cssIsNewline(css[i + 1])) return { text: '', end: _cssSkipNewline(css, i + 1) };
  const hex = /^[0-9a-fA-F]{1,6}/.exec(css.slice(i + 1, i + 7));
  if (!hex) return { text: css[i + 1], end: i + 2 };
  const cp = parseInt(hex[0], 16);
  const valid = cp > 0 && cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff);
  // One space or line break after the digits belongs to the escape.
  let end = i + 1 + hex[0].length;
  if (css[end] === ' ' || css[end] === '\t') end++;
  else if (_cssIsNewline(css[end])) end = _cssSkipNewline(css, end);
  return { text: valid ? String.fromCodePoint(cp) : '\ufffd', end };
}

function _cssIsNewline(c) {
  return c === '\n' || c === '\r' || c === '\f';
}

function _cssSkipNewline(css, i) {
  return i + (css.startsWith('\r\n', i) ? 2 : 1);
}

function _cssSkipSpace(css, i) {
  while (css[i] === ' ' || css[i] === '\t' || _cssIsNewline(css[i])) i++;
  return i;
}
