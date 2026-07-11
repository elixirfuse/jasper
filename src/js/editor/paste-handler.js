// Jasper editor — CodeMirror 6 paste and drop handlers.

// Default attachment filename template when the vault config carries none.
// `${date}` is expanded by _expandAttachmentFilename.
const _DEFAULT_ATTACHMENT_FORMAT = "Pasted-${date}.png";

// HTML paste above this byte length skips the synchronous turndown conversion
// (which parses+serializes the whole document on the UI thread) and falls back
// to plain text, bounding worst-case paste latency.
const _MAX_HTML_PASTE_BYTES = 2 * 1024 * 1024;

// Single source of truth for image MIME → file extension. `_mimeToExt` reads it
// (with a subtype fallback for unlisted image types); the known-extension set
// for keeping a dropped file's original name is derived from its values, so the
// two never drift.
const _IMAGE_EXT_BY_MIME = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/jpg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
  "image/svg+xml": "svg",
  "image/bmp": "bmp",
};
const _IMAGE_EXTS = new Set([...Object.values(_IMAGE_EXT_BY_MIME), "jpeg"]);

/** Configured attachment filename template, or the default. */
function _attachmentFormat() {
  return (
    (typeof state !== "undefined" &&
      state.vaultConfig &&
      state.vaultConfig.attachment_file_format) ||
    _DEFAULT_ATTACHMENT_FORMAT
  );
}

/**
 * Resolves a dropped file's on-disk filename using format rules.
 * @param {string} fileLabel - The original name of the dropped file.
 * @param {string} mimeExt - The file extension derived from the MIME type.
 * @param {string} dateStamp - The timestamp formatted as a string.
 * @returns {string} The resolved filename.
 */
export function _resolveDropFilename(fileLabel, mimeExt, dateStamp) {
  const origExt = fileLabel && (fileLabel.match(/\.([^.]+)$/) || [])[1];
  if (origExt && _IMAGE_EXTS.has(origExt.toLowerCase())) {
    const stem = fileLabel.replace(/\.[^.]+$/, "");
    const ext = mimeExt || origExt.toLowerCase();
    return _expandAttachmentFilename(stem, ext, dateStamp);
  }
  return _expandAttachmentFilename(_attachmentFormat(), mimeExt, dateStamp);
}

/**
 * Checks if the data transfer contains file data.
 * @param {DataTransfer} dt - The data transfer object.
 * @returns {boolean} True if the data transfer has a file flavor.
 */
export function _hasFileFlavor(dt) {
  try {
    const types = dt.types || (dt.getData ? ["Files"] : []);
    return Array.from(types).includes("Files");
  } catch (_) {
    return false;
  }
}

/**
 * Handles HTML paste events by converting HTML to Markdown and inserting it.
 * @param {string} html - The HTML content being pasted.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {ClipboardEvent} event - The paste event.
 */
export function _handleHtmlPaste(html, view, event) {
  event.preventDefault();
  let md = "";
  // Skip the synchronous turndown pass for very large HTML — it would freeze
  // the UI thread; the plain-text fallback below keeps the paste responsive.
  if (
    html.length <= _MAX_HTML_PASTE_BYTES &&
    typeof window !== "undefined" &&
    window.JasperTurndown &&
    typeof window.JasperTurndown.htmlToMarkdown === "function"
  ) {
    try {
      md = window.JasperTurndown.htmlToMarkdown(html);
    } catch (_) {
      md = "";
    }
  }
  if (!md) {
    const text = (event.clipboardData && event.clipboardData.getData("text/plain")) || "";
    const fallback = text || html;
    // Bound the fallback insert: the turndown pass was skipped (oversize) so
    // the raw text/html lands in the buffer in one dispatch. Truncate to the
    // same cap that gate the turndown pass, or a multi-MB string freezes the
    // UI thread in the CM6 transaction that follows.
    if (fallback.length > _MAX_HTML_PASTE_BYTES) {
      const truncated = fallback.slice(0, _MAX_HTML_PASTE_BYTES);
      _insertAtSelection(view, truncated);
      if (typeof showToast === "function") {
        showToast(`Paste truncated to ${_MAX_HTML_PASTE_BYTES} characters`);
      }
      return;
    }
    _insertAtSelection(view, fallback);
    return;
  }
  _insertAtSelection(view, md);
}

/**
 * Inserts text at the current cursor selection in the editor.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {string} text - The text content to insert.
 */
export function _insertAtSelection(view, text) {
  const sel = view.state.selection.main;
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert: text || "" },
    selection: { anchor: sel.from + (text ? text.length : 0) },
  });
}

