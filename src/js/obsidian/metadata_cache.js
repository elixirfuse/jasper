/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/metadata_cache.js
   Synchronous MetadataCache mirror backed by Rust snapshot + watcher/save
   updates, with pure-JS fallback indexing for headless tests.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _loc(line, col, offset) {
  return { line, col, offset };
}

function _span(sl, sc, so, el, ec, eo) {
  return { start: _loc(sl, sc, so), end: _loc(el, ec, eo) };
}

function _isUriLike(target) {
  return /^[a-z][a-z0-9+.-]*:/i.test(target);
}

// `path` as written in the note `source`, from the vault root. Null when it
// leaves the vault.
function _joinRelative(source, path) {
  const parts = String(source || '').split('/').slice(0, -1);
  for (const seg of path.split('/')) {
    if (seg === '..') { if (!parts.length) return null; parts.pop(); }
    else if (seg && seg !== '.') parts.push(seg);
  }
  return parts.join('/');
}

class MetadataCache extends Events {
  constructor(app) {
    super();
    this.app = app;
    this._caches = new Map();
    this._fileStats = new Map();
    this.resolvedLinks = Object.create(null);
    this.unresolvedLinks = Object.create(null);
  }

  // frontmatterLinks is there only when a property holds a link, as in Obsidian.
  _setFrontmatter(cache, frontmatter) {
    cache.frontmatter = frontmatter;
    const links = typeof _frontmatterLinks === 'function' ? _frontmatterLinks(frontmatter) : [];
    if (links.length) cache.frontmatterLinks = links;
  }

