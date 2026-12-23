// Block StateField, Inline ViewPlugin, AtomicRanges, and Rust IPC Sync Plugin.

import { Decoration, EditorView, ViewPlugin } from "@codemirror/view";
import { StateField } from "@codemirror/state";
import {
  editorFocusField,
  interactionStatePlugin,
  isSafeUrl,
  lineHasSelection,
  livePreviewConfigFacet,
  livePreviewDocField,
  overlapsSelection,
  pointerReleasedEffect,
  refreshPluginBlocksEffect,
  setFocusEffect,
  setRustLivePreviewEffect,
} from "./state.js";
import {
  BulletWidget,
  CheckboxWidget,
  CodeBlockFlairWidget,
  ExternalLinkIconWidget,
  HighlightColorSwatchWidget,
  MathWidget,
  QuoteBorderWidget,
} from "./widgets_inline.js";
import {
  CalloutBlockWidget,
  FrontmatterFoldWidget,
  HrWidget,
  ImageEmbedWidget,
  isImageTarget,
  MermaidBlockWidget,
  NoteEmbedWidget,
  PluginCodeBlockWidget,
  resolveEmbedMediaUrl,
  TableBlockWidget,
} from "./widgets_blocks.js";
import { MediaEmbedWidget, mediaEmbedKind } from "./widgets_media.js";
import { findHtmlBlocks, findInlineHtml, HtmlBlockWidget, HtmlInlineWidget } from "./widgets_html.js";

const DECO_HIDE = Decoration.replace({});

function blockOverlaps(replacedSpans, from, to) {
  for (const [bf, bt] of replacedSpans) {
    if (from < bt && to > bf) return true;
  }
  return false;
}

