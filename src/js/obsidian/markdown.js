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

// ── Fuzzy search ───────────────────────────────────────────────────────

function prepareFuzzySearch(query) {
  const q = query.toLowerCase();
  return (text) => {
    if (!text) return null;
    const t = text.toLowerCase();
    let qi = 0;
    let score = 0;
    for (let i = 0; i < t.length && qi < q.length; i++) {
      if (t[i] === q[qi]) {
        score += qi === i ? 2 : 1;
        qi++;
      }
    }
    if (qi < q.length) return null;
    return { score, matched: true };
  };
}

function sortSearchResults(results) {
  return results.sort((a, b) => (b.score || 0) - (a.score || 0));
}
