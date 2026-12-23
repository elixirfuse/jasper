/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/markdown.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Utility functions ──────────────────────────────────────────────────

function normalizePath(path) {
  if (!path) return '/';
  let p = String(path).replace(/([\\/])+/g, '/').replace(/(^\/+|\/+$)/g, '');
  if (p === '') return '/';
  return typeof p.normalize === 'function' ? p.normalize('NFC') : p;
}

// Plugin network access: under Tauri, routes through Rust `plugin_request_url`
// (bypassing webview CORS while keeping CSP connect-src locked down). In headless
// test environments without Tauri, falls back to window.fetch().
// `pluginId` labels the request in Settings and in the native question; it is
// what the caller says, not proof (docs/PLUGIN_PERMISSIONS.md).
async function _requestUrlAs(pluginId, opts) {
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

  // Obsidian's `contentType` option sets Content-Type unless headers already do.
  const reqHeaders = { ...(req.headers || {}) };
  if (req.contentType && !Object.keys(reqHeaders).some(k => k.toLowerCase() === 'content-type')) {
    reqHeaders['Content-Type'] = req.contentType;
  }
  // Binary bodies (ArrayBuffer / typed arrays) must stay bytes:
  // JSON.stringify(arrayBuffer) is "{}".
  const binaryBody = req.body instanceof ArrayBuffer
    ? new Uint8Array(req.body)
    : (ArrayBuffer.isView(req.body) ? new Uint8Array(req.body.buffer, req.body.byteOffset, req.body.byteLength) : null);

  if (window.__TAURI__?.core?.invoke) {
    const body = binaryBody ? null : (typeof req.body === 'string'
      ? req.body
      : (req.body != null ? JSON.stringify(req.body) : null));
    const res = await window.__TAURI__.core.invoke('plugin_request_url', {
      pluginId,
      req: {
        url: req.url,
        method,
        headers: Object.keys(reqHeaders).length ? reqHeaders : null,
        body,
        bodyBytes: binaryBody ? Array.from(binaryBody) : null,
      },
    }).catch(err => {
      // Plugins read `err.message`; Rust rejects with { code, message }.
      throw err instanceof Error ? err : new Error(err?.message || String(err));
    });
    status = res.status;
    headers = res.headers || {};
    text = res.text || '';
    arrayBuffer = _base64ToArrayBuffer(res.bytesBase64 || '');
  } else {
    let resp;
    try {
      resp = await fetch(req.url, {
        method,
        headers: reqHeaders,
        body: binaryBody || req.body || undefined,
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

function requestUrl(opts) {
  return _withResponseParts(_requestUrlAs(null, opts));
}

// Obsidian's requestUrl promise also carries `json`, `text` and `arrayBuffer`
// promises: `await requestUrl(url).json`. Getters, so a part nobody asked for
// is not an unhandled rejection when the request fails.
function _withResponseParts(promise) {
  for (const part of ['json', 'text', 'arrayBuffer']) {
    Object.defineProperty(promise, part, { get: () => promise.then(res => res[part]), configurable: true });
  }
  return promise;
}

function _base64ToArrayBuffer(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.buffer;
}

async function request(opts) {
  const res = await requestUrl(opts);
  return res.text;
}

// Obsidian's debounce: always runs after the wait, with the latest arguments.
// `resetTimer` restarts the wait on every call; without it the first call sets
// the deadline. The flag is NOT "run immediately": read that way, the last call
// of a burst was dropped, so a plugin's final settings save never happened.
function debounce(fn, timeout = 0, resetTimer = false) {
  let timer = null;
  let self = null;
  let args = null;
  const fire = () => {
    timer = null;
    const s = self;
    const a = args;
    self = null;
    args = null;
    return fn.apply(s, a);
  };
  const debounced = function (...next) {
    self = this;
    args = next;
    if (timer !== null && resetTimer) {
      clearTimeout(timer);
      timer = null;
    }
    if (timer === null) timer = setTimeout(fire, timeout);
    return debounced;
  };
  debounced.cancel = () => {
    clearTimeout(timer);
    timer = null;
    return debounced;
  };
  // Run a pending call now; nothing when none is waiting.
  debounced.run = () => {
    if (timer === null) return undefined;
    clearTimeout(timer);
    return fire();
  };
  return debounced;
}

// ── Markdown / frontmatter utilities ───────────────────────────────────

class MarkdownRenderer {
  static render(_app, markdown, el, sourcePath, component) {
    return this.renderMarkdown(markdown, el, sourcePath, component);
  }
  static renderMarkdown(markdown, el, sourcePath, component) {
    if (!el) return Promise.resolve();
    // Forward-compatible stub: delegates to Jasper's render pipeline
    // when available, otherwise renders plain text safely.
    if (typeof window._renderMarkdown === 'function') {
      return window._renderMarkdown(markdown, el, sourcePath, component);
    }
    const text = String(markdown ?? '');
    if (window.DOMPurify && typeof window.DOMPurify.sanitize === 'function') {
      el.innerHTML = DOMPurify.sanitize(text.replace(/</g, '&lt;'));
    } else {
      el.textContent = text;
    }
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

// Offsets into `contents`, as Obsidian's FrontMatterInfo: from/to hold the YAML
// text between the two `---` lines, contentStart is where the note's body
// begins. Plugins slice with these numbers. All 0 when there is no block.
function getFrontMatterInfo(contents) {
  const none = { exists: false, frontmatter: '', from: 0, to: 0, contentStart: 0 };
  const text = typeof contents === 'string' ? contents : '';
  // A byte order mark may come first; missing that block would add a second one.
  const open = /^\uFEFF?---[ \t]*\r?\n/.exec(text);
  if (!open) return none;
  const from = open[0].length;
  for (let at = from; ;) {
    const nl = text.indexOf('\n', at);
    const lineEnd = nl === -1 ? text.length : nl;
    // Only at the start of a line: an indented `---` is text inside a value.
    if (/^---\s*$/.test(text.slice(at, lineEnd))) {
      return {
        exists: true,
        frontmatter: text.slice(from, at),
        from,
        to: at,
        contentStart: nl === -1 ? text.length : nl + 1,
      };
    }
    if (nl === -1) return none;
    at = nl + 1;
  }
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
// Folding delegates to core/text_fold.js (loaded earlier in index.html), the
// one JS fold table, mirrored by crates/jasper-core/src/unicode_fold.rs. A
// second table here drifted from it (e.g. missing entries on one side).
function _foldWithMap(str) {
  const { text, starts, ends } = foldTextWithMap(str);
  return { folded: text, starts, ends };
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

// In place, best first. Obsidian's results are { match: { score } }.
function sortSearchResults(results) {
  const score = r => r?.match?.score ?? r?.score ?? 0;
  return results.sort((a, b) => score(b) - score(a));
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
