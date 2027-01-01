// Block & embed CM6 WidgetTypes for Live Preview.

import { WidgetType } from "@codemirror/view";
import { buildVaultMediaUrl, isSafeUrl, livePreviewConfigFacet, sanitizeFragmentHtml } from "./state.js";
import { focusWidgetSource, makeEditButton } from "./widgets_inline.js";

export class FrontmatterFoldWidget extends WidgetType {
  constructor(from, to) {
    super();
    this.from = from;
    this.to = to;
  }
  eq(other) {
    return other instanceof FrontmatterFoldWidget && other.from === this.from && other.to === this.to;
  }
  // Nothing visible: the properties panel shows the frontmatter (Obsidian has
  // no YAML marker either). The caret at the start of the note reveals the
  // source, since the selection then overlaps this range.
  toDOM() {
    const div = document.createElement("div");
    div.className = "cm-lp-frontmatter-fold";
    div.setAttribute("aria-hidden", "true");
    return div;
  }
  ignoreEvent() {
    return false;
  }
  get estimatedHeight() {
    return 0;
  }
}

export class HrWidget extends WidgetType {
  constructor(from, to) {
    super();
    this.from = from;
    this.to = to;
  }
  eq(other) {
    return other instanceof HrWidget && other.from === this.from && other.to === this.to;
  }
  toDOM(view) {
    const div = document.createElement("div");
    div.className = "cm-lp-hr";
    div.appendChild(document.createElement("hr"));
    div.addEventListener("click", () => {
      view.dispatch({ selection: { anchor: this.from, head: this.to } });
      view.focus();
    });
    return div;
  }
  ignoreEvent() {
    return false;
  }
  get estimatedHeight() {
    return 20;
  }
}

export class MermaidBlockWidget extends WidgetType {
  constructor(code, from, to) {
    super();
    this.code = code;
    this.from = from;
    this.to = to;
    this._handle = null;
  }
  eq(other) {
    return other instanceof MermaidBlockWidget && other.code === this.code && other.from === this.from;
  }
  toDOM(view) {
    const wrap = document.createElement("div");
    wrap.className = "cm-preview-code-block cm-embed-block cm-lang-mermaid";
    const host = document.createElement("div");
    host.className = "mermaid-diagram";
    const fallbackPre = document.createElement("pre");
    const fallbackCode = document.createElement("code");
    fallbackCode.className = "language-mermaid";
    fallbackCode.textContent = this.code;
    fallbackPre.appendChild(fallbackCode);
    wrap.appendChild(fallbackPre);
    wrap.appendChild(makeEditButton(view, this.from));
    wrap.addEventListener("click", (e) => {
      // Pele's zoom panel lives inside the host: its clicks must zoom, not
      // swap the diagram for its source. (Pele already stops the click that
      // ends a drag-to-pan.)
      if (e.target.closest(".cm-lp-edit-btn, .pele-zoom")) return;
      view.dispatch({ selection: { anchor: this.from } });
      view.focus();
    });
    this._mountMermaid(wrap, host, fallbackPre);
    return wrap;
  }
  async _mountMermaid(wrap, host, fallbackPre) {
    try {
      if (typeof globalThis._ensureMermaidLoaded === "function") {
        await globalThis._ensureMermaidLoaded();
      }
      if (!wrap.isConnected || !globalThis.pele?.mount) return;
      fallbackPre.replaceWith(host);
      this._handle = globalThis.pele.mount(host, this.code, {
        links: false,
        images: false,
        sanitize: (svg) =>
          typeof globalThis._sanitizeDiagramSvg === "function"
            ? globalThis._sanitizeDiagramSvg(svg)
            : sanitizeFragmentHtml(svg),
        onError: () => {
          host.classList.add("mermaid-diagram-error");
          host.before(fallbackPre);
        },
      });
    } catch (_) {}
  }
  destroy() {
    if (this._handle && typeof this._handle.destroy === "function") {
      try { this._handle.destroy(); } catch (_) {}
      this._handle = null;
    }
  }
  ignoreEvent(event) {
    // Keep CM's mousedown (which moves the caret into the block and swaps
    // the diagram for its source) away from Pele's zoom panel, and from the
    // diagram while it is zoomed, so drag-to-pan works. Pele marks the
    // zoomed state with a grab cursor on the SVG and clears it on reset.
    const t = event.target;
    if (!(t instanceof Element)) return false;
    if (t.closest(".pele-zoom")) return true;
    const svg = t.closest("svg.pele");
    return !!svg && /^grab/.test(svg.style.cursor);
  }
  get estimatedHeight() {
    return 140;
  }
}

