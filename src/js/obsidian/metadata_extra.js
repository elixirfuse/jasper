/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/metadata_extra.js
   Part of the Obsidian API shim: the metadata cache members plugins use to
   list tags, link suggestions, ignored files and a note's blocks.
   Loads after metadata_cache.js and utils.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Links inside properties. `key` is the property, with `.` and the index or
// name for a value deeper down (`related.0`). Same two forms as Obsidian: a
// value that is one [[link]], or one [text](path).
function _frontmatterLinks(frontmatter) {
  const out = [];
  let left = 20000; // a synced note can alias one YAML node many times over
  const walk = (value, key, depth) => {
    if (left-- <= 0 || depth > 50) return;
    if (typeof value === 'string') {
      const found = _wholeLink(value);
      if (found) out.push({ key, ...found, original: value });
    } else if (value && typeof value === 'object') {
      for (const [k, v] of Object.entries(value)) walk(v, key ? `${key}.${k}` : k, depth + 1);
    }
  };
  walk(frontmatter, '', 0);
  return out;
}

function _wholeLink(text) {
  if (text.startsWith('[[') && text.endsWith(']]')) {
    const inner = text.slice(2, -2);
    if (!inner || inner.includes(']]')) return null;
    const pipe = inner.indexOf('|');
    const link = (pipe === -1 ? inner : inner.slice(0, pipe)).trim();
    return { link, displayText: pipe === -1 ? link : inner.slice(pipe + 1).trim() };
  }
  const md = text.length < 4096 && /^\[([^\]]*)\]\(([^()\s]+)\)$/.exec(text);
  if (!md || /^[a-z][a-z0-9+.-]*:/i.test(md[2]) || md[2].startsWith('//')) return null;
  try { return { link: decodeURI(md[2]), displayText: md[1] }; } catch (_) { return null; }
}

// ── Blocks ────────────────────────────────────────────────────────────

// app.metadataCache.blockCache: a note as blocks of text with their position.
class BlockCache {
  constructor(app) {
    this.app = app;
    this._byPath = new Map();
  }
  // `context` can stop a long run (`isCancelled`); one note is read at once
  // here. null for anything but a note.
  async getForFile(_context, file) {
    if (String(file?.extension || '').toLowerCase() !== 'md') return null;
    const text = String(await this.app.vault.cachedRead(file) ?? '');
    const cache = this.app.metadataCache.getFileCache(file);
    const known = this._byPath.get(file.path);
    if (known && known.text === text && known.cache === cache) return known.value;
    const value = { file, blocks: _blocksOf(text, cache) };
    if (this._byPath.size >= 50) this._byPath.delete(this._byPath.keys().next().value);
    this._byPath.set(file.path, { text, cache, value });
    return value;
  }
}

function _blocksOf(text, cache) {
  const ids = Object.values(cache?.blocks || {});
  const block = (section, extra = {}) => {
    const { start, end } = section.position;
    const display = text.slice(start.offset, end.offset);
    const node = { type: section.type, position: section.position, children: [], ...extra };
    const id = section.id || ids.find(b => b.position.end.offset === end.offset)?.id;
    if (id) node.id = id;
    return { display, node };
  };
  const headings = cache?.headings || [];
  const out = [];
  for (const section of cache?.sections || []) {
    if (section.type === 'heading') {
      const h = headings.find(x => x.position.start.offset === section.position.start.offset);
      const { start, end } = section.position;
      const lead = /^#+\s*/.exec(text.slice(start.offset, end.offset))?.[0].length || 0;
      out.push(block(section, {
        depth: h?.level || 1,
        children: [{
          type: 'text', value: h?.heading ?? '',
          position: { start: { line: start.line, col: start.col + lead, offset: start.offset + lead }, end },
        }],
      }));
    } else {
      // The index made in the page while typing calls a list a paragraph.
      const { start, end } = section.position;
      const items = (cache.listItems || [])
        .filter(i => i.position.start.offset >= start.offset && i.position.start.offset < end.offset);
      out.push(block(items.length ? { ...section, type: 'list' } : section));
      for (const item of items) out.push(block({ ...item, type: 'listItem' }));
    }
  }
  return out;
}

// ── Cache-wide lists ──────────────────────────────────────────────────

Object.defineProperties(MetadataCache.prototype, Object.getOwnPropertyDescriptors({
  get blockCache() { return (this._blockCache ||= new BlockCache(this.app)); },

  // Settings > Files and links > Excluded files.
  isUserIgnored(path) {
    return typeof _isExcluded === 'function' && _isExcluded(String(path || ''));
  },

  // { '#tag': uses }. A nested tag counts for its parents too, and spellings
  // that differ only in case are one tag, under the most used spelling.
  getTags() {
    const counts = new Map();
    for (const file of this.app.vault.getMarkdownFiles()) {
      if (this.isUserIgnored(file.path)) continue;
      const cache = this.getFileCache(file);
      for (const tag of (cache && getAllTags(cache)) || []) {
        const parts = tag.replace(/\/$/, '').split('/');
        for (let n = parts.length; n > 0; n--) {
          const name = parts.slice(0, n).join('/');
          if (name !== '#') counts.set(name, (counts.get(name) || 0) + 1);
        }
      }
    }
    const merged = new Map();
    for (const [tag, count] of counts) {
      const key = tag.toLowerCase();
      const seen = merged.get(key);
      if (!seen) merged.set(key, { tag, count, max: count });
      else {
        seen.count += count;
        if (count > seen.max) { seen.max = count; seen.tag = tag; }
      }
    }
    return Object.fromEntries([...merged.values()].map(m => [m.tag, m.count]));
  },

  // What the [[ popup offers: every file, each alias, and names that are
  // linked to but do not exist.
  getLinkSuggestions() {
    const out = [];
    for (const file of this.app.vault.getFiles()) {
      if (this.isUserIgnored(file.path)) continue;
      const path = file.extension === 'md' ? file.path.slice(0, -3) : file.path;
      out.push({ file, path });
      const fm = file.extension === 'md' ? this.getFileCache(file)?.frontmatter : null;
      for (const alias of (fm && parseFrontMatterAliases(fm)) || []) out.push({ file, path, alias });
    }
    const missing = new Set();
    for (const links of Object.values(this.unresolvedLinks)) for (const name of Object.keys(links || {})) missing.add(name);
    for (const path of missing) out.push({ file: null, path });
    return out;
  },
}));
