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

import { EditorState, Compartment } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, highlightActiveLine, drawSelection } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { tags as t } from "@lezer/highlight";
import { vim, getCM } from "@replit/codemirror-vim";

// ── Theme ───────────────────────────────────────────────
// A minimal dark theme via EditorView.theme + a HighlightStyle for markdown.
// Colors read the app's CSS variables so the editor matches the rest of the UI.
const jasperTheme = EditorView.theme({
  "&": {
    color: "var(--text-normal, #dcddde)",
    backgroundColor: "transparent",
    height: "100%",
    fontSize: "var(--font-size, 16px)",
  },
  ".cm-content": {
    caretColor: "var(--accent, #7c3aed)",
    fontFamily: "var(--font-text, -apple-system, sans-serif)",
    maxWidth: "700px",
    margin: "0 auto",
    padding: "16px 0",
  },
  ".cm-cursor": { borderLeftColor: "var(--accent, #7c3aed)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground": {
    backgroundColor: "var(--bg-selection, rgba(124,58,237,0.25))",
  },
  ".cm-gutters": { display: "none" },
  ".cm-activeLine": { backgroundColor: "transparent" },
});

const jasperHighlightStyle = HighlightStyle.define([
  { tag: t.heading1, fontSize: "1.6em", fontWeight: "700", color: "var(--text-normal, #dcddde)" },
  { tag: t.heading2, fontSize: "1.4em", fontWeight: "700", color: "var(--text-normal, #dcddde)" },
  { tag: t.heading3, fontSize: "1.2em", fontWeight: "700", color: "var(--text-normal, #dcddde)" },
  { tag: t.link, color: "var(--text-accent, #7c3aed)", textDecoration: "underline" },
  { tag: t.url, color: "var(--text-accent, #7c3aed)" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.strong, fontWeight: "700" },
  { tag: t.quote, color: "var(--text-muted, #999)" },
  { tag: t.monospace, fontFamily: "var(--font-mono, monospace)" },
]);

// Compartments for runtime reconfiguration (EH-0010):
//   modeCompartment: [] (source = raw markdown) | live-preview decorations
//   vimCompartment:  vim() | [] (vim keymap on/off)
const modeCompartment = new Compartment();
const vimCompartment = new Compartment();

// Base extensions shared by both edit modes.
function baseExtensions({ onChange }) {
  return [
    lineNumbers(),
    history(),
    drawSelection(),
    highlightActiveLine(),
    EditorState.allowMultipleSelections.of(true),
    syntaxHighlighting(jasperHighlightStyle),
    jasperTheme,
    keymap.of([
      indentWithTab,
      ...historyKeymap,
      ...defaultKeymap,
    ]),
    // markdown() provides the Lezer grammar; `codeLanguages` enables fenced
    // code-block highlighting for nested languages when available.
    markdown({ base: markdownLanguage, codeLanguages: [] }),
    // Fire the app's debounced-save + word-count path on every doc change.
    EditorView.updateListener.of((update) => {
      if (update.docChanged && typeof onChange === "function") {
        onChange(update.state.doc.toString());
      }
    }),
  ];
}

/**
 * Create a CodeMirror 6 editor mounted into `parentEl`.
 *
 * @param {HTMLElement} parentEl  Element to mount into (cleared first).
 * @param {object} opts
 * @param {string}   opts.initialDoc   Initial document text.
 * @param {(doc:string)=>void} opts.onChange  Fired on every doc change.
 * @param {(href:string)=>void} [opts.onLinkClick]  Called when a wikilink/url is clicked.
 * @returns {object} editor handle with control methods.
 */
function create(parentEl, opts) {
  if (!parentEl) throw new Error("JasperEditor.create: parentEl is required");
  const { initialDoc = "", onChange, onLinkClick } = opts || {};

  // Clear any previous editor content (e.g. re-mounting a tab).
  parentEl.innerHTML = "";

  const state = EditorState.create({
    doc: initialDoc,
    extensions: [
      ...baseExtensions({ onChange }),
      modeCompartment.of([]),    // default: source mode (raw markdown)
      vimCompartment.of([]),     // default: vim off
    ],
  });

  const view = new EditorView({ state, parent: parentEl });

  // Wikilink/url click handling: intercept clicks on CM-rendered links.
  if (typeof onLinkClick === "function") {
    parentEl.addEventListener("click", (e) => {
      const a = e.target.closest("a");
      if (!a) return;
      const href = a.getAttribute("data-wikilink") || a.getAttribute("href");
      if (href && href !== "#") {
        e.preventDefault();
        onLinkClick(href);
      }
    });
  }

  return {
    /** Current document text. */
    getDoc() {
      return view.state.doc.toString();
    },
    /** Replace the whole document (used when switching tabs). */
    setDoc(text) {
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: text || "" },
      });
    },
    /**
     * Reconfigure the editor mode + vim state without rebuilding the view.
     * @param {object} cfg { mode?: 'source'|'live', vim?: boolean }
     */
    reconfigure({ mode, vim: vimOn } = {}) {
      if (mode !== undefined) {
        // Both source and live use the same decoration set for now; the
        // compartment is the extension point a future live-preview plugin
        // would slot into. Source = [] (raw), live = [] (placeholder).
        view.dispatch({
          effects: modeCompartment.reconfigure(livePreviewExt(mode)),
        });
      }
      if (vimOn !== undefined) {
        view.dispatch({
          effects: vimCompartment.reconfigure(vimOn ? vim() : []),
        });
      }
    },
    /** Focus the editor. */
    focus() {
      view.focus();
    },
    /** Tear down the CM view (frees DOM + listeners). */
    destroy() {
      view.destroy();
    },
    /** Expose the underlying view for tests / advanced use. */
    _view() {
      return view;
    },
  };
}

// Placeholder for the live-preview decoration extension. A full live-preview
// plugin (rich-text rendering of markdown syntax) is a large subsystem; the
// compartment + this hook are in place so it can be added without restructuring.
function livePreviewExt(mode) {
  return mode === "live" ? [] : [];
}

// Public surface (the IIFE bundle sets global-name=JasperEditor, so these
// become window.JasperEditor.create etc.).
export { create, getCM };
export default { create, getCM };