// A fence whose language a community plugin registered with
// registerMarkdownCodeBlockProcessor (Dataview, Tasks, ...). The body is
// rendered by the same wrapper the reading view runs
// (postprocessors.js _renderPluginCodeBlock); the edit button shows the
// source, as in Obsidian. Clicks inside stay with the plugin's output
// (task checkboxes, links), so CM never handles them.
export class PluginCodeBlockWidget extends WidgetType {
  constructor(lang, code, from) {
    super();
    this.lang = lang;
    this.code = code;
    this.from = from;
  }
  // Position is left out on purpose: typing above the block must not rerun
  // the plugin's query on every keystroke.
  eq(other) {
    return other instanceof PluginCodeBlockWidget && other.lang === this.lang && other.code === this.code;
  }
  toDOM(view) {
    const wrap = document.createElement("div");
    wrap.className = "cm-preview-code-block cm-embed-block cm-lp-plugin-block markdown-rendered";
    wrap.dataset.lang = this.lang;
    const host = document.createElement("div");
    host.className = "cm-lp-plugin-block-body";
    wrap.appendChild(host);
    wrap.appendChild(makeEditButton(view, this.from));
    wrap._lpHost = host;
    const render = globalThis._renderPluginCodeBlock;
    if (typeof render !== "function") {
      host.textContent = this.code;
      return wrap;
    }
    const cfg = view.state.facet(livePreviewConfigFacet);
    const sourcePath = typeof cfg.getActivePath === "function" ? cfg.getActivePath() || "" : "";
    const codeLines = this.code === "" ? 0 : this.code.split("\n").length;
    // Recomputed per call: the block moves as the user types above it.
    const sectionInfo = () => {
      let pos;
      try { pos = view.posAtDOM(wrap); } catch (_) { return null; }
      const doc = view.state.doc;
      const lineStart = doc.lineAt(Math.min(pos, doc.length)).number - 1;
      return { text: doc.toString(), lineStart, lineEnd: lineStart + codeLines + 1 };
    };
    Promise.resolve()
      .then(() => render(host, this.lang, this.code, sourcePath, sectionInfo))
      .catch((err) => console.warn("[live-preview] plugin code block failed", err));
    return wrap;
  }
  destroy(dom) {
    if (typeof globalThis._unloadPluginCodeBlock === "function") {
      globalThis._unloadPluginCodeBlock(dom?._lpHost);
    }
  }
  ignoreEvent() {
    return true;
  }
  get estimatedHeight() {
    return 120;
  }
}