function buildBlockDecorations(state) {
  const { doc, resolvedLinks, resourcePrefix } = state.field(livePreviewDocField);
  const cfg = state.facet(livePreviewConfigFacet);
  const hasFocus = state.field(editorFocusField);
  const textDoc = state.doc;
  const decos = [];
  const replacedSpans = [];
  const docLen = textDoc.length;

  const pushBlockReplace = (from, to, widget) => {
    const f = Math.max(0, Math.min(from, docLen));
    const t = Math.max(f, Math.min(to, docLen));
    const inclusiveEnd = t < docLen;
    decos.push(Decoration.replace({ widget, block: true, inclusiveEnd }).range(f, t));
    replacedSpans.push([f, t]);
  };

  // The properties panel above the editor shows the frontmatter, so the YAML
  // is hidden outright (Obsidian). 'source' mode keeps it as plain text.
  const propsDisplay = typeof cfg.getPropertiesDisplay === "function" ? cfg.getPropertiesDisplay() : "visible";
  if (doc.frontmatter && propsDisplay !== "source") {
    const { from, to } = doc.frontmatter;
    if (!overlapsSelection(state, from, to, hasFocus)) {
      pushBlockReplace(from, to, new FrontmatterFoldWidget(from, to));
    }
  }

  // Fence languages a community plugin renders (Dataview, Tasks, ...).
  const pluginLangs = typeof globalThis._pluginCodeBlockLanguages === "function"
    ? globalThis._pluginCodeBlockLanguages()
    : null;

  for (const b of doc.blocks) {
    if (b.kind === "code_block" && !b.is_mermaid && pluginLangs && pluginLangs.has(b.lang)) {
      // Obsidian shows the processor's output as a block widget and the
      // fence source once the cursor enters it.
      if (!overlapsSelection(state, b.from, b.to, hasFocus)) {
        const code = textDoc.sliceString(b.code_from, b.code_to);
        pushBlockReplace(b.from, b.to, new PluginCodeBlockWidget(b.lang, code, b.from));
      }
    } else if (b.kind === "horizontal_rule") {
      if (!overlapsSelection(state, b.from, b.to, hasFocus)) {
        pushBlockReplace(b.from, b.to, new HrWidget(b.from, b.to));
      }
    } else if (b.kind === "callout") {
      if (!overlapsSelection(state, b.from, b.to, hasFocus)) {
        const raw = textDoc.sliceString(b.from, b.to);
        pushBlockReplace(b.from, b.to, new CalloutBlockWidget(b, raw, cfg));
      }
    } else if (b.kind === "table") {
      if (!overlapsSelection(state, b.from, b.to, hasFocus)) {
        const raw = textDoc.sliceString(b.from, b.to);
        pushBlockReplace(b.from, b.to, new TableBlockWidget(b, raw, cfg));
      }
    } else if (b.kind === "code_block" && b.is_mermaid) {
      if (!overlapsSelection(state, b.from, b.to, hasFocus)) {
        const code = textDoc.sliceString(b.code_from, b.code_to);
        pushBlockReplace(b.from, b.to, new MermaidBlockWidget(code, b.from, b.to));
      }
    } else if (b.kind === "math_block") {
      const tex = textDoc.sliceString(b.tex_from, b.tex_to).trim();
      const w = new MathWidget(tex, true, b.from, b.to);
      if (overlapsSelection(state, b.from, b.to, hasFocus)) {
        const endPos = Math.min(b.to, docLen);
        decos.push(Decoration.widget({ widget: w, block: true, side: 1 }).range(endPos));
      } else {
        pushBlockReplace(b.from, b.to, w);
      }
    }
  }

  // Raw HTML blocks (`<details>…`) render through the sanitizer when unfocused.
  for (const hb of findHtmlBlocks(textDoc, doc)) {
    if (blockOverlaps(replacedSpans, hb.from, hb.to) || overlapsSelection(state, hb.from, hb.to, hasFocus)) continue;
    pushBlockReplace(hb.from, hb.to, new HtmlBlockWidget(textDoc.sliceString(hb.from, hb.to), hb.from, hb.to));
  }

  // Standalone single-line image or note embeds become block widgets when unfocused.
  for (const inl of doc.inlines) {
    if (inl.kind === "wikilink" && inl.is_embed) {
      const line = textDoc.lineAt(Math.min(inl.from, docLen));
      const before = textDoc.sliceString(line.from, inl.from).trim();
      const after = textDoc.sliceString(inl.to, line.to).trim();
      if (!before && !after && !overlapsSelection(state, line.from, line.to, hasFocus)) {
        if (isImageTarget(inl.target)) {
          const src = resolveEmbedMediaUrl(inl.target, resolvedLinks, resourcePrefix);
          pushBlockReplace(line.from, line.to, new ImageEmbedWidget({
            src,
            alt: inl.display,
            width: inl.width,
            height: inl.height,
            invert: inl.invert,
            from: inl.from,
            to: inl.to,
            isBlock: true,
          }));
        } else if (mediaEmbedKind(inl.target)) {
          // Audio/video/PDF: a Markdown render of a binary file has nothing to show.
          pushBlockReplace(line.from, line.to, new MediaEmbedWidget({
            kind: mediaEmbedKind(inl.target),
            target: inl.target,
            src: resolveEmbedMediaUrl(inl.target, resolvedLinks, resourcePrefix),
            callbacks: cfg,
            from: inl.from,
            to: inl.to,
          }));
        } else {
          const resolved = Object.prototype.hasOwnProperty.call(resolvedLinks, inl.target)
            ? resolvedLinks[inl.target]
            : null;
          pushBlockReplace(line.from, line.to, new NoteEmbedWidget(inl.target, resolved, cfg, inl.from, inl.to));
        }
      }
    } else if (inl.kind === "md_link" && inl.is_image && isSafeUrl(inl.url)) {
      const line = textDoc.lineAt(Math.min(inl.from, docLen));
      const before = textDoc.sliceString(line.from, inl.from).trim();
      const after = textDoc.sliceString(inl.to, line.to).trim();
      if (!before && !after && !overlapsSelection(state, line.from, line.to, hasFocus)) {
        const src = resolveEmbedMediaUrl(inl.url, resolvedLinks, resourcePrefix);
        pushBlockReplace(line.from, line.to, new ImageEmbedWidget({
          src,
          alt: inl.alt,
          width: inl.width,
          height: inl.height,
          invert: false,
          from: inl.from,
          to: inl.to,
          isBlock: true,
        }));
      }
    }
  }

  return { decorations: Decoration.set(decos, true), replacedSpans };
}

