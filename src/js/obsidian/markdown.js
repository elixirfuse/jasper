/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/markdown.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Utility functions ──────────────────────────────────────────────────

function normalizePath(path) {
  if (!path) return '';
  let p = path.replace(/\/+/g, '/');
  if (p.length > 1 && p.endsWith('/')) p = p.slice(0, -1);
  return p;
}

// Plugin network access: under Tauri, routes through Rust `plugin_request_url`
// (bypassing webview CORS while keeping CSP connect-src locked down). In headless
// test environments without Tauri, falls back to window.fetch().
async function requestUrl(opts) {
  const req = typeof opts === 'string' ? { url: opts } : (opts || {});
  if (!req.url || typeof req.url !== 'string') {
    throw new Error('requestUrl requires a URL string');
  }
  const method = (req.method || 'GET').toUpperCase();
  const shouldThrow = req.throw !== false;
  let status = 0;
  let headers = {};
  let text = '';
  let arrayBuffer = new ArrayBuffer(0);

  if (window.__TAURI__?.core?.invoke) {
    const body = typeof req.body === 'string'
      ? req.body
      : (req.body != null ? JSON.stringify(req.body) : null);
    const res = await window.__TAURI__.core.invoke('plugin_request_url', {
      req: {
        url: req.url,
        method,
        headers: req.headers || null,
        body,
      },
    });
    status = res.status;
    headers = res.headers || {};
    text = res.text || '';
    arrayBuffer = new Uint8Array(res.bytes || []).buffer;
  } else {
    let resp;
    try {
      resp = await fetch(req.url, {
        method,
        headers: req.headers || {},
        body: req.body || undefined,
      });
    } catch (err) {
      console.warn(`[plugins] requestUrl to ${req.url} failed:`, err);
      throw err;
    }
    status = resp.status;
    headers = typeof resp.headers?.entries === 'function'
      ? Object.fromEntries(resp.headers.entries())
      : {};
    if (typeof resp.arrayBuffer === 'function') {
      arrayBuffer = await resp.arrayBuffer();
      text = new TextDecoder().decode(arrayBuffer);
    } else {
      text = await resp.text();
      arrayBuffer = new TextEncoder().encode(text).buffer;
    }
  }

  let json = null;
  try { json = JSON.parse(text); } catch (_) { json = null; }
  if (shouldThrow && status >= 400) {
    const err = new Error(`Request failed, status ${status}`);
    err.status = status;
    err.headers = headers;
    throw err;
  }
  return { status, headers, text, json, arrayBuffer };
}

async function request(opts) {
  const res = await requestUrl(opts);
  return res.text;
}

function debounce(fn, timeout, immediate) {
  let timer;
  const debounced = function (...args) {
    const callNow = immediate && !timer;
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      if (!immediate) fn.apply(this, args);
    }, timeout);
    if (callNow) fn.apply(this, args);
  };
  debounced.cancel = () => { clearTimeout(timer); timer = null; };
  return debounced;
}

// ── Markdown / frontmatter utilities ───────────────────────────────────

class MarkdownRenderer {
  static renderMarkdown(markdown, el, sourcePath, component) {
    // Forward-compatible stub: delegates to Jasper's render pipeline
    // when available, otherwise renders plain text.
    if (typeof window._renderMarkdown === 'function') {
      return window._renderMarkdown(markdown, el, sourcePath, component);
    }
    el.innerHTML = window.DOMPurify
      ? DOMPurify.sanitize(markdown.replace(/</g, '&lt;'))
      : _escapeHtml(markdown);
    return Promise.resolve();
  }
}

class MarkdownPreviewRenderer {
  static createCodeBlockPostProcessor(language, handler) {
    return (el, ctx) => {
      const blocks = el.querySelectorAll(`code.language-${language}`);
      blocks.forEach((block) => handler(block.textContent, block, ctx));
    };
  }
}