export class CalloutBlockWidget extends WidgetType {
  constructor(callout, rawMarkdown, callbacks) {
    super();
    this.callout = callout;
    this.rawMarkdown = rawMarkdown;
    this.callbacks = callbacks;
  }
  eq(other) {
    return other instanceof CalloutBlockWidget && other.rawMarkdown === this.rawMarkdown;
  }
  toDOM(view) {
    const c = this.callout;
    const outer = document.createElement("div");
    outer.className = "cm-embed-block cm-callout";
    const box = document.createElement("div");
    box.className = "callout";
    box.setAttribute("data-callout", c.callout_type);
    if (c.fold) {
      box.setAttribute("data-callout-fold", c.fold);
      if (c.fold === "-") box.classList.add("is-collapsed");
    }

    const titleEl = document.createElement("div");
    titleEl.className = "callout-title";
    titleEl.setAttribute("dir", "auto");
    const icon = document.createElement("span");
    icon.className = "callout-icon";
    // Vendored Lucide markup keyed by type, never note text.
    icon.innerHTML = calloutIconSvg(c.callout_type);
    const titleInner = document.createElement("div");
    titleInner.className = "callout-title-inner";
    titleInner.textContent = c.title;
    titleEl.append(icon, titleInner);

    if (c.fold) {
      const foldEl = document.createElement("span");
      foldEl.className = "callout-fold";
      foldEl.innerHTML = `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><polyline points="6 9 12 15 18 9"/></svg>`;
      titleEl.appendChild(foldEl);
      titleEl.addEventListener("click", (e) => {
        e.stopPropagation();
        box.classList.toggle("is-collapsed");
      });
    }

    const contentEl = document.createElement("div");
    contentEl.className = "callout-content";
    contentEl.setAttribute("dir", "auto");
    const bodyText = stripQuotePrefixes(this.rawMarkdown.split("\n").slice(1).join("\n"));
    if (bodyText.trim()) {
      const p = document.createElement("p");
      p.textContent = bodyText;
      contentEl.appendChild(p);
      this._upgradeBody(contentEl, bodyText);
    }

    box.append(titleEl, contentEl);
    outer.append(box, makeEditButton(view, c.from));
    outer.addEventListener("click", (e) => {
      if (e.target.closest(".cm-lp-edit-btn") || e.target.closest(".callout-title") || e.target.closest("a")) return;
      focusWidgetSource(view, outer, c.from);
    });
    return outer;
  }
  async _upgradeBody(contentEl, bodyText) {
    const fn = this.callbacks?.renderMarkdownFragment;
    if (typeof fn !== "function") return;
    try {
      const html = await fn(bodyText, this.callbacks?.getActivePath?.());
      if (contentEl.isConnected && html) {
        contentEl.innerHTML = sanitizeFragmentHtml(html);
      }
    } catch (_) {}
  }
  // Left to CM6, the mousedown on a link moved the caret into the callout,
  // which swapped it for its source before the click arrived.
  ignoreEvent(e) {
    return e.type === "mousedown" && !!e.target?.closest?.("a");
  }
  get estimatedHeight() {
    return 72;
  }
}

export class TableBlockWidget extends WidgetType {
  constructor(table, rawSlice, callbacks) {
    super();
    this.table = table;
    this.rawSlice = rawSlice;
    this.callbacks = callbacks;
  }
  eq(other) {
    return other instanceof TableBlockWidget && other.rawSlice === this.rawSlice && other.table.from === this.table.from;
  }
  toDOM(view) {
    const t = this.table;
    const outer = document.createElement("div");
    outer.className = "cm-embed-block cm-table-widget";
    const wrapper = document.createElement("div");
    wrapper.className = "table-wrapper";
    const tableEl = document.createElement("table");

    const thead = document.createElement("thead");
    const hr = document.createElement("tr");
    t.headers.forEach((cell, idx) => {
      const th = document.createElement("th");
      applyAlign(th, t.alignments[idx]);
      renderCellText(th, cell.text);
      th.addEventListener("click", (e) => this._onCellClick(e, view, cell));
      hr.appendChild(th);
    });
    thead.appendChild(hr);
    tableEl.appendChild(thead);

    const tbody = document.createElement("tbody");
    for (const row of t.rows) {
      const tr = document.createElement("tr");
      row.forEach((cell, idx) => {
        const td = document.createElement("td");
        applyAlign(td, t.alignments[idx]);
        renderCellText(td, cell.text);
        td.addEventListener("click", (e) => this._onCellClick(e, view, cell));
        tr.appendChild(td);
      });
      tbody.appendChild(tr);
    }
    tableEl.appendChild(tbody);
    wrapper.appendChild(tableEl);
    outer.append(wrapper, makeEditButton(view, t.from));
    return outer;
  }
  // Links are opened here too: ignoreEvent keeps the mousedown from the
  // editor, whose own link handler needs it to tell a click from a drag.
  _onCellClick(e, view, cell) {
    e.stopPropagation();
    const link = e.target.closest(".cm-lp-wikilink");
    if (link) {
      e.preventDefault();
      this.callbacks?.onLinkClick?.(link.getAttribute("data-wikilink"));
      return;
    }
    view.dispatch({ selection: { anchor: cell.from } });
    view.focus();
  }
  // A cell click places the caret itself (above). Left to CM6, the mousedown
  // put the caret at the table's edge first, which switched the table to
  // source before the click reached the cell.
  ignoreEvent(e) {
    return e.type === "mousedown" && !!(e.target && e.target.closest && e.target.closest("td, th"));
  }
  get estimatedHeight() {
    return 44 + this.table.rows.length * 34;
  }
}