export const livePreviewBlockField = StateField.define({
  create(state) {
    return buildBlockDecorations(state);
  },
  update(value, tr) {
    const prevDoc = tr.startState.field(livePreviewDocField, false);
    const nextDoc = tr.state.field(livePreviewDocField, false);
    const prevFocus = tr.startState.field(editorFocusField, false);
    const nextFocus = tr.state.field(editorFocusField, false);
    if (!nextDoc) return value;
    // tr.reconfigured: a settings change (properties_display) reaches open
    // editors as a prefs reconfigure, with no doc or selection change.
    const refresh = tr.effects.some((e) => e.is(refreshPluginBlocksEffect));
    if (refresh || tr.docChanged || tr.selection || tr.reconfigured || prevDoc !== nextDoc || prevFocus !== nextFocus) {
      return buildBlockDecorations(tr.state);
    }
    return value;
  },
  provide: (f) => EditorView.decorations.from(f, (v) => v.decorations),
});

// Nesting depth of a list item from the indentation of the items before it,
// the way CommonMark nests them: an item is a child of the nearest earlier
// item whose marker sits left of its own. `stack` holds those marker columns
// and is updated in place. Tabs count to the next multiple of 4 columns.
function listDepth(stack, leading) {
  let cols = 0;
  for (const ch of leading) cols = ch === "\t" ? cols + 4 - (cols % 4) : cols + 1;
  while (stack.length && stack[stack.length - 1] >= cols) stack.pop();
  const depth = stack.length;
  stack.push(cols);
  return depth;
}

