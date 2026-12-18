/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/genui.js
   ```openui note blocks (the off-by-default `genui` core plugin).

   A fence tagged `openui` holds an OpenUI Lang program, usually written by
   an outside agent (the prompt is in Settings > Core plugins > genui). Rust
   parses and evaluates it with genui-lang against Jasper's display-only
   component library (src-tauri/src/genui/) and returns a { type, props }
   tree. This file draws that tree.

   Security: post-processor output is never sanitized again, and the tree is
   derived from untrusted vault text. So the tree is drawn with createElement
   and textContent ONLY: no innerHTML, no attribute named by the tree, no URL
   but a wikilink target (the same `a[data-wikilink]` the markdown renderer
   emits, handled by reading_view.js's click handler, which refuses schemes).
   Enum props become class names only after an allowlist check. Unknown
   types are dropped. Depth and node count are capped here as well, though
   genui already bounds both.
   ═══════════════════════════════════════════════════════ */

'use strict';

// pulldown-cmark emits `language-openui` for a ```openui info string;
// highlight.js has no openui grammar, so it leaves these fences alone.
const _GENUI_SELECTOR = 'pre > code.language-openui';

const _GENUI_MAX_DEPTH = 64;
const _GENUI_MAX_NODES = 5000;
const _GENUI_MAX_ROWS = 1000;

const _GENUI_TAG_COLORS = new Set(['gray', 'green', 'red', 'yellow', 'blue']);
const _GENUI_TEXT_VARIANTS = new Set(['body', 'heading', 'muted']);
const _GENUI_CALLOUT_KINDS = new Set(['info', 'success', 'warning', 'danger']);

// <pre> elements already handled, so a second sweep over the same DOM (the
// reading view can re-run post-processors) does not add a second error note.
const _genuiDone = new WeakSet();

function _genuiEnabled() {
  return !!(typeof state !== 'undefined' && state.corePluginStates && state.corePluginStates.genui);
}

function _genuiEl(tag, cls) {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  return el;
}

// A prop as display text. Objects (an unexpected component in a text slot)
// render as nothing rather than "[object Object]".
function _genuiText(v) {
  if (typeof v === 'string') return v;
  if (typeof v === 'number' || typeof v === 'boolean') return String(v);
  return '';
}

function _genuiIsNode(v) {
  return v !== null && typeof v === 'object' && !Array.isArray(v) && typeof v.type === 'string';
}

function _genuiProps(node) {
  const p = node.props;
  return p !== null && typeof p === 'object' && !Array.isArray(p) ? p : {};
}

function _genuiAppendChildren(parent, list, depth, budget) {
  if (!Array.isArray(list)) return;
  for (const item of list) {
    const child = _genuiCell(item, depth, budget);
    if (child) parent.appendChild(child);
  }
}

// A slot that may hold a component or a plain value (children, table cells).
function _genuiCell(v, depth, budget) {
  if (_genuiIsNode(v)) return _genuiNode(v, depth, budget);
  const s = _genuiText(v);
  return s ? document.createTextNode(s) : null;
}