export class ImageEmbedWidget extends WidgetType {
  constructor(opts) {
    super();
    this.src = opts.src;
    this.alt = opts.alt || "";
    this.width = opts.width || null;
    this.height = opts.height || null;
    this.invert = !!opts.invert;
    this.from = opts.from;
    this.to = opts.to;
    this.isBlock = !!opts.isBlock;
  }
  eq(other) {
    return (
      other instanceof ImageEmbedWidget &&
      other.src === this.src &&
      other.width === this.width &&
      other.height === this.height &&
      other.invert === this.invert &&
      other.isBlock === this.isBlock
    );
  }
  toDOM(view) {
    const tag = this.isBlock ? "div" : "span";
    const wrap = document.createElement(tag);
    wrap.className = "cm-lp-image-embed" + (this.isBlock ? " cm-embed-block" : "");
    if (!this.src || !isSafeUrl(this.src)) {
      wrap.textContent = this.alt || "Image";
      return wrap;
    }
    const img = document.createElement("img");
    img.src = this.src;
    img.alt = this.alt;
    img.loading = "lazy";
    if (this.width) img.width = this.width;
    if (this.height) img.height = this.height;
    if (this.invert) img.classList.add("img-invert");
    wrap.appendChild(img);
    wrap.appendChild(makeEditButton(view, this.from));
    return wrap;
  }
  ignoreEvent() {
    return false;
  }
  get estimatedHeight() {
    return this.isBlock ? 180 : 24;
  }
}

export class NoteEmbedWidget extends WidgetType {
  constructor(target, resolvedPath, callbacks, from, to) {
    super();
    this.target = target;
    this.resolvedPath = resolvedPath;
    this.callbacks = callbacks;
    this.from = from;
    this.to = to;
  }
  eq(other) {
    return other instanceof NoteEmbedWidget && other.target === this.target && other.resolvedPath === this.resolvedPath;
  }
  toDOM(view) {
    const outer = document.createElement("div");
    outer.className = "cm-embed-block cm-lp-note-embed internal-embed markdown-embed";
    const openLink = (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.callbacks?.onLinkClick?.(this.target);
    };
    // A heading/block embed shows only that section, headed by its own
    // heading, with an open-link button instead of a `Note#Heading` title bar
    // (Obsidian). A whole-note embed keeps the note title.
    const isSection = this.target.includes("#");
    const parts = [];
    if (isSection) {
      outer.classList.add("is-section");
      const open = document.createElement("button");
      open.type = "button";
      open.className = "cm-lp-embed-open-btn";
      open.setAttribute("aria-label", typeof I18n !== "undefined" ? I18n.t("editor.embed_open_link") : "Open link");
      open.innerHTML = lucideSvg("maximize-2", 14);
      open.addEventListener("mousedown", (e) => e.preventDefault());
      open.addEventListener("click", openLink);
      parts.push(open);
    } else {
      const title = document.createElement("div");
      title.className = "cm-lp-note-embed-title";
      title.textContent = this.target;
      title.addEventListener("click", openLink);
      parts.push(title);
    }
    const body = document.createElement("div");
    body.className = "cm-lp-note-embed-body markdown-rendered";
    body.textContent = this.resolvedPath ? "Loading…" : "Not created yet";
    outer.append(...parts, body, makeEditButton(view, this.from));
    // `api` is a top-level `const` in a classic script, so it is NOT a
    // globalThis property: reading `globalThis.api` here was always undefined,
    // the request never went out and the card said "Loading…" forever. The
    // renderer arrives through the editor's callbacks (editor_ui.js) instead.
    const renderMarkdown = this.callbacks?.renderMarkdown;
    if (!this.resolvedPath) {
      // Unresolved: the "Not created yet" text stays.
    } else if (!/\.md$/i.test(this.resolvedPath) || typeof renderMarkdown !== "function") {
      // A canvas/base/other file has no Markdown to transclude: title only.
      body.remove();
    } else {
      const hash = this.target.indexOf("#");
      const subpath = hash < 0 ? null : this.target.slice(hash + 1).split("|")[0];
      renderMarkdown(this.resolvedPath, subpath).then(async (html) => {
        if (!body.isConnected) return;
        body.innerHTML = sanitizeFragmentHtml(html);
        if (typeof globalThis._rewriteMediaSrcs === "function") await globalThis._rewriteMediaSrcs(body);
      }).catch(() => {
        if (body.isConnected) body.textContent = "Preview unavailable";
      });
    }
    return outer;
  }
  ignoreEvent() {
    return false;
  }
  get estimatedHeight() {
    return 96;
  }
}

