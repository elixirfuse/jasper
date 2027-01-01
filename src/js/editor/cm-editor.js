// Jasper editor — CodeMirror 6 wrapper.
//
// Replaces the bare contenteditable #editor-body with a real CM6 editor and
// implements the three Obsidian modes (source / live-preview / reading) plus
// an optional Vim keymap, matching EH-0010. Two Compartments allow runtime
// reconfiguration of the mode and the Vim extension without rebuilding the
// editor state.
//
// Bundled by esbuild into src/vendor/cm-editor.bundle.js (build-free at
// runtime). Exposes a single global `JasperEditor`.

import { EditorState, EditorSelection, Compartment, Facet, Prec, RangeSetBuilder, Annotation, Transaction } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, highlightActiveLine, drawSelection, Decoration, ViewPlugin } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { markdown, markdownLanguage, markdownKeymap } from "@codemirror/lang-markdown";
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
// Nested code-fence highlighting (EH-0010 §8 line 334): the three grammars
// below are statically imported so esbuild bundles them into the editor
// bundle — no runtime fetch. The editor and the reading-view highlighter
// (postprocessors/highlight.js) thus share the exact same grammar set and
// language table, so a ```js fence colors identically in both views.
// `@codemirror/language-data` (the auto-detect table that lazy-loads
// grammars over the network) is deliberately NOT used: it fetches at
// runtime, which is wrong for an offline-first desktop app.
import { javascript } from "@codemirror/lang-javascript";
import { css } from "@codemirror/lang-css";
import { html } from "@codemirror/lang-html";
import {
  HighlightStyle, syntaxHighlighting, LanguageDescription, LanguageSupport,
  foldKeymap, foldService, foldNodeProp, indentUnit,
} from "@codemirror/language";
import { tags as t } from "@lezer/highlight";
import { vim, getCM, Vim } from "@replit/codemirror-vim";
import {
  _handleImagePaste,
  _handleImageDrop,
  _hasFileFlavor,
  _handleHtmlPaste
} from "./paste-handler.js";
import { findExtension } from "./find-panel.js";
import { highlightCompletion } from "./highlight-complete.js";
import { livePreviewExtension } from "./live-preview/index.js";
import { decodeHref, refreshPluginBlocksEffect } from "./live-preview/state.js";
import { slashSuggestExtension } from "./slash-suggest-ext.js";
import { listHangIndent } from "./list-hang-indent.js";
import { hoverFoldGutter } from "./fold-hover.js";
import {
  modules,
  deprecatedAliases,
  setEditorMetaEffect,
  editorInfoField,
  editorViewField,
  editorEditorField,
  editorLivePreviewField,
  obsidianTokenNodes,
} from "./cm-plugin-bridge.js";