function getFrontMatterInfo(contents) {
  if (!contents) return { exists: false, frontmatterPosition: null,
    contentStart: { line: 0, col: 0, offset: 0, loc: { line: 0, col: 0, offset: 0 } },
    from: 0, to: 0, frontmatter: '' };
  const lines = contents.split('\n');
  if (lines[0]?.trim() !== '---') return { exists: false, frontmatterPosition: null,
    contentStart: { line: 0, col: 0, offset: 0, loc: { line: 0, col: 0, offset: 0 } },
    from: 0, to: 0, frontmatter: '' };
  let endLine = -1;
  let offset = lines[0].length + 1;
  for (let i = 1; i < lines.length; i++) {
    if (lines[i].trim() === '---') { endLine = i; break; }
    offset += lines[i].length + 1;
  }
  if (endLine === -1) return { exists: false, frontmatterPosition: null,
    contentStart: { line: 0, col: 0, offset: 0, loc: { line: 0, col: 0, offset: 0 } },
    from: 0, to: 0, frontmatter: '' };
  const toEnd = offset + lines[endLine].length + 1;
  const totalOffset = contents.split('\n').slice(0, endLine + 1).join('\n').length;
  const contentOffset = totalOffset + 1;
  return {
    exists: true,
    frontmatterPosition: { start: { line: 1, col: 0, offset: 4 }, end: { line: endLine + 1, col: 0, offset: toEnd - 1 } },
    contentStart: { line: endLine + 2, col: 0, offset: contentOffset, loc: { line: endLine + 2, col: 0, offset: contentOffset } },
    from: 0, to: totalOffset,
    frontmatter: contents.slice(4, totalOffset).replace(/---\s*$/, '').trim(),
  };
}

function parseFrontMatterEntries(contents) {
  const info = getFrontMatterInfo(contents);
  if (!info.exists || !info.frontmatter) return [];
  const entries = [];
  const fm = info.frontmatter;
  const lines = fm.split('\n');
  for (const line of lines) {
    const m = line.match(/^([\w_-]+)\s*:\s*(.*)$/);
    if (m) entries.push([m[1], m[2].trim()]);
  }
  return entries;
}

function parseFrontMatterAliases(frontmatter) {
  const aliases = frontmatter?.aliases || frontmatter?.alias;
  if (!aliases) return [];
  if (Array.isArray(aliases)) return aliases;
  return String(aliases).split(',').map(s => s.trim());
}

// ── Search (Obsidian 1.15 diacritic + Latin transliteration folding) ─────

const _SEARCH_TRANSLIT = {
  '\u00f8': 'o', '\u00d8': 'o', // ø / Ø
  '\u0142': 'l', '\u0141': 'l', // ł / Ł
  '\u0111': 'd', '\u0110': 'd', // đ / Đ
  '\u00f0': 'd', '\u00d0': 'd', // ð / Ð
  '\u0127': 'h', '\u0126': 'h', // ħ / Ħ
  '\u0131': 'i', '\u0130': 'i', // ı / İ
  '\u00df': 'ss', '\u1e9e': 'ss', // ß / ẞ
  '\u00e6': 'ae', '\u00c6': 'ae', // æ / Æ
  '\u0153': 'oe', '\u0152': 'oe', // œ / Œ
  '\u00fe': 'th', '\u00de': 'th', // þ / Þ
  '\u03c2': '\u03c3', // Greek final sigma ς → σ
};

function _foldWithMap(str) {
  const s = String(str ?? '');
  let folded = '';
  const starts = [];
  const ends = [];
  for (let i = 0; i < s.length;) {
    const cp = s.codePointAt(i);
    const step = cp > 0xffff ? 2 : 1;
    const ch = String.fromCodePoint(cp);
    const mapped = _SEARCH_TRANSLIT[ch] || ch.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
    for (let j = 0; j < mapped.length; j++) {
      folded += mapped[j];
      starts.push(i);
      ends.push(i + step);
    }
    i += step;
  }
  return { folded, starts, ends };
}

function _mergeMatches(ranges) {
  if (!ranges.length) return [];
  const sorted = ranges.slice().sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const out = [sorted[0].slice()];
  for (let i = 1; i < sorted.length; i++) {
    const last = out[out.length - 1];
    if (sorted[i][0] <= last[1]) {
      last[1] = Math.max(last[1], sorted[i][1]);
    } else {
      out.push(sorted[i].slice());
    }
  }
  return out;
}

function _isWordBoundary(text, idx) {
  if (idx === 0) return true;
  const prev = text[idx - 1];
  return prev === ' ' || prev === '/' || prev === '-' || prev === '_' || prev === '.';
}