// Obsidian's default callout icons (Lucide), by type and alias. Unknown
// types fall back to the note icon, as in Obsidian.
const CALLOUT_ICONS = {
  note: "pencil",
  abstract: "clipboard-list", summary: "clipboard-list", tldr: "clipboard-list",
  info: "info",
  todo: "circle-check",
  tip: "flame", hint: "flame", important: "flame",
  success: "check", check: "check", done: "check",
  question: "circle-help", help: "circle-help", faq: "circle-help",
  warning: "triangle-alert", caution: "triangle-alert", attention: "triangle-alert",
  failure: "x", fail: "x", missing: "x",
  danger: "zap", error: "zap",
  bug: "bug",
  example: "list",
  quote: "quote", cite: "quote",
};

function lucideSvg(name, size) {
  const icons = globalThis.__jasperLucideIcons;
  const inner = icons && Object.prototype.hasOwnProperty.call(icons, name) ? icons[name] : null;
  if (!inner) {
    return `<svg viewBox="0 0 24 24" width="${size}" height="${size}" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><line x1="12" y1="16" x2="12" y2="12"/><line x1="12" y1="8" x2="12.01" y2="8"/></svg>`;
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="${size}" height="${size}" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="svg-icon lucide-${name}">${inner}</svg>`;
}

export function calloutIconSvg(type) {
  const key = String(type || "").toLowerCase();
  const name = Object.prototype.hasOwnProperty.call(CALLOUT_ICONS, key) ? CALLOUT_ICONS[key] : "pencil";
  return lucideSvg(name, 16);
}

const IMG_EXT_RE = /\.(png|jpe?g|gif|webp|svg|bmp|ico|avif)$/i;
export function isImageTarget(target) {
  const clean = (target || "").split("#")[0];
  return IMG_EXT_RE.test(clean);
}

export function resolveEmbedMediaUrl(target, resolvedLinks, resourcePrefix) {
  return buildVaultMediaUrl(target.split("#")[0], resolvedLinks, resourcePrefix);
}

function stripQuotePrefixes(s) {
  return s.replace(/^[ \t]{0,3}(?:>[ \t]?)+/gm, "");
}

function applyAlign(el, align) {
  if (align && align !== "none") el.style.textAlign = align;
}

function renderCellText(el, text) {
  // Safe pure-DOM inline renderer for table cells (no raw innerHTML).
  const re = /(\*\*[^*]+\*\*|\*[^*]+\*|`[^`]+`|==[^=]+==|~~[^~]+~~|\[\[[^\]]+\]\])/g;
  let last = 0;
  let m;
  while ((m = re.exec(text)) !== null) {
    if (m.index > last) el.appendChild(document.createTextNode(text.slice(last, m.index)));
    const tok = m[0];
    if (tok.startsWith("**")) {
      const s = document.createElement("strong");
      s.textContent = tok.slice(2, -2);
      el.appendChild(s);
    } else if (tok.startsWith("*")) {
      const em = document.createElement("em");
      em.textContent = tok.slice(1, -1);
      el.appendChild(em);
    } else if (tok.startsWith("`")) {
      const c = document.createElement("code");
      c.textContent = tok.slice(1, -1);
      el.appendChild(c);
    } else if (tok.startsWith("==")) {
      const mk = document.createElement("mark");
      mk.textContent = tok.slice(2, -2);
      el.appendChild(mk);
    } else if (tok.startsWith("~~")) {
      const del = document.createElement("del");
      del.textContent = tok.slice(2, -2);
      el.appendChild(del);
    } else if (tok.startsWith("[[")) {
      const inner = tok.slice(2, -2);
      const pipe = inner.indexOf("|");
      const target = (pipe === -1 ? inner : inner.slice(0, pipe)).trim();
      const label = pipe === -1 ? target : inner.slice(pipe + 1);
      const sp = document.createElement("span");
      sp.className = "cm-lp-wikilink";
      sp.setAttribute("data-wikilink", target);
      sp.textContent = label;
      el.appendChild(sp);
    }
    last = m.index + tok.length;
  }
  if (last < text.length) el.appendChild(document.createTextNode(text.slice(last)));
}