/**
 * Maps an image MIME type to its corresponding file extension.
 * @param {string} mime - The image MIME type.
 * @returns {string|null} The file extension, or null if not an image type.
 */
export function _mimeToExt(mime) {
  const m = (mime || "").toLowerCase();
  if (_IMAGE_EXT_BY_MIME[m]) return _IMAGE_EXT_BY_MIME[m];
  // Unknown but still an image (avif, heic, tiff, …): derive the extension from
  // the MIME subtype so the bytes aren't mislabeled `.png`. Strip any `+suffix`
  // (e.g. svg+xml) and keep only safe filename characters.
  const sub = /^image\/([a-z0-9.+-]+)/.exec(m);
  if (sub) {
    const ext = sub[1].split("+")[0].replace(/[^a-z0-9]/g, "");
    if (ext) return ext;
  }
  return null;
}

/**
 * Expands an attachment filename format string with file extension and timestamp.
 * @param {string} format - The format string (e.g. "Pasted-${date}.png").
 * @param {string} ext - The target file extension.
 * @param {string} dateStamp - The formatted date/time stamp.
 * @returns {string} The expanded concrete filename.
 */
export function _expandAttachmentFilename(format, ext, dateStamp) {
  let name = String(format || _DEFAULT_ATTACHMENT_FORMAT).replace(/\$\{date\}/g, dateStamp);
  if (ext) {
    const dot = name.lastIndexOf(".");
    if (dot >= 0 && dot > name.lastIndexOf("/")) name = name.slice(0, dot) + "." + ext;
    else name = name.replace(/\.$/, "") + "." + ext;
  }
  return name;
}

/**
 * Formats a Date object as a timestamp string (YYYYMMDDHHmmssSSS).
 * @param {Date} d - The date object to format.
 * @returns {string} The formatted timestamp.
 */
export function _formatPasteDate(d) {
  const p = (n) => String(n).padStart(2, "0");
  const p3 = (n) => String(n).padStart(3, "0");
  return (
    d.getFullYear() +
    p(d.getMonth() + 1) +
    p(d.getDate()) +
    p(d.getHours()) +
    p(d.getMinutes()) +
    p(d.getSeconds()) +
    p3(d.getMilliseconds())
  );
}

/**
 * Read a blob's bytes and hand them to the paste/drop wiring. Shared by the
 * paste and drop paths (identical body). Surfaces a read failure instead of
 * swallowing it: the DOM event was already preventDefault'd/claimed, so a
 * silent failure would look like the image simply vanished.
 * @param {Blob} blob
 * @param {string} filename
 * @param {EditorView} view
 * @param {Function} onPaste
 */
function _readBlobAndEmit(blob, filename, view, onPaste) {
  blob
    .arrayBuffer()
    .then((buf) => {
      const bytes = new Uint8Array(buf);
      try {
        onPaste({ kind: "image", filename, bytes, view });
      } catch (e) {
        try { console.error("attachment paste/drop handler threw", e); } catch (_) {}
      }
    })
    .catch((e) => {
      if (typeof showToast === "function") showToast("Could not read the pasted image");
      try { console.error("attachment blob read failed", e); } catch (_) {}
    });
}

/**
 * Handles a single image paste item by reading it and triggering onPaste.
 * @param {DataTransferItem} imgItem - The clipboard item containing the image.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {ClipboardEvent} event - The paste event.
 * @param {Function} onPaste - The callback handling the pasted image.
 * @returns {boolean} True if the paste was handled, false otherwise.
 */
export function _handleImagePaste(imgItem, view, event, onPaste) {
  if (typeof onPaste !== "function") return false;
  const blob = imgItem.getAsFile();
  if (!blob) return false;
  event.preventDefault();
  const mimeExt = _mimeToExt(imgItem.type);
  const dateStamp = _formatPasteDate(new Date());
  const filename = _expandAttachmentFilename(_attachmentFormat(), mimeExt, dateStamp);
  _readBlobAndEmit(blob, filename, view, onPaste);
  return true;
}

/**
 * Handles a single image drop by reading it and triggering onPaste.
 * @param {File} file - The dropped file object.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {Function} onPaste - The callback handling the dropped image.
 */
export function _handleImageDrop(file, view, onPaste) {
  if (typeof onPaste !== "function") return;
  const mimeExt = _mimeToExt(file.type);
  const dateStamp = _formatPasteDate(new Date());
  const filename = _resolveDropFilename(file.name, mimeExt, dateStamp);
  _readBlobAndEmit(file, filename, view, onPaste);
}