function prepareFuzzySearch(query) {
  const q = _foldWithMap(query).folded.trim();
  return (text) => {
    if (typeof text !== 'string' || !text) return null;
    if (!q) return { score: 0, matched: true, matches: [] };
    const { folded: t, starts, ends } = _foldWithMap(text);
    let qi = 0;
    let score = 0;
    let consecutive = 0;
    const rawRanges = [];
    for (let i = 0; i < t.length && qi < q.length; i++) {
      if (t[i] === q[qi]) {
        consecutive++;
        score += 1 + (consecutive > 1 ? 2 : 0) + (_isWordBoundary(t, i) ? 3 : 0);
        if (i === qi) score += 1;
        rawRanges.push([starts[i], ends[i]]);
        qi++;
      } else {
        consecutive = 0;
      }
    }
    if (qi < q.length) return null;
    score -= Math.max(0, t.length - q.length) * 0.01;
    return { score, matched: true, matches: _mergeMatches(rawRanges) };
  };
}

function prepareSimpleSearch(query) {
  const tokens = _foldWithMap(query).folded.trim().split(/\s+/).filter(Boolean);
  return (text) => {
    if (typeof text !== 'string' || !text) return null;
    if (!tokens.length) return { score: 0, matched: true, matches: [] };
    const { folded: t, starts, ends } = _foldWithMap(text);
    let score = 0;
    const rawRanges = [];
    for (const tok of tokens) {
      const idx = t.indexOf(tok);
      if (idx === -1) return null;
      score += 10 + (_isWordBoundary(t, idx) ? 5 : 0);
      rawRanges.push([starts[idx], ends[idx + tok.length - 1]]);
    }
    score -= Math.max(0, t.length - tokens.join('').length) * 0.01;
    return { score, matched: true, matches: _mergeMatches(rawRanges) };
  };
}

function sortSearchResults(results) {
  return results.sort((a, b) => (b.score || 0) - (a.score || 0));
}

// ── Lazy library loaders (Obsidian 1.15 Mermaid/Pele + PixiJS) ─────────

let _mermaidCompatConfig = {
  startOnLoad: false,
  securityLevel: 'strict',
  themeVariables: { fontFamily: 'var(--font-mermaid, var(--font-ui))' },
  flowchart: { useMaxWidth: false },
  sequence: { useMaxWidth: false },
  er: { useMaxWidth: false },
};

function _renderMermaidViaPele(id, definition) {
  const fontFamily = (typeof getComputedStyle === 'function' && document.body)
    ? (getComputedStyle(document.body).getPropertyValue('--font-mermaid').trim() || undefined)
    : undefined;
  const rendered = window.pele.render(String(definition ?? ''), {
    idPrefix: id,
    fontFamily,
    config: _mermaidCompatConfig,
    links: false,
    images: false,
  });
  let svg = '';
  if (typeof window.DOMPurify?.sanitize === 'function') {
    svg = window.DOMPurify.sanitize(rendered.svg, {
      USE_PROFILES: { svg: true, svgFilters: true },
      ADD_ATTR: ['role'],
    });
  }
  return { svg, diagramType: rendered?.mermaidType || rendered?.type || '' };
}

function _createMermaidCompat() {
  const compat = {
    initialize(cfg = {}) {
      _mermaidCompatConfig = { ..._mermaidCompatConfig, ...(cfg || {}) };
    },
    async render(id, definition) {
      return _renderMermaidViaPele(id, definition);
    },
    parse(definition, opts) {
      return new Promise((resolve, reject) => {
        try {
          const parsed = window.pele.parse(String(definition ?? ''));
          resolve({ diagramType: parsed?.mermaidType || parsed?.type || '' });
        } catch (err) {
          if (opts?.suppressErrors) resolve(false);
          else reject(err);
        }
      });
    },
    mermaidAPI: {
      getConfig() { return { ..._mermaidCompatConfig }; },
      setConfig(cfg) { _mermaidCompatConfig = { ..._mermaidCompatConfig, ...(cfg || {}) }; },
      render(id, definition, cb) {
        const res = _renderMermaidViaPele(id, definition);
        if (typeof cb === 'function') {
          cb(res.svg);
          return undefined;
        }
        return Promise.resolve(res);
      },
    },
  };
  return compat;
}

async function loadMermaid() {
  if (typeof window.pele !== 'object' || window.pele === null) {
    if (typeof window._ensureMermaidLoaded === 'function') {
      await window._ensureMermaidLoaded();
    }
  }
  if (typeof window.pele !== 'object' || window.pele === null || typeof window.pele.render !== 'function') {
    return window.mermaid || null;
  }
  if (!window.mermaid) {
    window.mermaid = _createMermaidCompat();
  }
  return window.mermaid;
}

async function loadPixi() {
  return window.PIXI || null;
}
