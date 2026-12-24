/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/utils.js
   Tier 1 Obsidian utilities: YAML, frontmatter tag/entry helpers,
   linktext/heading/subpath helpers, buffer/hex/base64 helpers,
   sanitizeHTMLToDom, renderMatches/renderResults, and tooltips.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Most nodes the copy below may visit. js-yaml returns an alias as the SAME
// object, so the parse result stays small, but copying it out expands every
// shared reference: nested alias lists ("billion laughs") in one note's
// frontmatter grew exponentially and froze the renderer on every vault open
// (the metadata snapshot parses every file). The depth cap bounds depth, not
// breadth. Callers already catch a throw and fall back.
const _YAML_MAX_NODES = 100000;

function _stripDangerousYamlKeys(val, depth = 0, budget = { left: _YAML_MAX_NODES }) {
  if (--budget.left < 0) throw new Error('YAML document expands to too many nodes');
  if (depth > 32 || !val || typeof val !== 'object') return val;
  if (Array.isArray(val)) return val.map(v => _stripDangerousYamlKeys(v, depth + 1, budget));
  const out = {};
  for (const key of Object.keys(val)) {
    if (key === '__proto__' || key === 'constructor' || key === 'prototype') continue;
    out[key] = _stripDangerousYamlKeys(val[key], depth + 1, budget);
  }
  return out;
}