  _hydrateDto(dto) {
    if (!dto || typeof dto !== 'object') return null;
    let frontmatter;
    if (typeof dto.frontmatterRaw === 'string') {
      try {
        const parsed = typeof parseYaml === 'function' ? parseYaml(dto.frontmatterRaw) : null;
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          frontmatter = parsed;
        }
      } catch (_) {
        // Fall back to simple key/value map from Rust when YAML has quirks.
      }
    }
    if (!frontmatter && dto.frontmatterFallback && typeof dto.frontmatterFallback === 'object') {
      frontmatter = { ...dto.frontmatterFallback };
    }
    const cache = {};
    if (frontmatter) this._setFrontmatter(cache, frontmatter);
    if (dto.frontmatterPosition) cache.frontmatterPosition = dto.frontmatterPosition;
    if (Array.isArray(dto.headings) && dto.headings.length) cache.headings = dto.headings;
    if (Array.isArray(dto.links) && dto.links.length) cache.links = dto.links;
    if (Array.isArray(dto.embeds) && dto.embeds.length) cache.embeds = dto.embeds;
    if (Array.isArray(dto.tags) && dto.tags.length) cache.tags = dto.tags;
    if (Array.isArray(dto.sections) && dto.sections.length) cache.sections = dto.sections;
    if (Array.isArray(dto.listItems) && dto.listItems.length) cache.listItems = dto.listItems;
    if (dto.blocks && Object.keys(dto.blocks).length) cache.blocks = dto.blocks;
    return cache;
  }

  _loadSnapshot(snapshot) {
    const before = new Map(this._caches);
    this._caches.clear();
    this._fileStats.clear();
    this.resolvedLinks = Object.create(null);
    this.unresolvedLinks = Object.create(null);
    if (!snapshot || typeof snapshot !== 'object') return;

    const stats = snapshot.fileStats || snapshot.file_stats || {};
    for (const [p, st] of Object.entries(stats)) {
      if (st && typeof st === 'object') {
        this._fileStats.set(p, {
          ctime: Number(st.ctime) || 0,
          mtime: Number(st.mtime) || 0,
          size: Number(st.size) || 0,
        });
      }
    }
    const files = snapshot.files || {};
    for (const [p, dto] of Object.entries(files)) {
      const hydrated = this._hydrateDto(dto);
      if (hydrated) this._caches.set(p, hydrated);
    }
    const resolved = snapshot.resolvedLinks || snapshot.resolved_links || {};
    for (const [src, targets] of Object.entries(resolved)) {
      this.resolvedLinks[src] = { ...(targets || {}) };
    }
    const unresolved = snapshot.unresolvedLinks || snapshot.unresolved_links || {};
    for (const [src, targets] of Object.entries(unresolved)) {
      this.unresolvedLinks[src] = { ...(targets || {}) };
    }
    // Plugins that already indexed (Dataview, Tasks) only re-read a file on its
    // own event, and the full index can arrive after they load.
    for (const [p, cache] of this._caches) {
      if (JSON.stringify(before.get(p)) === JSON.stringify(cache)) continue;
      const file = _heldFile(this.app.vault, p);
      this.trigger('changed', file, '', cache);
      this.trigger('resolve', file);
    }
    this.trigger('resolved');
  }

  _updateFileFromDto(path, updateDto) {
    if (!path) return;
    if (!updateDto || !updateDto.cache) {
      this._removeFile(path);
      return;
    }
    if (updateDto.stat) {
      this._fileStats.set(path, {
        ctime: Number(updateDto.stat.ctime) || 0,
        mtime: Number(updateDto.stat.mtime) || 0,
        size: Number(updateDto.stat.size) || 0,
      });
    }
    const hydrated = this._hydrateDto(updateDto.cache);
    if (hydrated) {
      this._caches.set(path, hydrated);
    }
    if (updateDto.resolved && Object.keys(updateDto.resolved).length) {
      this.resolvedLinks[path] = { ...updateDto.resolved };
    } else {
      delete this.resolvedLinks[path];
    }
    if (updateDto.unresolved && Object.keys(updateDto.unresolved).length) {
      this.unresolvedLinks[path] = { ...updateDto.unresolved };
    } else {
      delete this.unresolvedLinks[path];
    }
    const file = _heldFile(this.app.vault, path);
    this.trigger('changed', file, '', hydrated || {});
    this.trigger('resolve', file);
    this.trigger('resolved');
  }

  _removeFile(path) {
    if (!path) return;
    const prev = this._caches.get(path) || null;
    this._caches.delete(path);
    this._fileStats.delete(path);
    delete this.resolvedLinks[path];
    delete this.unresolvedLinks[path];
    for (const src of Object.keys(this.resolvedLinks)) {
      if (this.resolvedLinks[src] && Object.prototype.hasOwnProperty.call(this.resolvedLinks[src], path)) {
        delete this.resolvedLinks[src][path];
      }
    }
    const file = _heldFile(this.app.vault, path);
    this.trigger('deleted', file, prev);
    this.trigger('resolved');
  }

  // A file or folder moved: everything kept under the old path moves with it,
  // before plugins hear 'rename' (they key by TFile.path and read the cache
  // right then). The backend rewrote the links in other notes and the watcher
  // hides that write, so those notes are read again from its cache. Renaming
  // twice (the call and the event for it) finds nothing the second time.
  _renamePath(from, to) {
    if (!from || !to || from === to) return;
    this._links = null;
    const prefix = from + '/';
    const next = p => (p === from || p.startsWith(prefix) ? to + p.slice(from.length) : null);
    for (const map of [this._caches, this._fileStats]) {
      for (const [p, value] of [...map]) {
        if (next(p) === null) continue;
        map.delete(p);
        map.set(next(p), value);
      }
    }
    const rekey = (obj) => {
      let moved = false;
      for (const p of Object.keys(obj)) {
        if (next(p) === null) continue;
        const value = obj[p];
        delete obj[p];
        obj[next(p)] = value;
        moved = true;
      }
      return moved;
    };
    rekey(this.resolvedLinks);
    rekey(this.unresolvedLinks);
    const linking = Object.keys(this.resolvedLinks).filter(src => rekey(this.resolvedLinks[src] || {}));
    this._refetch(linking);
  }

  async _refetch(paths) {
    if (typeof api === 'undefined' || typeof api?.getFileCachedMetadata !== 'function') return;
    for (const path of paths) {
      try {
        const dto = await api.getFileCachedMetadata(path);
        // Nothing for this path (deleted meanwhile, not indexed) is not news.
        if (dto?.cache) this._updateFileFromDto(path, dto);
      } catch (_) { /* the entry we have stays */ }
    }
  }

  // Lightweight JS fallback parser for headless tests / immediate post-save
  // updates before Rust watcher settles.
  _indexLocal(path, content) {
    if (!path || typeof content !== 'string') return null;
    const lines = content.split('\n');
    const lineOffsets = [];
    let acc = 0;
    for (const l of lines) {
      lineOffsets.push(acc);
      acc += l.length + 1;
    }

    const cache = {};
    const sections = [];
    const headings = [];
    const links = [];
    const embeds = [];
    const tags = [];
    const listItems = [];
    const blocks = {};

    let startLine = 0;
    const fmInfo = typeof getFrontMatterInfo === 'function' ? getFrontMatterInfo(content) : null;
    if (fmInfo && fmInfo.exists) {
      try {
        const parsed = typeof parseYaml === 'function' ? parseYaml(fmInfo.frontmatter) : null;
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          this._setFrontmatter(cache, parsed);
        }
      } catch (_) {}
      // The span ends with the closing `---` line, which starts at `to`.
      const endLine = lineOffsets.indexOf(fmInfo.to);
      const fmPos = _span(0, 0, 0, endLine, lines[endLine].length, lineOffsets[endLine] + lines[endLine].length);
      cache.frontmatterPosition = fmPos;
      sections.push({ type: 'yaml', position: fmPos });
      startLine = Math.min(lines.length, endLine + 1);
    }

    let inFence = false;
    let paraStart = -1;
    const flushPara = (endL) => {
      if (paraStart === -1) return;
      sections.push({
        type: 'paragraph',
        position: _span(paraStart, 0, lineOffsets[paraStart], endL, lines[endL].length, lineOffsets[endL] + lines[endL].length),
      });
      paraStart = -1;
    };

    for (let i = startLine; i < lines.length; i++) {
      const line = lines[i];
      const trimmed = line.trim();
      if (/^(`{3,}|~{3,})/.test(trimmed)) {
        flushPara(i - 1);
        if (!inFence) {
          inFence = true;
          const startL = i;
          while (i + 1 < lines.length && !/^(`{3,}|~{3,})/.test(lines[i + 1].trim())) i++;
          if (i + 1 < lines.length) i++;
          inFence = false;
          sections.push({
            type: 'code',
            position: _span(startL, 0, lineOffsets[startL], i, lines[i].length, lineOffsets[i] + lines[i].length),
          });
        }
        continue;
      }
      if (!trimmed) {
        flushPara(i - 1);
        continue;
      }
      const hm = trimmed.match(/^(#{1,6})\s+(.+?)\s*$/);
      if (hm) {
        flushPara(i - 1);
        const pos = _span(i, 0, lineOffsets[i], i, line.length, lineOffsets[i] + line.length);
        headings.push({ heading: hm[2].replace(/\s+\^[a-zA-Z0-9-]+$/, '').trim(), level: hm[1].length, position: pos });
        sections.push({ type: 'heading', position: pos });
      } else {
        if (paraStart === -1) paraStart = i;
        const lm = line.match(/^(\s*)(?:[-*+]|\d+[.)])\s+(?:\[(.)\]\s+)?/);
        if (lm) {
          listItems.push({
            position: _span(i, 0, lineOffsets[i], i, line.length, lineOffsets[i] + line.length),
            parent: -i,
            ...(lm[2] !== undefined ? { task: lm[2] } : {}),
          });
        }
      }
      const bm = line.match(/\s\^([a-zA-Z0-9-]+)\s*$/);
      if (bm) {
        blocks[bm[1]] = {
          id: bm[1],
          position: _span(i, 0, lineOffsets[i], i, line.length, lineOffsets[i] + line.length),
        };
      }
      const strippedInline = line.replace(/`[^`]*`/g, (m) => ' '.repeat(m.length));
      for (const m of strippedInline.matchAll(/(!)?\[\[([^\]]+)\]\]/g)) {
        const inner = m[2];
        const pipe = inner.indexOf('|');
        // In a table the pipe is written `\|`.
        const link = (pipe === -1 ? inner : inner.slice(0, pipe).replace(/\\$/, '')).trim();
        const displayText = (pipe === -1 ? inner : inner.slice(pipe + 1)).trim();
        if (!link) continue;
        const col = m.index || 0;
        const entry = {
          link,
          original: m[0],
          displayText,
          position: _span(i, col, lineOffsets[i] + col, i, col + m[0].length, lineOffsets[i] + col + m[0].length),
        };
        if (m[1]) embeds.push(entry);
        else links.push(entry);
      }
      for (const m of strippedInline.matchAll(/(?:^|[\s(])(#([a-zA-Z_\p{L}][a-zA-Z0-9_/\-\p{L}\p{M}\u200c\u200d]*))/gu)) {
        const col = (m.index || 0) + m[0].indexOf('#');
        tags.push({
          tag: m[1],
          position: _span(i, col, lineOffsets[i] + col, i, col + m[1].length, lineOffsets[i] + col + m[1].length),
        });
      }
    }
    flushPara(lines.length - 1);

    if (headings.length) cache.headings = headings;
    if (links.length) cache.links = links;
    if (embeds.length) cache.embeds = embeds;
    if (tags.length) cache.tags = tags;
    if (sections.length) cache.sections = sections;
    if (listItems.length) cache.listItems = listItems;
    if (Object.keys(blocks).length) cache.blocks = blocks;

    this._caches.set(path, cache);
    this._fileStats.set(path, {
      ctime: this._fileStats.get(path)?.ctime || Date.now(),
      mtime: Date.now(),
      size: content.length,
    });
    const resMap = {};
    const unresMap = {};
    for (const ref of links) {
      const dest = this.getFirstLinkpathDest(ref.link, path);
      if (dest) resMap[dest.path] = (resMap[dest.path] || 0) + 1;
      else unresMap[ref.link] = (unresMap[ref.link] || 0) + 1;
    }
    if (Object.keys(resMap).length) this.resolvedLinks[path] = resMap;
    else delete this.resolvedLinks[path];
    if (Object.keys(unresMap).length) this.unresolvedLinks[path] = unresMap;
    else delete this.unresolvedLinks[path];

    const file = _heldFile(this.app.vault, path);
    this.trigger('changed', file, content, cache);
    this.trigger('resolve', file);
    this.trigger('resolved');
    return cache;
  }

  getCache(path) {
    if (typeof path !== 'string' || !path) return null;
    return this._caches.get(path) || null;
  }

  getFileCache(file) {
    const path = typeof file === 'string' ? file : file?.path;
    return this.getCache(path);
  }

  getFirstLinkpathDest(linkpath, sourcePath = '') {
    if (typeof linkpath !== 'string') return null;
    let raw = linkpath.trim();
    const pipe = raw.indexOf('|');
    if (pipe !== -1) raw = raw.slice(0, pipe).replace(/\\$/, '').trim();
    const hash = raw.indexOf('#');
    if (hash !== -1) raw = raw.slice(0, hash).trim();
    const caret = raw.indexOf('^');
    if (caret !== -1) raw = raw.slice(0, caret).trim();
    if (!raw || _isUriLike(raw)) return null;

    const index = this._linkIndex();
    const first = (key) => index.exact.get(key) ?? index.exact.get(key + '.md');
    // Written from the note's folder: looked for there and nowhere else, as in
    // link_path.rs.
    if (/^\.\.?\//.test(raw)) {
      const joined = _joinRelative(sourcePath, raw);
      const at = joined === null ? undefined : first(joined.toLowerCase());
      return at === undefined ? null : _heldFile(this.app.vault, at);
    }

    const clean = raw.replace(/^\/+/, '');
    const lower = clean.toLowerCase();
    // 1. Exact path match, 2. relative to the source's folder
    let hit = first(lower);
    if (hit === undefined && sourcePath && sourcePath.includes('/')) {
      hit = first(sourcePath.slice(0, sourcePath.lastIndexOf('/') + 1).toLowerCase() + lower);
    }
    // 3. Basename / stem match (shortest path wins)
    if (hit === undefined) {
      hit = (index.byName.get(lower) || []).slice().sort((a, b) => a.length - b.length || a.localeCompare(b))[0];
    }
    // 4. Partial path ([[Deep/Spec]] -> Projects/Deep/Spec.md): whole trailing
    // components, as link_resolver.rs, which the app's own links go through.
    if (hit === undefined && lower.includes('/')) hit = this._partialPathMatch(index, '/' + lower);
    return hit === undefined ? null : _heldFile(this.app.vault, hit);
  }

  _partialPathMatch(index, suffix) {
    const depth = p => p.split('/').length;
    const notMd = p => (/\.md$/i.test(p) ? 0 : 1);
    let best;
    index.lower.forEach((pl, i) => {
      const dot = pl.lastIndexOf('.');
      if (!pl.endsWith(suffix) && !(dot !== -1 && pl.slice(0, dot).endsWith(suffix))) return;
      const p = index.files[i];
      // Fewest folders, then notes before other files, then by name.
      const order = best === undefined ? -1 : (depth(p) - depth(best) || notMd(p) - notMd(best) || (p < best ? -1 : 1));
      if (order < 0) best = p;
    });
    return best;
  }

  // The file list prepared for lookups, kept until the list changes: replaced,
  // grown, or renamed in place (_renamePath drops it). A scan per link made
  // indexing one note cost links x files.
  _linkIndex() {
    const list = this.app._fileList || [];
    const kept = this._links;
    if (kept && kept.list === list && kept.len === list.length) return kept;
    const files = list.filter(p => !p.endsWith('/'));
    const lower = files.map(p => p.toLowerCase());
    const exact = new Map();
    const byName = new Map();
    const add = (name, p) => { byName.get(name)?.push(p) ?? byName.set(name, [p]); };
    files.forEach((p, i) => {
      if (!exact.has(lower[i])) exact.set(lower[i], p);
      const base = lower[i].slice(lower[i].lastIndexOf('/') + 1);
      add(base, p);
      if (base.endsWith('.md')) add(base.slice(0, -3), p);
    });
    this._links = { list, len: list.length, files, lower, exact, byName };
    return this._links;
  }

  fileToLinktext(file, sourcePath = '', omitMdExtension = true) {
    if (!file || !file.path) return '';
    void sourcePath;
    const isMd = file.extension === 'md' || file.path.toLowerCase().endsWith('.md');
    const strip = (p) => (omitMdExtension && isMd && p.toLowerCase().endsWith('.md') ? p.slice(0, -3) : p);
    const targetName = (file.name || file.path.split('/').pop()).toLowerCase();
    const files = (this.app._fileList || []).filter(p => !p.endsWith('/'));
    const sameName = files.filter(p => p.split('/').pop().toLowerCase() === targetName);
    if (sameName.length <= 1) {
      return strip(file.name || file.path.split('/').pop());
    }
    return strip(file.path);
  }

  getBacklinksForFile(file) {
    const targetPath = typeof file === 'string' ? file : file?.path;
    const data = new Map();
    if (!targetPath) return { data };
    for (const [src, targets] of Object.entries(this.resolvedLinks)) {
      if (!targets || !Object.prototype.hasOwnProperty.call(targets, targetPath)) continue;
      const cache = this._caches.get(src);
      const refs = [];
      for (const list of [cache?.links, cache?.embeds]) {
        if (!Array.isArray(list)) continue;
        for (const ref of list) {
          const dest = this.getFirstLinkpathDest(ref.link, src);
          if (dest && dest.path === targetPath) refs.push(ref);
        }
      }
      data.set(src, refs);
    }
    return { data };
  }

  getCachedFiles() {
    return Array.from(this._caches.keys());
  }

  getLinks() {
    return this.resolvedLinks;
  }

  getAllLinkResolutions() {
    return this.resolvedLinks;
  }
}