function buildInlineDecorations(view) {
  const state = view.state;
  const hasFocus = view.hasFocus || state.field(editorFocusField);
  const { doc, resolvedLinks, resourcePrefix } = state.field(livePreviewDocField);
  const { replacedSpans } = state.field(livePreviewBlockField);
  const textDoc = state.doc;
  const docLen = textDoc.length;

  const decos = [];
  const replaces = [];
  const atomics = [];

  const inVisible = (from, to) => {
    for (const r of view.visibleRanges) {
      if (from <= r.to && to >= r.from) return true;
    }
    return false;
  };

  const addReplace = (from, to, deco, atomic = true) => {
    const f = Math.max(0, Math.min(from, docLen));
    const t = Math.max(f, Math.min(to, docLen));
    if (f >= t || blockOverlaps(replacedSpans, f, t)) return;
    replaces.push({ from: f, to: t, deco, atomic });
  };

  // Marker columns of the list items enclosing the current one (see listDepth).
  const listCols = [];

  // 1. Blocks (line styles + non-mermaid code blocks + heading/quote/list markers)
  for (const b of doc.blocks) {
    if (b.kind === "heading") {
      if (!inVisible(b.from, b.to) || blockOverlaps(replacedSpans, b.from, b.to)) continue;
      decos.push(Decoration.line({ class: `cm-lp-heading cm-lp-h${b.level}` }).range(b.from));
      if (b.marker_to < b.to && !lineHasSelection(state, b.from, hasFocus)) {
        addReplace(b.marker_from, b.marker_to, DECO_HIDE);
      }
    } else if (b.kind === "blockquote") {
      if (!inVisible(b.from, b.to) || blockOverlaps(replacedSpans, b.from, b.to)) continue;
      for (const ql of b.lines) {
        if (!inVisible(ql.line_from, ql.line_to)) continue;
        decos.push(Decoration.line({
          class: `cm-lp-quote cm-lp-quote-${Math.min(ql.depth, 6)}`,
          attributes: { style: `--cm-quote-depth:${ql.depth}` },
        }).range(ql.line_from));
        if (!lineHasSelection(state, ql.line_from, hasFocus)) {
          addReplace(ql.marker_from, ql.marker_to, Decoration.replace({ widget: new QuoteBorderWidget(ql.depth) }));
        }
      }
    } else if (b.kind === "callout" && overlapsSelection(state, b.from, b.to, hasFocus)) {
      if (!inVisible(b.from, b.to)) continue;
      const startLine = textDoc.lineAt(b.from).number;
      const endLine = textDoc.lineAt(Math.min(b.to, docLen)).number;
      for (let ln = startLine; ln <= endLine; ln++) {
        const line = textDoc.line(ln);
        decos.push(Decoration.line({ class: "cm-lp-quote cm-lp-callout-source" }).range(line.from));
      }
    } else if (b.kind === "code_block" && !b.is_mermaid) {
      if (!inVisible(b.from, b.to) || blockOverlaps(replacedSpans, b.from, b.to)) continue;
      const openLine = textDoc.lineAt(b.from).number;
      const closeLine = textDoc.lineAt(Math.min(b.to, docLen)).number;
      const active = overlapsSelection(state, b.from, b.to, hasFocus);
      const codeText = textDoc.sliceString(b.code_from, b.code_to);
      for (let ln = openLine; ln <= closeLine; ln++) {
        const line = textDoc.line(ln);
        let cls = "cm-lp-codeblock";
        if (ln === openLine) cls += " cm-lp-codeblock-begin";
        if (ln === closeLine) cls += " cm-lp-codeblock-end";
        decos.push(Decoration.line({ class: cls }).range(line.from));
      }
      if (!active) {
        const firstLine = textDoc.line(openLine);
        const lastLine = textDoc.line(closeLine);
        if (firstLine.from < firstLine.to) addReplace(firstLine.from, firstLine.to, DECO_HIDE, false);
        decos.push(Decoration.widget({ widget: new CodeBlockFlairWidget(b.lang, codeText), side: 1 }).range(firstLine.to));
        if (lastLine.from < lastLine.to) addReplace(lastLine.from, lastLine.to, DECO_HIDE, false);
      }
    } else if (b.kind === "list_item") {
      // Before the visibility skip: depth depends on the items above.
      const depth = listDepth(listCols, textDoc.sliceString(b.line_from, b.marker_from));
      if (!inVisible(b.line_from, b.line_to) || blockOverlaps(replacedSpans, b.line_from, b.line_to)) continue;
      // The leading whitespace stays in the document (the cursor still moves
      // through it); CSS widens it to one indent step per level, since two
      // literal spaces indented a nested item by about 8px.
      const depthStyle = { style: `--lp-list-depth:${depth}` };
      if (depth > 0 && b.marker_from > b.line_from) {
        decos.push(Decoration.mark({ class: "cm-lp-list-indent" }).range(b.line_from, b.marker_from));
      }
      if (b.marker.kind === "task") {
        const { check_char, check_from, check_to } = b.marker;
        decos.push(Decoration.line({
          class: "cm-lp-list-line cm-lp-task-line",
          attributes: { "data-task": check_char, ...depthStyle },
        }).range(b.line_from));
        if (!overlapsSelection(state, b.marker_from, check_to, hasFocus)) {
          addReplace(b.marker_from, b.marker_to, DECO_HIDE);
        }
        if (!overlapsSelection(state, check_from, check_to, hasFocus)) {
          addReplace(check_from, check_to, Decoration.replace({ widget: new CheckboxWidget(check_char, check_from, check_to) }));
        }
      } else if (b.marker.kind === "bullet") {
        decos.push(Decoration.line({ class: "cm-lp-list-line cm-lp-bullet-line", attributes: depthStyle }).range(b.line_from));
        if (!overlapsSelection(state, b.marker_from, b.marker_to, hasFocus)) {
          addReplace(b.marker_from, b.marker_to, Decoration.replace({ widget: new BulletWidget() }));
        }
      } else {
        decos.push(Decoration.line({ class: "cm-lp-list-line cm-lp-ordered-line", attributes: depthStyle }).range(b.line_from));
        decos.push(Decoration.mark({ class: "cm-lp-list-number" }).range(b.marker_from, b.marker_to));
      }
    } else if (b.kind === "footnote_def") {
      if (!inVisible(b.from, b.to)) continue;
      decos.push(Decoration.line({ class: "cm-lp-footnote-def" }).range(b.from));
      // `[^1]: text` reads as a superscript `1` then the text (Obsidian);
      // the line shows its source while the caret is on it.
      if (lineHasSelection(state, b.from, hasFocus)) {
        decos.push(Decoration.mark({ class: "cm-lp-footnote-def-label" }).range(b.label_from, b.label_to));
      } else {
        const nameFrom = b.label_from + 2;
        const nameTo = b.label_to - 2;
        let markerEnd = b.label_to;
        while (markerEnd < b.to && /[ \t]/.test(textDoc.sliceString(markerEnd, markerEnd + 1))) markerEnd++;
        addReplace(b.label_from, nameFrom, DECO_HIDE);
        if (nameTo > nameFrom) {
          decos.push(Decoration.mark({ class: "cm-lp-footnote-def-label is-rendered" }).range(nameFrom, nameTo));
        }
        addReplace(nameTo, markerEnd, DECO_HIDE);
      }
    }
  }

  // 2. Inline constructs
  for (const inl of doc.inlines) {
    if (!inVisible(inl.from, inl.to) || blockOverlaps(replacedSpans, inl.from, inl.to)) continue;
    const focused = overlapsSelection(state, inl.from, inl.to, hasFocus);

    switch (inl.kind) {
      case "strong":
        decos.push(Decoration.mark({ class: "cm-lp-strong" }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.from + inl.open_len, DECO_HIDE);
          addReplace(inl.to - inl.close_len, inl.to, DECO_HIDE);
        }
        break;
      case "emphasis":
        decos.push(Decoration.mark({ class: "cm-lp-em" }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.from + inl.open_len, DECO_HIDE);
          addReplace(inl.to - inl.close_len, inl.to, DECO_HIDE);
        }
        break;
      case "strong_emphasis":
        decos.push(Decoration.mark({ class: "cm-lp-strong cm-lp-em" }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.from + inl.open_len, DECO_HIDE);
          addReplace(inl.to - inl.close_len, inl.to, DECO_HIDE);
        }
        break;
      case "strikethrough":
        decos.push(Decoration.mark({ class: "cm-lp-strike" }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.from + inl.open_len, DECO_HIDE);
          addReplace(inl.to - inl.close_len, inl.to, DECO_HIDE);
        }
        break;
      case "highlight": {
        const cls = inl.color ? `cm-lp-highlight cm-lp-hl-${inl.color}` : "cm-lp-highlight";
        decos.push(Decoration.mark({ class: cls }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.color_end, DECO_HIDE);
          addReplace(inl.to - inl.close_len, inl.to, DECO_HIDE);
        } else if (inl.color && inl.color_end > inl.from + inl.open_len) {
          addReplace(
            inl.from + inl.open_len,
            inl.color_end,
            Decoration.replace({ widget: new HighlightColorSwatchWidget(inl.color, inl.from + inl.open_len, inl.color_end) }),
          );
        }
        break;
      }
      case "inline_code":
        decos.push(Decoration.mark({ class: "cm-lp-inline-code" }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.from + inl.open_len, DECO_HIDE);
          addReplace(inl.to - inl.close_len, inl.to, DECO_HIDE);
        }
        break;
      case "comment":
        // Obsidian's live preview keeps `%%comment%%` on screen, faint; only
        // reading view drops it.
        decos.push(Decoration.mark({ class: "cm-lp-comment" }).range(inl.from, inl.to));
        break;
      case "escape":
        if (!lineHasSelection(state, inl.from, hasFocus)) {
          addReplace(inl.from, inl.from + 1, DECO_HIDE);
        }
        break;
      case "wikilink": {
        if (inl.is_embed) {
          if (!focused && isImageTarget(inl.target)) {
            const src = resolveEmbedMediaUrl(inl.target, resolvedLinks, resourcePrefix);
            addReplace(inl.from, inl.to, Decoration.replace({
              widget: new ImageEmbedWidget({
                src, alt: inl.display, width: inl.width, height: inl.height,
                invert: inl.invert, from: inl.from, to: inl.to, isBlock: false,
              }),
            }));
          }
          break;
        }
        const unresolved = Object.prototype.hasOwnProperty.call(resolvedLinks, inl.target) && resolvedLinks[inl.target] === null;
        const cls = "cm-lp-wikilink" + (unresolved ? " is-unresolved" : "");
        decos.push(Decoration.mark({ class: cls, attributes: { "data-wikilink": inl.target } }).range(inl.from, inl.to));
        if (!focused) {
          if (inl.display_from > inl.from) {
            const hideTo = inl.heading_only && inl.display_from === inl.from + 2 ? inl.display_from + 1 : inl.display_from;
            addReplace(inl.from, hideTo, DECO_HIDE);
          }
          if (inl.to > inl.display_to) addReplace(inl.display_to, inl.to, DECO_HIDE);
        }
        break;
      }
      case "md_link": {
        if (inl.is_image) {
          if (!focused && isSafeUrl(inl.url)) {
            const src = resolveEmbedMediaUrl(inl.url, resolvedLinks, resourcePrefix);
            addReplace(inl.from, inl.to, Decoration.replace({
              widget: new ImageEmbedWidget({
                src, alt: inl.alt, width: inl.width, height: inl.height,
                invert: false, from: inl.from, to: inl.to, isBlock: false,
              }),
            }));
          }
          break;
        }
        decos.push(Decoration.mark({ class: "cm-lp-link", attributes: { "data-href": inl.url } }).range(inl.from, inl.to));
        if (!focused) {
          addReplace(inl.from, inl.label_from, DECO_HIDE);
          addReplace(inl.label_to, inl.to, DECO_HIDE);
          if (inl.is_external) {
            decos.push(Decoration.widget({ widget: new ExternalLinkIconWidget(), side: 1 }).range(inl.label_to));
          }
        }
        break;
      }
      case "bare_url": {
        decos.push(Decoration.mark({ class: "cm-lp-url", attributes: { "data-href": inl.url } }).range(inl.from, inl.to));
        // `<https://…>` autolink: the angle brackets hide like link syntax.
        const lt = inl.from > 0 && textDoc.sliceString(inl.from - 1, inl.from) === "<";
        const gt = textDoc.sliceString(inl.to, inl.to + 1) === ">";
        if (lt && gt && !overlapsSelection(state, inl.from - 1, inl.to + 1, hasFocus)) {
          addReplace(inl.from - 1, inl.from, DECO_HIDE);
          addReplace(inl.to, inl.to + 1, DECO_HIDE);
        }
        break;
      }
      case "tag":
        decos.push(Decoration.mark({ class: "cm-lp-tag", attributes: { "data-tag": inl.name } }).range(inl.from, inl.to));
        break;
      case "inline_math":
        if (!focused) {
          const tex = textDoc.sliceString(inl.tex_from, inl.tex_to);
          addReplace(inl.from, inl.to, Decoration.replace({ widget: new MathWidget(tex, false, inl.from, inl.to) }));
        } else {
          decos.push(Decoration.mark({ class: "cm-lp-math-source" }).range(inl.from, inl.to));
        }
        break;
      case "footnote_ref":
        // Obsidian shows the raw `[^1]` as a faint superscript, brackets kept.
        decos.push(Decoration.mark({ class: "cm-lp-footnote-ref" }).range(inl.from, inl.to));
        break;
      default:
        break;
    }
  }

  // 3. Inline raw HTML (`<kbd>Ctrl</kbd>`), rendered when the caret is elsewhere.
  for (const ih of findInlineHtml(view, doc)) {
    if (overlapsSelection(state, ih.from, ih.to, hasFocus)) continue;
    addReplace(ih.from, ih.to, Decoration.replace({ widget: new HtmlInlineWidget(ih.html) }));
  }

  // Enforce non-overlapping replaces strictly before building RangeSets.
  replaces.sort((a, b) => a.from - b.from || a.to - b.to);
  let lastEnd = -1;
  for (const r of replaces) {
    if (r.from < lastEnd) continue;
    decos.push(r.deco.range(r.from, r.to));
    if (r.atomic) atomics.push(Decoration.mark({}).range(r.from, r.to));
    lastEnd = r.to;
  }

  return {
    decorations: Decoration.set(decos, true),
    atomicRanges: Decoration.set(atomics, true),
  };
}

