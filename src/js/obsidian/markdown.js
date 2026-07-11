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

// Plugin network access: requestUrl gives a plugin raw fetch(). It is governed
// by the webview's CSP `connect-src` directive in tauri.conf.json — a host not
// listed there will fail silently from the plugin's perspective. This is the
// documented policy (see plugin_loader.js's security-model comment): we do NOT
// proxy or allow-list here; tightening network access is a CSP change. On
// failure we log a diagnosable message so a plugin dev isn't left guessing why
// a fetch returned no response. Combined with the consent gate (#1), a plugin
// must be per-device trusted before its code (and thus requestUrl) runs at all.
async function requestUrl(opts) {
  let resp;
  try {
    resp = await fetch(opts.url, {
      method: opts.method || 'GET',
      headers: opts.headers || {},
      body: opts.body || undefined,
    });
  } catch (err) {
    console.warn(
      `[plugins] requestUrl to ${opts.url} failed — plugin network access is ` +
      `governed by CSP connect-src in tauri.conf.json`,
      err
    );
    throw err;
  }
  const text = await resp.text();
  let json;
  try { json = JSON.parse(text); } catch (_) { json = null; }
  return { status: resp.status, text, json };
}

async function request(opts) { return requestUrl(opts); }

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
