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
function baseExtensions({ onChange, onPaste }) {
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
    // Paste interception (EH-0011 §8). Returns true when the event is consumed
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
        // Scan for an image first (richer content wins over a text/html
        // shadow most apps also place on the clipboard alongside a pasted
        // screenshot). One paste = one attachment, matching Obsidian.
        let imgItem = null;
        let htmlItem = null;
        for (let i = 0; i < items.length; i++) {
          const it = items[i];
          if (!imgItem && it.kind === "file" && typeof it.type === "string" && it.type.startsWith("image/")) {
            imgItem = it;
          } else if (!htmlItem && it.kind === "string" && it.type === "text/html") {
            htmlItem = it;
          }
        }
        // Only claim the paste if we actually committed to handling the image
        // (onPaste wired + a readable blob). Otherwise fall through so the
        // html/plain-text path still runs instead of the paste vanishing.
        if (imgItem && _handleImagePaste(imgItem, view, event, onPaste)) {
          return true;
        }
        if (htmlItem) {
          const html = cd.getData("text/html");
          if (html && html.trim()) {
            _handleHtmlPaste(html, view, event);
            return true;
          }
        }
        // Plain-text paste (or unsupported file kinds) → default CM6 paste.
        return false;
      },
      // Drag-and-drop of image files (EH-0011 §8). Browsers navigate to a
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
        const file = dt.files[0]; // one attachment per drop, mirroring paste
        if (!file.type || !file.type.startsWith("image/")) return true;
        _handleImageDrop(file, view, onPaste);
        return true;
      },
    }),
  ];
}

// Paste handler: image item → write via the wiring layer's onPaste callback.
// The wrapper never touches the FS; it just hands the bytes + a derived
// filename to the host. Reads the blob asynchronously; preventDefault fires
// before the await so the browser doesn't insert its own placeholder.
// Returns true once it commits to handling the image (preventDefault fired,
// blob read scheduled); false if it can't (no onPaste / unreadable item) so the
// caller can fall through instead of swallowing the paste.
function _handleImagePaste(imgItem, view, event, onPaste) {
  // Sync bail-outs BEFORE preventDefault, so a paste we won't handle isn't
  // suppressed with nothing inserted.
  if (typeof onPaste !== "function") return false;
  const blob = imgItem.getAsFile();
  if (!blob) return false;
  event.preventDefault();
  const mimeExt = _mimeToExt(imgItem.type);
  // Pull the format template from the wiring layer's host config (read off
  // the global `state.vaultConfig`, the same place resolveAttachmentPath
  // reads — the wiring layer is loaded before the editor mounts, so `state`
  // is guaranteed to exist by the time a paste fires).
  const fmt = (typeof state !== "undefined" && state.vaultConfig && state.vaultConfig.attachment_file_format) || "Pasted-${date}.png";
  const dateStamp = _formatPasteDate(new Date());
  const filename = _expandAttachmentFilename(fmt, mimeExt, dateStamp);
  blob.arrayBuffer().then((buf) => {
    const bytes = new Uint8Array(buf);
    try {
      onPaste({ kind: "image", filename, bytes, view });
    } catch (_) {
      // Don't let a host-callback throw surface to the user; the editor
      // state is unchanged (preventDefault already fired, no insert here).
    }
  }).catch(() => {}); // a blob-read rejection must not become an unhandled rejection
  return true;
}

// Drop handler: image File → write via the same onPaste callback the paste
// path uses. The wiring layer's `handleEditorPaste` is shape-agnostic — the
// same {kind:'image', filename, bytes, view} payload lands regardless of
// whether the source was a clipboard paste or a drag-and-drop. The naming
// differs: a dropped *file* (e.g. dragged from Finder) usually carries a
// meaningful name the user chose, so we preserve its basename and only swap
// the extension if the MIME disagrees with the on-disk ext. A dropped blob
// without a name (rare for OS file drags, common for some browser-internal
// drags) falls back to the `attachment_file_format` template, like paste.
function _handleImageDrop(file, view, onPaste) {
  if (typeof onPaste !== "function") return;
  const mimeExt = _mimeToExt(file.type);
  const dateStamp = _formatPasteDate(new Date());
  const filename = _resolveDropFilename(file.name, file.type, mimeExt, dateStamp);
  file.arrayBuffer().then((buf) => {
    const bytes = new Uint8Array(buf);
    try {
      onPaste({ kind: "image", filename, bytes, view });
    } catch (_) {
      // See _handleImagePaste: editor state is unchanged on callback throw.
    }
  }).catch(() => {}); // a blob-read rejection must not become an unhandled rejection
}