export const livePreviewInlinePlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      const built = buildInlineDecorations(view);
      this.decorations = built.decorations;
      this.atomicRanges = built.atomicRanges;
      if (view.hasFocus && !view.state.field(editorFocusField)) {
        queueMicrotask(() => {
          if (view.dom.isConnected && view.hasFocus && !view.state.field(editorFocusField)) {
            view.dispatch({ effects: setFocusEffect.of(true) });
          }
        });
      }
    }
    update(u) {
      const mouseDown = u.view.plugin(interactionStatePlugin)?.mouseDown;
      if (u.view.composing || mouseDown) {
        this.decorations = this.decorations.map(u.changes);
        this.atomicRanges = this.atomicRanges.map(u.changes);
        return;
      }
      const docChanged = u.docChanged || u.startState.field(livePreviewDocField, false) !== u.state.field(livePreviewDocField, false);
      const focusChanged = u.focusChanged || u.startState.field(editorFocusField, false) !== u.state.field(editorFocusField, false);
      const released = u.transactions.some((tr) => tr.effects.some((e) => e.is(pointerReleasedEffect)));
      if (docChanged || u.viewportChanged || u.selectionSet || focusChanged || released) {
        const built = buildInlineDecorations(u.view);
        this.decorations = built.decorations;
        this.atomicRanges = built.atomicRanges;
      }
    }
  },
  { decorations: (v) => v.decorations },
);

export const rustLivePreviewSyncPlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this._view = view;
      this._timer = null;
      this._seq = 0;
      this._schedule(0);
    }
    update(u) {
      if (u.docChanged) this._schedule(24);
    }
    _schedule(delay) {
      clearTimeout(this._timer);
      const cfg = this._view.state.facet(livePreviewConfigFacet);
      if (typeof cfg?.parseLivePreview !== "function") return;
      const seq = ++this._seq;
      this._timer = setTimeout(async () => {
        const state = this._view.state;
        const field = state.field(livePreviewDocField, false);
        if (!field) return;
        const version = field.version;
        const text = state.doc.toString();
        const activePath = typeof cfg.getActivePath === "function" ? cfg.getActivePath() : null;
        try {
          const res = await cfg.parseLivePreview(text, activePath);
          if (seq !== this._seq || !this._view.dom.isConnected || !res) return;
          const curField = this._view.state.field(livePreviewDocField, false);
          if (!curField || curField.version !== version) return;
          this._view.dispatch({
            effects: setRustLivePreviewEffect.of({
              doc: res.doc,
              resolvedLinks: res.resolved_links || {},
              resourcePrefix: res.resource_prefix || null,
              version,
            }),
          });
        } catch (_) {}
      }, delay);
    }
    destroy() {
      clearTimeout(this._timer);
    }
  },
);
