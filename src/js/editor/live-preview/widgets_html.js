// Raw HTML in Live Preview: block-level HTML (`<details>…`) and a small set of
// inline elements (`<kbd>…</kbd>`) render as widgets, the way Obsidian's Live
// Preview shows them. Note text never reaches innerHTML unsanitized: every
// widget goes through sanitizeFragmentHtml (the app's DOMPurify config, whose
// data-* allowlist drops data-action and friends), and the widget roots carry
// `cm-lp-html`, which the app's delegated [data-action] handler ignores.

import { WidgetType } from "@codemirror/view";
import { sanitizeFragmentHtml } from "./state.js";
import { makeEditButton } from "./widgets_inline.js";

// CommonMark HTML block type 6 (the block-level tags), minus the ones that
// are only form/dialog chrome. A block starts with one of these at line start
// (up to 3 spaces) and runs to the next blank line.
const BLOCK_TAGS = new Set([
  "address", "article", "aside", "blockquote", "center", "details", "div",
  "dl", "dd", "dt", "figcaption", "figure", "footer", "h1", "h2", "h3", "h4",
  "h5", "h6", "header", "hr", "li", "nav", "ol", "p", "section", "summary",
  "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
]);
const BLOCK_START_RE = /^ {0,3}<\/?([A-Za-z][A-Za-z0-9]*)(?=[\s/>]|$)/;

// Inline elements rendered in place. One element per match, no nested tags
// inside (the inner text is shown as-is), so a stray `<` never swallows a line.
const INLINE_RE = /<(kbd|sup|sub|u|mark|span|b|i|em|strong|s|del|ins|small|abbr|cite|q|var|samp|font)\b[^<>\n]*>[^<>\n]*<\/\1\s*>|<br\s*\/?>/gi;

// Line ranges a raw-HTML match must never fall in: fenced code, math blocks,
// frontmatter. Built from the parsed doc so both parsers are honoured.
function codeLikeRanges(doc) {
  const out = [];
  if (doc.frontmatter) out.push([doc.frontmatter.from, doc.frontmatter.to]);
  for (const b of doc.blocks) {
    if (b.kind === "code_block" || b.kind === "math_block" || b.kind === "table" || b.kind === "callout") {
      out.push([b.from, b.to]);
    }
  }
  return out;
}

function inRanges(ranges, from, to) {
  for (const [f, t] of ranges) if (from < t && to > f) return true;
  return false;
}

// Memoized per parsed doc: the doc object is replaced on every text change
// (and on the Rust reconcile), so the scan runs once per edit, not once per
// selection change.
const blockCache = new WeakMap();
export function findHtmlBlocks(textDoc, doc) {
  const hit = blockCache.get(doc);
  if (hit && hit.text === textDoc) return hit.blocks;
  const skip = codeLikeRanges(doc);
  const blocks = [];
  for (let n = 1; n <= textDoc.lines; n++) {
    const line = textDoc.line(n);
    const m = BLOCK_START_RE.exec(line.text);
    if (!m || !BLOCK_TAGS.has(m[1].toLowerCase()) || inRanges(skip, line.from, line.to + 1)) continue;
    let end = line;
    while (end.number < textDoc.lines) {
      const next = textDoc.line(end.number + 1);
      if (!next.text.trim()) break;
      end = next;
    }
    blocks.push({ from: line.from, to: end.to });
    n = end.number;
  }
  blockCache.set(doc, { text: textDoc, blocks });
  return blocks;
}

// Inline HTML matches on the visible lines, minus code-like regions and the
// inline spans (code, math, comments) whose text is not HTML.
export function findInlineHtml(view, doc) {
  const textDoc = view.state.doc;
  const skip = codeLikeRanges(doc);
  for (const inl of doc.inlines) {
    if (inl.kind === "inline_code" || inl.kind === "inline_math" || inl.kind === "comment") {
      skip.push([inl.from, inl.to]);
    }
  }
  const out = [];
  for (const r of view.visibleRanges) {
    let pos = r.from;
    while (pos <= r.to) {
      const line = textDoc.lineAt(pos);
      if (line.text.includes("<")) {
        INLINE_RE.lastIndex = 0;
        let m;
        while ((m = INLINE_RE.exec(line.text)) !== null) {
          const from = line.from + m.index;
          const to = from + m[0].length;
          if (!inRanges(skip, from, to)) out.push({ from, to, html: m[0] });
        }
      }
      pos = line.to + 1;
    }
  }
  return out;
}

export class HtmlBlockWidget extends WidgetType {
  constructor(html, from, to) {
    super();
    this.html = html;
    this.from = from;
    this.to = to;
  }
  eq(other) {
    return other instanceof HtmlBlockWidget && other.html === this.html && other.from === this.from;
  }
  toDOM(view) {
    const outer = document.createElement("div");
    outer.className = "cm-embed-block cm-lp-html cm-lp-html-block markdown-rendered";
    const body = document.createElement("div");
    body.innerHTML = sanitizeFragmentHtml(this.html);
    outer.append(body, makeEditButton(view, this.from));
    outer.addEventListener("click", (e) => {
      // <summary> toggles its <details>; links and the edit button act on
      // their own. Anything else drops the caret into the source.
      if (e.target.closest(".cm-lp-edit-btn, summary, a")) return;
      view.dispatch({ selection: { anchor: this.from } });
      view.focus();
    });
    return outer;
  }
  ignoreEvent() {
    return true;
  }
  get estimatedHeight() {
    return 28;
  }
}

export class HtmlInlineWidget extends WidgetType {
  constructor(html) {
    super();
    this.html = html;
  }
  eq(other) {
    return other instanceof HtmlInlineWidget && other.html === this.html;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-lp-html cm-lp-html-inline";
    span.innerHTML = sanitizeFragmentHtml(this.html);
    return span;
  }
  ignoreEvent() {
    return false;
  }
}