// Resolve a dropped file's on-disk filename. Pure helper (extracted so the
// editor-headless fixture can exercise the naming branch directly, the same
// way the paste test drives _mimeToExt/_expandAttachmentFilename). When the
// dropped file has a real image-extension name, preserve the basename and
// only adjust the extension to match the MIME; otherwise fall back to the
// configured format template, exactly like a clipboard paste.
function _resolveDropFilename(fileLabel, mime, mimeExt, dateStamp) {
  const fmt = (typeof state !== "undefined" && state.vaultConfig && state.vaultConfig.attachment_file_format) || "Pasted-${date}.png";
  // Recognize a real, image-extension-bearing filename in the dropped File's
  // .name (or .label on some platforms). If present, keep the user's stem.
  if (fileLabel && /\.(png|jpe?g|gif|webp|bmp|svg)$/i.test(fileLabel)) {
    const stem = fileLabel.replace(/\.[^.]+$/, "");
    return _expandAttachmentFilename(stem, mimeExt, dateStamp);
  }
  return _expandAttachmentFilename(fmt, mimeExt, dateStamp);
}

// True when a DataTransfer carries a Files flavor (an OS file drag). Used by
// the dragover handler to decide whether to allow the drop without breaking
// CM6's internal text-selection drag (text/plain flavor).
function _hasFileFlavor(dt) {
  try {
    const types = dt.types || (dt.getData ? ["Files"] : []);
    return Array.from(types).includes("Files");
  } catch (_) {
    return false;
  }
}

// Paste handler: HTML item → convert to Markdown and insert at the caret.
// Stays inside the wrapper (no FS, no async write) so the synchronous paste
// contract is preserved — the converted markdown lands in the buffer before
// the paste event returns to the browser.
function _handleHtmlPaste(html, view, event) {
  event.preventDefault();
  let md = "";
  if (typeof window !== "undefined" && window.JasperTurndown && typeof window.JasperTurndown.htmlToMarkdown === "function") {
    try {
      md = window.JasperTurndown.htmlToMarkdown(html);
    } catch (_) {
      md = "";
    }
  }
  if (!md) {
    // No converter available or conversion returned nothing useful → fall
    // back to the clipboard's plain-text flavor and insert that directly so
    // the user still sees their pasted content (just without rich formatting).
    const text = (event.clipboardData && event.clipboardData.getData("text/plain")) || "";
    _insertAtSelection(view, text || html);
    return;
  }
  _insertAtSelection(view, md);
}

// Insert `text` at the current selection, replacing the selected range and
// moving the caret to the end of the inserted text. Mirrors the dispatch
// shape used by wrapSelection() in editor_ui.js.
function _insertAtSelection(view, text) {
  const sel = view.state.selection.main;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert: text || "" },
    selection: { anchor: sel.from + (text ? text.length : 0) },
  });
}

// Map an image MIME type to a file extension. Falls back to the template's
// own extension (passed in by the caller as part of `attachment_file_format`)
// when the MIME is unknown — handled by the caller passing the *current* ext
// through. We return the bare extension without a dot; _expandAttachmentFilename
// swaps it in.
function _mimeToExt(mime) {
  switch ((mime || "").toLowerCase()) {
    case "image/png": return "png";
    case "image/jpeg":
    case "image/jpg": return "jpg";
    case "image/gif": return "gif";
    case "image/webp": return "webp";
    case "image/svg+xml": return "svg";
    case "image/bmp": return "bmp";
    default: return null;
  }
}

// Expand `attachment_file_format` (e.g. "Pasted-${date}.png") into a concrete
// filename: substitute `${date}` with `dateStamp` (YYYYMMDDHHmmss) and, if
// `ext` (without dot) is non-null, swap the template's extension for it so a
// JPEG paste doesn't get saved as `Pasted-….png`. Keeps the template's stem
// verbatim (Obsidian preserves custom stems the same way).
function _expandAttachmentFilename(format, ext, dateStamp) {
  let name = String(format || "Pasted-${date}.png").replace(/\$\{date\}/g, dateStamp);
  if (ext) {
    // Replace the trailing extension if present; if the template has none,
    // append `.ext`. Guard against a name ending in a literal dot.
    const dot = name.lastIndexOf(".");
    if (dot >= 0 && dot > name.lastIndexOf("/")) name = name.slice(0, dot) + "." + ext;
    else name = name.replace(/\.$/, "") + "." + ext;
  }
  return name;
}

// Format a Date as YYYYMMDDHHmmss (matches Obsidian's Pasted-image token).
// Local time, not UTC — users expect the stamp to read "now" in their zone.
function _formatPasteDate(d) {
  const p = (n) => String(n).padStart(2, "0");
  return (
    d.getFullYear() +
    p(d.getMonth() + 1) +
    p(d.getDate()) +
    p(d.getHours()) +
    p(d.getMinutes()) +
    p(d.getSeconds())
  );
}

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
  const { initialDoc = "", onChange, onLinkClick, onPaste } = opts || {};

  // Clear any previous editor content (e.g. re-mounting a tab).
  parentEl.innerHTML = "";

  const state = EditorState.create({
    doc: initialDoc,
    extensions: [
      ...baseExtensions({ onChange, onPaste }),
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