// ── Theme ───────────────────────────────────────────────
// A minimal dark theme via EditorView.theme + a HighlightStyle for markdown.
// Colors read the app's CSS variables so the editor matches the rest of the UI.
// Text column = reading column, so toggling edit / reading moves no text.
// The reading view (.reading-view-body, layout.css) is a left-aligned 66ch
// column (the shared measure in design-system/DESIGN.md) inside the pane's
// padding. Here the gutters and CM's .cm-line padding (6px left, 2px right)
// would take width from that column and push the text right, so the editor is
// pulled left by both (--jasper-gutter-w is measured by gutterOffset below) and
// widened by the same amount: the gutter sits in the pane's margin, as in
// Obsidian, and the text box is exactly the reading box. .cm-content is
// 66ch + 8px of line padding.
const jasperTheme = EditorView.theme({
  "&": {
    color: "var(--text, #efece7)",
    backgroundColor: "transparent",
    height: "100%",
    fontSize: "var(--font-size-editor, 16px)",
    marginLeft: "calc(-1 * (var(--jasper-gutter-w, 0px) + 6px))",
    width: "calc(100% + var(--jasper-gutter-w, 0px) + 8px)",
  },
  ".cm-content": {
    caretColor: "var(--accent, #c04a27)",
    fontFamily: "var(--font-text, var(--font-editor, var(--font-ui, -apple-system, sans-serif)))",
    lineHeight: "var(--line-height-prose, 1.68)",
    maxWidth: "calc(66ch + 8px)",
    margin: "0",
    padding: "4px 0 16px",
  },
  ".cm-line": {
    lineHeight: "var(--line-height-prose, 1.68)",
  },
  ".cm-cursor": { borderLeftColor: "var(--accent, #c04a27)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground": {
    backgroundColor: "var(--bg-selection, rgba(124,58,237,0.25))",
  },
  ".cm-gutters": { display: "none" },
  ".cm-activeLine": { backgroundColor: "transparent" },
  // EditorView.lineWrapping sets overflow-wrap:anywhere on .cm-content, and
  // block widgets inherit it: a table then shrank its columns by splitting
  // words ("Co" / "st"). Cells break between words only, as in the reading
  // view; a too-wide table scrolls inside its .table-wrapper.
  ".cm-table-widget": { overflowWrap: "normal", wordBreak: "normal" },
  // CM wraps with white-space:break-spaces, where the space at a wrap point
  // takes width; the reading view's spaces hang past the edge (pre-line), so
  // a word that just fit there moved to the next line here and the paragraph
  // gained a line on toggle. pre-wrap hangs them too (CM's own fallback).
  ".cm-lineWrapping": { whiteSpace: "pre-wrap" },
});

const jasperHighlightStyle = HighlightStyle.define([
  { tag: t.heading1, fontSize: "1.6em", fontWeight: "700", color: "var(--text, #dcddde)" },
  { tag: t.heading2, fontSize: "1.4em", fontWeight: "700", color: "var(--text, #dcddde)" },
  { tag: t.heading3, fontSize: "1.2em", fontWeight: "700", color: "var(--text, #dcddde)" },
  { tag: t.link, color: "var(--link, #4488cc)", textDecoration: "underline" },
  { tag: t.url, color: "var(--link, #4488cc)" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.strong, fontWeight: "700" },
  { tag: t.quote, color: "var(--text-muted, #999)" },
  { tag: t.monospace, fontFamily: "var(--font-mono, monospace)" },
  // ── Nested code-fence tokens (EH-0010 §8 line 334) ────────────────────
  // Same tag→color mapping as the reading-view tok-* rules in layout.css,
  // so a ```js fence renders identically in the editor and the reading
  // view. CM6's markdown mode parses each fenced block with the matching
  // Lezer grammar (see CODE_LANGUAGES below) and emits these tags; without
  // entries here the nested tokens would be parsed-but-uncolored.
  { tag: t.keyword, color: "var(--accent-text, #b49bff)" },
  { tag: [t.atom, t.bool], color: "var(--accent-text, #b49bff)" },
  { tag: t.number, color: "var(--link, #6cb2ff)" },
  { tag: [t.string, t.special(t.string)], color: "var(--link, #6cb2ff)" },
  { tag: t.comment, color: "var(--text-faint, #878e9c)", fontStyle: "italic" },
  // --text (canonical var, base.css), NOT --text-normal (undefined; the
  // heading rules above only work via its hardcoded fallback). layout.css's
  // tok-* rules use --text, so referencing the same var keeps the editor and
  // reading view identical even if a theme later overrides --text.
  { tag: [t.variableName, t.propertyName], color: "var(--text, #f1f3f5)" },
  { tag: [t.function(t.variableName), t.definition(t.variableName)], color: "var(--text, #f1f3f5)", fontWeight: "600" },
  { tag: [t.typeName, t.namespace], color: "var(--accent-text, #b49bff)" },
  { tag: [t.operator, t.punctuation], color: "var(--text-muted, #999)" },
  { tag: t.invalid, color: "var(--warning, #f44336)" },
]);

// Compartments for runtime reconfiguration (EH-0010):
//   modeCompartment: [] (source = raw markdown) | live-preview decorations
//   vimCompartment:  vim() | [] (vim keymap on/off)
const modeCompartment = new Compartment();
const vimCompartment = new Compartment();
//   prefsCompartment: per-vault editor settings (prefsExtensions below)
const prefsCompartment = new Compartment();
//   pluginCompartment: community plugin registerEditorExtension() extensions
const pluginCompartment = new Compartment();
//   historyCompartment: lets loadDoc() empty the undo stack. CM6 has no "clear
//   history" call; dropping the extension and adding it back resets its state.
const historyCompartment = new Compartment();
// Marks a loadDoc() transaction: showing a note is not an edit, so the update
// listener must not run the dirty-flag + save path for it.
const docLoad = Annotation.define();

// ── Nested code-fence languages (EH-0010 §8 line 334) ──────────────────
// LanguageDescription entries the markdown() extension consults to pick a
// Lezer grammar for each ```info-string fence. `load` returns the already-
// imported LanguageSupport, so enabling a language is synchronous-ish (the
// import is bundled, no network). The alias tables mirror the reading-view
// highlighter (postprocessors/highlight.js `_PARSERS`) exactly, so the two
// views agree on which info strings colorize — e.g. ```ts routes to the JS
// grammar, ```svg to the HTML grammar. Unknown info strings (python, rust,
// sql, …) simply don't match a description and fall back to plain text,
// same graceful skip as the reading view.
const CODE_LANGUAGES = [
  LanguageDescription.of({
    name: "JavaScript",
    alias: ["javascript", "js", "jsx", "typescript", "ts", "tsx", "json"],
    load: () => Promise.resolve(javascript()),
  }),
  LanguageDescription.of({
    name: "CSS",
    alias: ["css", "scss", "less"],
    load: () => Promise.resolve(css()),
  }),
  LanguageDescription.of({
    name: "HTML",
    alias: ["html", "htm", "xml", "svg", "vue"],
    load: () => Promise.resolve(html()),
  }),
];

// ── Markdown language without its built-in heading fold ──────────────
// markdown() always bundles `headerIndent` (a heading foldService) into its
// support list, which would make heading folding impossible to turn off.
// In lang-markdown 6.x the support array is [htmlTagLanguage.support,
// headerIndent, ...]: lift headerIndent out and re-add it only when the
// vault's fold_heading setting is on (prefsExtensions). addKeymap:false so
// list continuation (markdownKeymap) is likewise gated by smart_indent_lists.
// The grammar also marks lists, multi-line paragraphs, and code blocks
// foldable via foldNodeProp; null it out so folding is decided only by
// fold_heading and fold_indent (Obsidian has no other fold kinds).
const noSyntaxFolds = { props: [foldNodeProp.add(() => null)] };
const _md = markdown({
  base: markdownLanguage,
  codeLanguages: CODE_LANGUAGES,
  addKeymap: false,
  extensions: [noSyntaxFolds, obsidianTokenNodes],
});
const headingFold = _md.support[1];
const markdownSupport = new LanguageSupport(
  _md.language,
  _md.support.filter((ext) => ext !== headingFold),
);

// ── Per-vault editor prefs ──────────────────────────────────────────────
// Defaults mirror vault_config.rs BOOL_KEYS so a missing key behaves the
// same on both sides.
const DEFAULT_PREFS = Object.freeze({
  show_line_numbers: false,
  fold_heading: true,
  fold_indent: true,
  show_indentation_guides: true,
  spellcheck: true,
  auto_pair_brackets: true,
  smart_indent_lists: true,
  paste_html_to_markdown: true,
  readable_line_length: true,
  indent_with_tabs: false,
  rtl_content: false,
});

// Text direction of a note: its `direction` frontmatter property, else the
// vault default. `null` inherits from the interface.
function noteDirection(text, rtlDefault) {
  const head = String(text).slice(0, 4096);
  const block = /^\uFEFF?---\r?\n([\s\S]*?)\r?\n---/.exec(head);
  const m = block && /^direction:[ \t]*["']?(ltr|rtl)\b/m.exec(block[1]);
  if (m) return m[1];
  return rtlDefault ? "rtl" : null;
}

function normalizePrefs(raw) {
  const out = { ...DEFAULT_PREFS };
  if (raw && typeof raw === "object") {
    for (const k of Object.keys(DEFAULT_PREFS)) {
      if (typeof raw[k] === "boolean") out[k] = raw[k];
    }
  }
  return out;
}

// Facet so non-compartment code (the paste handler) can read the live prefs.
const prefsFacet = Facet.define({
  combine: (values) => (values.length ? values[values.length - 1] : DEFAULT_PREFS),
});

const TAB_COLS = 4;
function leadingCols(text) {
  let cols = 0;
  for (const ch of text) {
    if (ch === " ") cols += 1;
    else if (ch === "\t") cols += TAB_COLS - (cols % TAB_COLS);
    else break;
  }
  return cols;
}

// Indent folding: a non-blank line folds the following run of lines that are
// blank or indented deeper than it (Obsidian's "fold indent").
const indentFold = foldService.of((state, lineStart, lineEnd) => {
  const line = state.doc.lineAt(lineStart);
  if (!line.text.trim()) return null;
  const base = leadingCols(line.text);
  let end = null;
  for (let n = line.number + 1; n <= state.doc.lines; n++) {
    const next = state.doc.line(n);
    if (!next.text.trim()) continue;
    if (leadingCols(next.text) <= base) break;
    end = next.to;
  }
  return end !== null && end > lineEnd ? { from: lineEnd, to: end } : null;
});

// Indentation guides: a line decoration whose background draws one vertical
// rule per indent level (CSS in layout.css keys off --cm-indent-levels).
function buildIndentGuides(view) {
  const builder = new RangeSetBuilder();
  for (const { from, to } of view.visibleRanges) {
    for (let pos = from; pos <= to; ) {
      const line = view.state.doc.lineAt(pos);
      const levels = Math.floor(leadingCols(line.text) / TAB_COLS);
      if (levels > 0) {
        builder.add(line.from, line.from, Decoration.line({
          class: "cm-indent-guides",
          attributes: { style: `--cm-indent-levels:${Math.min(levels, 16)}` },
        }));
      }
      pos = line.to + 1;
    }
  }
  return builder.finish();
}
const indentGuides = ViewPlugin.fromClass(class {
  constructor(view) { this.decorations = buildIndentGuides(view); }
  update(u) {
    if (u.docChanged || u.viewportChanged) this.decorations = buildIndentGuides(u.view);
  }
}, { decorations: (v) => v.decorations });

// Publishes the gutter width as --jasper-gutter-w on the editor root, for the
// offset in jasperTheme. It changes with prefs (gutters on/off) and with the
// line-number digit count, so it is re-read after any update that could move
// it; written only when it changes, which ends the measure loop.
const gutterOffset = ViewPlugin.fromClass(class {
  constructor(view) { this.width = -1; this.measure(view); }
  update(u) {
    if (u.geometryChanged || u.docChanged || u.transactions.some((tr) => tr.reconfigured)) this.measure(u.view);
  }
  measure(view) {
    view.requestMeasure({
      read: () => {
        const g = view.dom.querySelector(".cm-gutters");
        return g ? g.getBoundingClientRect().width : 0;
      },
      write: (w) => {
        if (w === this.width) return;
        this.width = w;
        view.dom.style.setProperty("--jasper-gutter-w", w + "px");
      },
    });
  }
});

// Built once: every EditorView.theme() call makes a new style module that
// the document keeps for the rest of the session (style-mod never unmounts),
// so building these per editor added CSS rules on every tab opened.
// Prec.high: same-specificity theme rules otherwise lose to jasperTheme.
const gutterTheme = Prec.high(EditorView.theme({
  ".cm-gutters": { display: "flex", backgroundColor: "transparent", border: "none", color: "var(--text-faint, #878e9c)" },
}));
const fullWidthTheme = Prec.high(EditorView.theme({ ".cm-content": { maxWidth: "none", margin: "0" } }));

// Extensions for the prefs compartment. Rebuilt wholesale on every change:
// cheap, and avoids one compartment per setting.
function prefsExtensions(rawPrefs) {
  const p = normalizePrefs(rawPrefs);
  const exts = [prefsFacet.of(p)];
  const gutters = p.show_line_numbers || p.fold_heading || p.fold_indent;
  if (p.show_line_numbers) exts.push(lineNumbers());
  if (p.fold_heading) exts.push(headingFold);
  if (p.fold_indent) exts.push(indentFold);
  if (p.fold_heading || p.fold_indent) {
    exts.push(hoverFoldGutter(), keymap.of(foldKeymap));
  }
  // The base theme hides .cm-gutters; show them only when one is in use.
  if (gutters) {
    exts.push(gutterTheme);
  }
  if (p.show_indentation_guides) exts.push(indentGuides);
  exts.push(indentUnit.of(p.indent_with_tabs ? "\t" : "  "));
  exts.push(EditorView.contentAttributes.compute(["doc"], (state) => {
    const dir = noteDirection(state.doc.sliceString(0, 4096), p.rtl_content);
    return dir ? { dir } : {};
  }));
  exts.push(EditorView.contentAttributes.of({ spellcheck: p.spellcheck ? "true" : "false" }));
  if (p.auto_pair_brackets) exts.push(closeBrackets(), keymap.of(closeBracketsKeymap));
  if (p.smart_indent_lists) exts.push(Prec.high(keymap.of(markdownKeymap)));
  if (!p.readable_line_length) {
    exts.push(fullWidthTheme);
  }
  return exts;
}

// Base extensions shared by both edit modes.
function baseExtensions({ onChange, onPaste, slashSuggest, getActivePath }) {
  // Which note the view shows. One view serves every tab of its pane, so a
  // paste reads this during the event and compares before it inserts.
  const notePath = () => (typeof getActivePath === "function" ? getActivePath() : null);
  return [
    slashSuggestExtension(slashSuggest),
    historyCompartment.of(history()),
    drawSelection(),
    highlightActiveLine(),
    EditorState.allowMultipleSelections.of(true),
    syntaxHighlighting(jasperHighlightStyle),
    jasperTheme,
    gutterOffset,
    // Always wrap, as Obsidian does (it has no wrap toggle, only "Readable
    // line length", which is readable_line_length in prefsExtensions).
    // Without it a long line ran past the content column behind a
    // horizontal scrollbar.
    EditorView.lineWrapping,
    // Wrapped list items continue under their text (list-hang-indent.js).
    listHangIndent,
    keymap.of([
      indentWithTab,
      ...historyKeymap,
      ...defaultKeymap,
    ]),
    // Cmd/Ctrl+F in-note find, accent-insensitive (find-panel.js).
    findExtension(),
    // `==` offers the six Obsidian highlight colors (highlight-complete.js).
    highlightCompletion(),
    // markdown() provides the Lezer grammar; `codeLanguages` routes each
    // ```info-string fence to its matching grammar (CODE_LANGUAGES above),
    // whose tokens are then colored by the code-tag entries in
    // jasperHighlightStyle. Previously `[]`, which left fenced code plain.
    // Heading fold + list keymap are lifted out into prefsExtensions.
    // The language itself goes in at the highest precedence: the first
    // `language` in the configuration is the one that parses, and Templater
    // registers its own StreamLanguage at Prec.high, which left every note
    // with an empty syntax tree (no heading folds, no code-aware completion,
    // no Dataview inline queries).
    Prec.highest(markdownSupport.language.extension),
    markdownSupport,
    // Fire the app's debounced-save + word-count path on every doc change.
    EditorView.updateListener.of((update) => {
      if (!update.docChanged || typeof onChange !== "function") return;
      // Skip only when every change in the update came from loadDoc().
      if (update.transactions.every((tr) => !tr.docChanged || tr.annotation(docLoad))) return;
      onChange(update.state.doc.toString());
    }),
    // Paste interception. Returns true when the event is consumed
    // (CM6 then skips its own plain-text insert); false lets the default
    // browser/CM6 paste run. The handler stays FS-agnostic: image bytes are
    // handed to `onPaste` for the wiring layer to write+insert, and HTML is
    // converted to Markdown here via the global JasperTurndown bundle before
    // being inserted through the live CM6 view. Both async paths
    // preventDefault() *before* awaiting so the browser doesn't simultaneous-
    // ly run its own paste while we're still reading the blob.
    EditorView.domEventHandlers({
      paste(event, view) {
        const cd = event.clipboardData;
        // DataTransfer has no getItems(); guard on the items list itself.
        // (A wrong `typeof cd.getItems` check here made this whole handler dead.)
        if (!cd || !cd.items) return false;
        const items = cd.items;
        // Collect ALL image items (a multi-image clipboard embeds every one,
        // matching Obsidian) plus any text/html shadow the source also placed
        // on the clipboard. Images win over the html shadow.
        const imgItems = [];
        let htmlItem = null;
        for (let i = 0; i < items.length; i++) {
          const it = items[i];
          if (it.kind === "file" && typeof it.type === "string" && it.type.startsWith("image/")) {
            imgItems.push(it);
          } else if (!htmlItem && it.kind === "string" && it.type === "text/html") {
            htmlItem = it;
          }
        }
        // Only claim the paste if we actually committed to handling an image
        // (onPaste wired + a readable blob). Otherwise fall through so the
        // html/plain-text path still runs instead of the paste vanishing.
        let handledImage = false;
        for (const imgItem of imgItems) {
          if (_handleImagePaste(imgItem, view, event, onPaste, notePath())) handledImage = true;
        }
        if (handledImage) return true;
        // paste_html_to_markdown off: let the default plain-text paste run.
        if (htmlItem && view.state.facet(prefsFacet).paste_html_to_markdown) {
          const html = cd.getData("text/html");
          if (html && html.trim()) {
            // Async: preventDefault already ran; insert lands when conversion resolves.
            _handleHtmlPaste(html, view, event, onPaste, notePath);
            return true;
          }
        }
        // Plain-text paste (or unsupported file kinds) → default CM6 paste.
        return false;
      },
      // Drag-and-drop of image files. Browsers navigate to a
      // dropped file's file:// URL by default, so dragover AND drop must both
      // preventDefault() for us to receive the drop. The dragover guard is
      // scoped to Files-flavor drags only — so CM6's internal text-selection
      // drag (text/plain flavor) keeps working untouched.
      dragover(event, _view) {
        if (event.dataTransfer && _hasFileFlavor(event.dataTransfer)) {
          event.preventDefault();
        }
        return false;
      },
      drop(event, view) {
        const dt = event.dataTransfer;
        if (!dt || !dt.files || dt.files.length === 0) return false;
        // dragover already preventDefaulted this file drag; do the same here for
        // ANY file drop (before the image check) so a non-image file can't fall
        // through to the browser navigating the webview to its file:// URL.
        event.preventDefault();
        // Embed every dropped image (Obsidian drops all of them); non-image
        // files are consumed (preventDefault above) but not inserted.
        for (const file of Array.from(dt.files)) {
          if (file.type && file.type.startsWith("image/")) {
            _handleImageDrop(file, view, onPaste, notePath());
          }
        }
        return true;
      },
    }),
  ];
}

// Where a note's body starts: after its frontmatter block, if any. A note
// opens with the caret there. Left at 0 it sat inside the hidden YAML, so the
// first click revealed the YAML and the lines under the pointer moved before
// CM6 placed the caret (it landed several lines above the click).
const FRONTMATTER_RE = /^\uFEFF?---\r?\n(?:[\s\S]*?\r?\n)?(?:---|\.\.\.)[ \t]*(?:\r?\n|$)/;
function bodyStart(text) {
  const m = FRONTMATTER_RE.exec(text || "");
  return m ? m[0].length : 0;
}

// CM6 stores every line break as one LF, so an offset counted in the raw text
// of a CRLF file is too large, past the end in a short note.
function toLf(text) {
  return String(text || "").replace(/\r\n?/g, "\n");
}

// Schemes the click handler passes to onExternalLinkClick. Everything else
// stays with onLinkClick, which opens http(s) and vault notes and nothing more.
const EXTERNAL_SCHEME_RE = /^(?:mailto|tel|jasper|obsidian):/i;

/**
 * Create a CodeMirror 6 editor mounted into `parentEl`.
 *
 * @param {HTMLElement} parentEl  Element to mount into (cleared first).
 * @param {object} opts
 * @param {string}   opts.initialDoc   Initial document text.
 * @param {(doc:string)=>void} opts.onChange  Fired on every doc change.
 * @param {(href:string)=>void} [opts.onLinkClick]  Called when a wikilink/url is clicked.
 * @param {(payload:{kind:'image'|'html', ...}) => void} [opts.onPaste]  Fired when an image is pasted; the wrapper handles HTML paste internally.
 * @returns {object} editor handle with control methods.
 */
function create(parentEl, opts) {
  if (!parentEl) throw new Error("JasperEditor.create: parentEl is required");
  const {
    initialDoc = "",
    onChange,
    onLinkClick,
    onTagClick,
    onExternalLinkClick,
    onPaste,
    slashSuggest = null,
    parseLivePreview,
    renderMarkdownFragment,
    renderMarkdown,
    getActivePath,
    getPropertiesDisplay,
    mode = "source",
    vim: vimOn = false,
    prefs,
    pluginExtensions = [],
  } = opts || {};

  const lpOpts = {
    onLinkClick,
    onTagClick,
    onExternalLinkClick,
    parseLivePreview,
    renderMarkdownFragment,
    renderMarkdown,
    getActivePath,
    getPropertiesDisplay,
  };

  // Clear any previous editor content (e.g. re-mounting a tab).
  parentEl.innerHTML = "";

  const doc = toLf(initialDoc);
  const state = EditorState.create({
    doc,
    selection: { anchor: bodyStart(doc) },
    extensions: [
      ...baseExtensions({ onChange, onPaste, slashSuggest, getActivePath }),
      editorInfoField,
      editorViewField,
      editorEditorField,
      editorLivePreviewField,
      modeCompartment.of(livePreviewExt(mode, lpOpts)),
      vimCompartment.of(vimOn ? vim() : []),  // seed from caller so tabs opened while vim is on start in vim
      prefsCompartment.of(prefsExtensions(prefs)),
      pluginCompartment.of(Array.isArray(pluginExtensions) ? pluginExtensions : []),
    ],
  });

  const view = new EditorView({ state, parent: parentEl });

  // Wikilink/url click handling: intercept clicks on CM-rendered links.
  // The listener sits on the host, which outlives this editor (the next
  // editor mounts into the same host), so destroy() must remove it. Left in
  // place, each one kept its whole editor alive and a click on a link ran
  // onLinkClick once per editor ever mounted in that host.
  const onHostClick = (e) => {
    const a = e.target.closest("a");
    if (!a) return;
    const wiki = a.getAttribute("data-wikilink");
    let href = wiki || a.getAttribute("href");
    if (!href || href === "#") return;
    e.preventDefault();
    if (!wiki) {
      const bare = href.replace(/[\u0000-\u0020]/g, "");
      if (EXTERNAL_SCHEME_RE.test(bare) && typeof onExternalLinkClick === "function") {
        onExternalLinkClick(href);
        return;
      }
      if (!/^[a-z][a-z0-9+.-]*:/i.test(bare)) href = decodeHref(href);
    }
    onLinkClick(href);
  };
  if (typeof onLinkClick === "function") {
    parentEl.addEventListener("click", onHostClick);
  }

  return {
    /** Current document text. */
    getDoc() {
      return view.state.doc.toString();
    },
    /**
     * Replace the whole document as an edit: fires onChange (dirty + save) and
     * is undoable. Plugin writes (setViewData) rely on that.
     */
    setDoc(text) {
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: text || "" },
      });
    },
    /**
     * Show another note's text (tab switch, reload from disk). Not an edit:
     * no onChange, and the undo stack is emptied. Kept in history, Cmd+Z after
     * a switch turned the new note into the old one and saved it.
     */
    loadDoc(text) {
      const doc = toLf(text);
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: doc },
        selection: { anchor: bodyStart(doc) },
        annotations: [docLoad.of(true), Transaction.addToHistory.of(false)],
        effects: historyCompartment.reconfigure([]),
      });
      view.dispatch({ effects: historyCompartment.reconfigure(history()) });
    },
    /**
     * Reconfigure the editor mode + vim state without rebuilding the view.
     * @param {object} cfg { mode?: 'source'|'live', vim?: boolean, prefs?: object }
     */
    reconfigure({ mode, vim: vimOn, prefs, pluginExtensions } = {}) {
      if (prefs !== undefined) {
        view.dispatch({ effects: prefsCompartment.reconfigure(prefsExtensions(prefs)) });
      }
      if (mode !== undefined) {
        view.dispatch({
          effects: [
            modeCompartment.reconfigure(livePreviewExt(mode, lpOpts)),
            setEditorMetaEffect.of({ livePreview: mode === "live" }),
          ],
        });
      }
      if (vimOn !== undefined) {
        view.dispatch({
          effects: vimCompartment.reconfigure(vimOn ? vim() : []),
        });
      }
      if (pluginExtensions !== undefined) {
        view.dispatch({
          effects: pluginCompartment.reconfigure(Array.isArray(pluginExtensions) ? pluginExtensions : []),
        });
      }
    },
    setEditorMeta(meta) {
      if (meta && typeof meta === "object") {
        view.dispatch({ effects: setEditorMetaEffect.of(meta) });
      }
    },
    /** Focus the editor. */
    focus() {
      view.focus();
    },
    /**
     * Scroll to (and place the caret at the start of) a 1-based line number.
     * CM6 virtualizes off-screen lines, so callers must go through this rather
     * than walking DOM text nodes. Clamps out-of-range line numbers.
     */
    scrollToLine(lineNo) {
      const n = Math.max(1, Math.min(lineNo | 0, view.state.doc.lines));
      const line = view.state.doc.line(n);
      view.dispatch({
        selection: { anchor: line.from },
        effects: EditorView.scrollIntoView(line.from, { y: "center" }),
      });
      view.focus();
    },
    /**
     * Raw `[[...]]` body (without brackets) of the wikilink under viewport
     * coords, or null. Used by Page Preview (page_preview.js) for Mod+hover
     * in source mode, where links are plain text with no DOM element.
     */
    wikilinkAt(clientX, clientY) {
      const domHit = document.elementFromPoint(clientX, clientY)?.closest?.("[data-wikilink]");
      if (domHit && view.dom.contains(domHit)) {
        const wl = domHit.getAttribute("data-wikilink");
        if (wl) return wl;
      }
      const pos = view.posAtCoords({ x: clientX, y: clientY });
      if (pos == null) return null;
      const line = view.state.doc.lineAt(pos);
      const off = pos - line.from;
      const re = /!?\[\[([^\[\]\n]+?)\]\]/g;
      let m;
      while ((m = re.exec(line.text)) !== null) {
        if (off >= m.index && off <= m.index + m[0].length) return m[1];
      }
      return null;
    },
    /** Tear down the CM view (frees DOM + listeners). */
    destroy() {
      parentEl.removeEventListener("click", onHostClick);
      view.destroy();
    },
    /** Expose the underlying view for tests / advanced use. */
    _view() {
      return view;
    },
  };
}

function livePreviewExt(mode, lpOpts) {
  return mode === "live" ? livePreviewExtension(lpOpts) : [];
}

// Public surface (the IIFE bundle sets global-name=JasperEditor, so these
// become window.JasperEditor.create etc.).
// EditorSelection is re-exported so callers (editor_ui.js wrapSelection) can
// build ranges via a named factory instead of reaching through a live
// selection's .constructor (an undocumented CM6 internal).
export {
  create,
  refreshPluginBlocksEffect,
  getCM,
  Vim,
  EditorSelection,
  DEFAULT_PREFS,
  noteDirection,
  modules,
  deprecatedAliases,
  editorInfoField,
  editorViewField,
  editorEditorField,
  editorLivePreviewField,
};
export default {
  create,
  refreshPluginBlocksEffect,
  getCM,
  Vim,
  EditorSelection,
  DEFAULT_PREFS,
  noteDirection,
  modules,
  deprecatedAliases,
  editorInfoField,
  editorViewField,
  editorEditorField,
  editorLivePreviewField,
};