const _GENUI_BUILDERS = {
  Stack(p, d, b) {
    const el = _genuiEl('div', p.direction === 'row' ? 'genui-stack genui-row' : 'genui-stack');
    _genuiAppendChildren(el, p.children, d, b);
    return el;
  },
  Card(p, d, b) {
    const el = _genuiEl('section', 'genui-card');
    const title = _genuiEl('div', 'genui-card-title');
    title.textContent = _genuiText(p.title);
    el.appendChild(title);
    _genuiAppendChildren(el, p.children, d, b);
    return el;
  },
  Text(p) {
    const variant = _GENUI_TEXT_VARIANTS.has(p.variant) ? p.variant : 'body';
    const el = _genuiEl('p', 'genui-text genui-text--' + variant);
    el.textContent = _genuiText(p.text);
    return el;
  },
  Tag(p) {
    const color = _GENUI_TAG_COLORS.has(p.color) ? p.color : 'gray';
    const el = _genuiEl('span', 'genui-tag genui-tag--' + color);
    el.textContent = _genuiText(p.text);
    return el;
  },
  Metric(p) {
    const el = _genuiEl('div', 'genui-metric');
    for (const [cls, v] of [['genui-metric-label', p.label], ['genui-metric-value', p.value], ['genui-metric-caption', p.caption]]) {
      const s = _genuiText(v);
      if (!s) continue;
      const part = _genuiEl('div', cls);
      part.textContent = s;
      el.appendChild(part);
    }
    return el;
  },
  Progress(p) {
    const n = Number(p.value);
    const pct = Number.isFinite(n) ? Math.min(100, Math.max(0, n)) : 0;
    const el = _genuiEl('div', 'genui-progress');
    const label = _genuiEl('div', 'genui-progress-label');
    label.textContent = _genuiText(p.label) + ' ' + Math.round(pct) + '%';
    const track = _genuiEl('div', 'genui-progress-track');
    track.setAttribute('role', 'progressbar');
    track.setAttribute('aria-valuemin', '0');
    track.setAttribute('aria-valuemax', '100');
    track.setAttribute('aria-valuenow', String(Math.round(pct)));
    const fill = _genuiEl('div', 'genui-progress-fill');
    fill.style.width = pct + '%';
    track.appendChild(fill);
    el.append(label, track);
    return el;
  },
  Callout(p, d, b) {
    const kind = _GENUI_CALLOUT_KINDS.has(p.kind) ? p.kind : 'info';
    const el = _genuiEl('div', 'genui-callout genui-callout--' + kind);
    const title = _genuiText(p.title);
    if (title) {
      const t = _genuiEl('div', 'genui-callout-title');
      t.textContent = title;
      el.appendChild(t);
    }
    _genuiAppendChildren(el, p.children, d, b);
    return el;
  },
  List(p, d, b) {
    const el = _genuiEl(p.ordered === true ? 'ol' : 'ul', 'genui-list');
    if (!Array.isArray(p.items)) return el;
    for (const item of p.items) {
      if (++b.nodes > _GENUI_MAX_NODES) break;
      const li = _genuiEl('li');
      li.textContent = _genuiText(item);
      el.appendChild(li);
    }
    return el;
  },
  Table(p, d, b) {
    const cols = Array.isArray(p.columns)
      ? p.columns.filter(c => _genuiIsNode(c) && c.type === 'Col').map(_genuiProps)
      : [];
    const table = _genuiEl('table', 'genui-table');
    const headRow = _genuiEl('tr');
    let rows = 0;
    for (const c of cols) {
      const th = _genuiEl('th');
      th.textContent = _genuiText(c.label);
      headRow.appendChild(th);
      if (Array.isArray(c.data)) rows = Math.max(rows, c.data.length);
    }
    table.appendChild(_genuiEl('thead')).appendChild(headRow);
    const body = table.appendChild(_genuiEl('tbody'));
    for (let i = 0; i < Math.min(rows, _GENUI_MAX_ROWS); i++) {
      const tr = body.appendChild(_genuiEl('tr'));
      for (const c of cols) {
        const td = tr.appendChild(_genuiEl('td'));
        const cell = Array.isArray(c.data) ? _genuiCell(c.data[i], d, b) : null;
        if (cell) td.appendChild(cell);
      }
      if (b.nodes > _GENUI_MAX_NODES) break;
    }
    return table;
  },
  NoteLink(p) {
    const target = _genuiText(p.target).trim();
    if (!target) return null;
    // Same markup the markdown renderer emits for an unresolved [[link]]:
    // reading_view.js opens it, page_preview.js previews it. No new consumer.
    const a = _genuiEl('a', 'genui-notelink');
    a.setAttribute('href', '#');
    a.setAttribute('data-wikilink', target);
    a.textContent = _genuiText(p.label) || target;
    return a;
  },
};

function _genuiNode(node, depth, budget) {
  if (depth > _GENUI_MAX_DEPTH || ++budget.nodes > _GENUI_MAX_NODES) return null;
  // hasOwnProperty: a tree type of "constructor" or "__proto__" must not
  // reach Object.prototype.
  if (!Object.prototype.hasOwnProperty.call(_GENUI_BUILDERS, node.type)) return null;
  return _GENUI_BUILDERS[node.type](_genuiProps(node), depth + 1, budget);
}

// genui's `message`/`hint` are written for a model; the backend sends codes only.
function _genuiErrorNote(codes) {
  const el = _genuiEl('div', 'genui-error');
  el.textContent = I18n.t('genui.render_issues', { codes: codes.join(', ') });
  return el;
}

// Draw a render result into a new block element, or null when nothing renders.
function _genuiBuildBlock(res) {
  if (!res || !_genuiIsNode(res.root)) return null;
  const tree = _genuiNode(res.root, 0, { nodes: 0 });
  if (!tree) return null;
  const block = _genuiEl('div', 'genui-block');
  block.appendChild(tree);
  if (Array.isArray(res.errorCodes) && res.errorCodes.length) {
    block.appendChild(_genuiErrorNote(res.errorCodes));
  }
  return block;
}

async function _processGenui(containerEl) {
  if (!_genuiEnabled()) return;
  const codes = Array.from(containerEl.querySelectorAll(_GENUI_SELECTOR));
  for (const code of codes) {
    const pre = code.parentElement;
    if (!pre || _genuiDone.has(pre)) continue;
    _genuiDone.add(pre);
    let res;
    try {
      res = await api.genuiRender(code.textContent || '');
    } catch (err) {
      console.warn('[genui] render failed:', err);
      continue;
    }
    // The reading view may have re-rendered while we awaited.
    if (!pre.isConnected) continue;
    const block = _genuiBuildBlock(res);
    if (block) {
      pre.replaceWith(block);
    } else {
      // Nothing renders: keep the source visible, say why under it.
      const errorCodes = res && Array.isArray(res.errorCodes) && res.errorCodes.length ? res.errorCodes : ['no-root'];
      pre.after(_genuiErrorNote(errorCodes));
    }
  }
}

registerPostProcessor({
  name: 'genui',
  selector: _GENUI_SELECTOR,
  sortOrder: 100,
  run: _processGenui,
});