function parseYaml(yaml) {
  const src = String(yaml ?? '');
  if (!src.trim()) return null;
  if (window.JasperYaml && typeof window.JasperYaml.load === 'function') {
    // Core schema: no timestamp type, so `due: 2026-12-31` stays a string
    // as in Obsidian. The default schema made it a Date, which the strip
    // pass below then copied to {} (Dataview showed empty date columns).
    const schema = window.JasperYaml.CORE_SCHEMA;
    const parsed = window.JasperYaml.load(src, schema ? { schema } : undefined);
    return _stripDangerousYamlKeys(parsed);
  }
  // Minimal key: value fallback when bundle isn't loaded.
  const out = {};
  for (const line of src.split('\n')) {
    const m = line.match(/^\s*([\w.-]+)\s*:\s*(.*)$/);
    if (m && m[1] !== '__proto__' && m[1] !== 'constructor') {
      out[m[1]] = m[2].trim().replace(/^['"]|['"]$/g, '');
    }
  }
  return out;
}

function stringifyYaml(obj) {
  if (window.JasperYaml && typeof window.JasperYaml.dump === 'function') {
    // The schema parseYaml reads with, so only text it would read back as
    // something else gets quotes. With the default one every date and time
    // property was rewritten as '2026-12-31' on any frontmatter save.
    const schema = window.JasperYaml.CORE_SCHEMA;
    return window.JasperYaml.dump(obj, {
      lineWidth: -1,
      noRefs: true,
      noCompatMode: true,
      ...(schema ? { schema } : {}),
      // That schema has no type for a Date.
      replacer: (_key, value) => (value instanceof Date ? value.toISOString() : value),
    });
  }
  if (!obj || typeof obj !== 'object') return '';
  return Object.entries(obj)
    .map(([k, v]) => `${k}: ${Array.isArray(v) ? `[${v.join(', ')}]` : String(v ?? '')}`)
    .join('\n') + '\n';
}

function parseFrontMatterEntry(frontmatter, key) {
  if (!frontmatter || typeof frontmatter !== 'object') return null;
  if (typeof key === 'string') {
    return Object.prototype.hasOwnProperty.call(frontmatter, key) ? frontmatter[key] : null;
  }
  if (key instanceof RegExp) {
    for (const k of Object.keys(frontmatter)) {
      if (key.test(k)) return frontmatter[k];
    }
  }
  return null;
}

function parseFrontMatterStringArray(frontmatter, key) {
  const raw = parseFrontMatterEntry(frontmatter, key);
  if (raw == null) return null;
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    return trimmed ? [trimmed] : null;
  }
  if (Array.isArray(raw)) {
    return raw.filter(v => typeof v === 'string').map(v => v.trim());
  }
  return null;
}

function parseFrontMatterTags(frontmatter) {
  if (!frontmatter) return null;
  const arr = parseFrontMatterStringArray(frontmatter, /^tags$/i);
  if (!arr) return null;
  const out = [];
  for (const item of arr) {
    for (const part of item.split(/[\s,]+/)) {
      const t = part.trim();
      if (!t) continue;
      out.push(t.startsWith('#') ? t : '#' + t);
    }
  }
  return out;
}

function getAllTags(cache) {
  if (!cache) return null;
  const out = [];
  const fmTags = parseFrontMatterTags(cache.frontmatter);
  if (fmTags) {
    for (const t of fmTags) out.push(t);
  }
  if (Array.isArray(cache.tags)) {
    for (const t of cache.tags) {
      if (t?.tag) out.push(t.tag);
    }
  }
  return out;
}

function parseLinktext(linktext) {
  const str = String(linktext ?? '');
  const hash = str.indexOf('#');
  if (hash === -1) return { path: str, subpath: '' };
  return { path: str.slice(0, hash), subpath: str.slice(hash) };
}

function getLinkpath(linktext) {
  return parseLinktext(linktext).path;
}

function stripHeading(heading) {
  return String(heading ?? '')
    .replace(/[!"#$%&()*+,.:;<=>?@^`{|}~/[\]\\\r\n]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function stripHeadingForLink(heading) {
  return String(heading ?? '')
    .replace(/([:#|^\\\r\n]|%%|\[\[|\]\])/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

// The form in which a heading and a link to it are compared: without a block
// id, without what a link cannot hold, any case. Same rule as `link_key` in
// src-tauri/src/parse/subpath.rs, so an embed, a click, a preview and a deep
// link all find the same heading.
function _headingLinkKey(heading) {
  return stripHeadingForLink(String(heading ?? '').replace(/(^|\s)\^[A-Za-z0-9-]+\s*$/, ''))
    .toLowerCase();
}

function resolveSubpath(cache, subpath) {
  if (!cache || !subpath) return null;
  const clean = String(subpath).replace(/^#/, '');
  if (!clean) return null;
  if (clean.startsWith('^')) {
    const blockId = clean.slice(1);
    const block = cache.blocks?.[blockId];
    return block ? { type: 'block', start: block.position.start, end: block.position.end, block } : null;
  }
  if (Array.isArray(cache.headings)) {
    const target = stripHeadingForLink(clean).toLowerCase();
    const idx = cache.headings.findIndex(h => stripHeadingForLink(h.heading).toLowerCase() === target);
    if (idx !== -1) {
      const cur = cache.headings[idx];
      let next = null;
      for (let i = idx + 1; i < cache.headings.length; i++) {
        if (cache.headings[i].level <= cur.level) { next = cache.headings[i]; break; }
      }
      return {
        type: 'heading',
        start: cur.position.start,
        end: next ? next.position.start : null,
        current: cur,
        next,
      };
    }
  }
  return null;
}

function arrayBufferToBase64(buffer) {
  const bytes = new Uint8Array(buffer instanceof ArrayBuffer ? buffer : (buffer?.buffer || []));
  let bin = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

function base64ToArrayBuffer(base64) {
  const bin = atob(String(base64 ?? ''));
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.buffer;
}

function arrayBufferToHex(buffer) {
  const bytes = new Uint8Array(buffer instanceof ArrayBuffer ? buffer : (buffer?.buffer || []));
  let out = '';
  for (let i = 0; i < bytes.length; i++) out += bytes[i].toString(16).padStart(2, '0');
  return out;
}

function hexToArrayBuffer(hex) {
  const clean = String(hex ?? '').replace(/\s+/g, '');
  const len = Math.floor(clean.length / 2);
  const out = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    out[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16) || 0;
  }
  return out.buffer;
}

async function getBlobArrayBuffer(blob) {
  if (!blob || typeof blob.arrayBuffer !== 'function') return new ArrayBuffer(0);
  return await blob.arrayBuffer();
}

function sanitizeHTMLToDom(html) {
  const frag = document.createDocumentFragment();
  const str = String(html ?? '');
  if (!str) return frag;
  // No data-*: they are not inert here. Delegated handlers (`[data-action]`,
  // `[data-table-action]`, ...) turn them into app commands, and a plugin
  // mounts this output in its own views, outside the rendered-content guard
  // in core/events.js. Same stance as the reading view's allowlist.
  const clean = (typeof DOMPurify !== 'undefined' && typeof DOMPurify.sanitize === 'function')
    ? DOMPurify.sanitize(str, { ALLOW_DATA_ATTR: false })
    : str.replace(/</g, '&lt;').replace(/>/g, '&gt;');
  const tpl = document.createElement('template');
  tpl.innerHTML = clean;
  frag.appendChild(tpl.content);
  return frag;
}

function renderMatches(el, text, matches, offset = 0) {
  if (!el) return;
  const str = String(text ?? '');
  if (!Array.isArray(matches) || matches.length === 0) {
    el.appendChild(document.createTextNode(str));
    return;
  }
  let pos = 0;
  for (const m of matches) {
    if (!Array.isArray(m) || m.length < 2) continue;
    let s = Math.max(pos, m[0] - offset);
    const e = Math.min(str.length, m[1] - offset);
    if (e <= pos || s >= str.length) continue;
    if (s > pos) el.appendChild(document.createTextNode(str.slice(pos, s)));
    if (e > s) {
      const span = document.createElement('span');
      span.className = 'suggestion-highlight';
      span.textContent = str.slice(s, e);
      el.appendChild(span);
      pos = e;
    }
  }
  if (pos < str.length) el.appendChild(document.createTextNode(str.slice(pos)));
}

function renderResults(el, text, result, offset = 0) {
  renderMatches(el, text, result?.matches || [], offset);
}

function fuzzySearch(q, text) {
  if (typeof q === 'string') return prepareFuzzySearch(q)(text);
  if (q && typeof q.query === 'string') return prepareFuzzySearch(q.query)(text);
  return null;
}

function prepareQuery(query) {
  const q = String(query ?? '').trim();
  return {
    query: q,
    tokens: q ? q.split(/\s+/) : [],
    fuzzy: typeof prepareFuzzySearch === 'function' ? prepareFuzzySearch(q) : () => null,
  };
}

function setTooltip(el, tooltip, _options) {
  if (!el) return;
  if (tooltip) el.setAttribute('aria-label', String(tooltip));
  else el.removeAttribute('aria-label');
}

function displayTooltip(_targetEl, _content, _options) {}

function getLanguage() {
  return (typeof I18n !== 'undefined' && I18n.currentLocale) || document.documentElement.lang || 'en';
}

async function loadMathJax() { return window.MathJax || null; } // see math.js
async function loadPdfJs() { return window.pdfjsLib || null; }
async function loadPrism() { return window.Prism || null; }
