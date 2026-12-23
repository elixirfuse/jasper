// Jasper editor — CodeMirror 6 paste and drop handlers.

// Default attachment filename template when the vault config carries none.
// `${date}` is expanded by _expandAttachmentFilename.
const _DEFAULT_ATTACHMENT_FORMAT = "Pasted-${date}.png";

// HTML paste above this byte length skips the synchronous turndown conversion
// (which parses+serializes the whole document on the UI thread) and falls back
// to plain text, bounding worst-case paste latency.
const _MAX_HTML_PASTE_BYTES = 2 * 1024 * 1024;
const _MAX_PASTED_DATA_IMAGES = 16;
const _MAX_PASTED_DATA_IMAGE_BYTES = 10 * 1024 * 1024;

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

// A vault media URL up to its token: `jasper-vault://<token>/`, or on Windows
// `http://jasper-vault.localhost/<token>/` (Rust protocol::resource_prefix).
const _VAULT_URL = "(?:jasper-vault:\\/\\/|https?:\\/\\/jasper-vault\\.localhost\\/)";
const _VAULT_URL_RE = new RegExp(`^${_VAULT_URL}`, "i");
const _VAULT_URL_PATH_RE = new RegExp(`^${_VAULT_URL}[^/?#]+\\/([^?#]*)`, "i");
const _VAULT_URL_TOKEN_RE = new RegExp(`${_VAULT_URL}[^\\s/)]+\\/`, "gi");

/**
 * Extract a clean vault-relative path from an ephemeral `jasper-vault://<token>/<path>` URL,
 * stripping the CSPRNG session token and rejecting traversal/backslashes.
 * @param {string} rawUrl
 * @returns {string|null}
 */
function _parseJasperVaultPath(rawUrl) {
  const m = _VAULT_URL_PATH_RE.exec(String(rawUrl || "").trim());
  if (!m) return null;
  let rel = m[1].replace(/^\/+/, "");
  try {
    rel = decodeURIComponent(rel);
  } catch (_) {
    return null;
  }
  if (!rel || rel.includes("\\") || /[\u0000-\u001f]/.test(rel)) return null;
  if (rel.split("/").includes("..")) return null;
  return rel;
}

/**
 * Decode a `data:image/<type>;base64,<payload>` URL into `{ mime, bytes }`.
 * Returns null for non-image, non-base64, malformed, or oversized payloads.
 * @param {string} rawSrc
 * @returns {{ mime: string, bytes: Uint8Array }|null}
 */
function _decodeDataImageUri(rawSrc) {
  const m = /^data:(image\/[a-z0-9.+-]+)(?:;[^,]*)?;base64,([A-Za-z0-9+/=\s]+)$/i.exec(
    String(rawSrc || "").trim()
  );
  if (!m) return null;
  const mime = m[1].toLowerCase();
  if (!_mimeToExt(mime)) return null;
  const b64 = m[2].replace(/\s+/g, "");
  if (!b64 || Math.floor((b64.length * 3) / 4) > _MAX_PASTED_DATA_IMAGE_BYTES) return null;
  if (typeof atob !== "function") return null;
  try {
    const bin = atob(b64);
    if (bin.length > _MAX_PASTED_DATA_IMAGE_BYTES) return null;
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return { mime, bytes };
  } catch (_) {
    return null;
  }
}

/**
 * Pre-sanitize pasted HTML before Turndown conversion:
 * - Rewrites `jasper-vault://<token>/<path>` img/a tags into `![[<path>]]`/`[[<path>]]`
 *   so the ephemeral session token is never persisted into markdown notes.
 * - Extracts `data:image/...;base64,...` img tags into byte arrays for attachment
 *   saving and strips them from the HTML so megabyte data URIs never land in notes.
 * @param {string} html
 * @returns {{ html: string, dataImages: Array<{ mime: string, bytes: Uint8Array }> }}
 */
export function _sanitizePastedHtml(html) {
  if (!html || typeof DOMParser === "undefined") {
    return { html: html || "", dataImages: [], linkPlaceholders: [] };
  }
  const doc = new DOMParser().parseFromString(html, "text/html");
  const dataImages = [];
  const linkPlaceholders = [];
  if (!doc || !doc.body) {
    return { html: "", dataImages, linkPlaceholders };
  }

  let prefix = "JASPERLINK";
  while (html.includes(prefix)) prefix += "X";

  for (const img of Array.from(doc.body.querySelectorAll("img"))) {
    const src = (img.getAttribute("src") || "").trim();
    if (_VAULT_URL_RE.test(src)) {
      const rel = _parseJasperVaultPath(src);
      if (rel) {
        const token = `${prefix}${linkPlaceholders.length}END`;
        linkPlaceholders.push({ token, wikilink: `![[${rel}]]` });
        img.replaceWith(doc.createTextNode(token));
      } else {
        img.remove();
      }
    } else if (/^data:/i.test(src)) {
      if (dataImages.length < _MAX_PASTED_DATA_IMAGES) {
        const decoded = _decodeDataImageUri(src);
        if (decoded) dataImages.push(decoded);
      }
      img.remove();
    }
  }

  for (const a of Array.from(doc.body.querySelectorAll("a"))) {
    const href = (a.getAttribute("href") || "").trim();
    if (_VAULT_URL_RE.test(href)) {
      const rel = _parseJasperVaultPath(href);
      const text = (a.textContent || "").trim();
      if (rel) {
        const stem = rel.replace(/\.md$/i, "");
        const wikilink =
          text && text !== rel && text !== stem ? `[[${rel}|${text}]]` : `[[${rel}]]`;
        const token = `${prefix}${linkPlaceholders.length}END`;
        linkPlaceholders.push({ token, wikilink });
        a.replaceWith(doc.createTextNode(token));
      } else {
        a.replaceWith(doc.createTextNode(text));
      }
    }
  }

  return { html: doc.body.innerHTML, dataImages, linkPlaceholders };
}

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
 * Convert sanitized HTML to Markdown. Prefers the Rust converter
 * (`paste_html_to_markdown`: html5ever + a Turndown port, off the UI thread,
 * depth-capped against hostile nesting); falls back to the vendored Turndown
 * bundle when the command is unavailable or fails (headless tests, older
 * backends).
 * @param {string} cleanHtml
 * @returns {Promise<string>}
 */
async function _htmlToMarkdown(cleanHtml) {
  const invoke =
    typeof window !== "undefined" && window.__TAURI__ && window.__TAURI__.core
      ? window.__TAURI__.core.invoke
      : null;
  if (typeof invoke === "function") {
    try {
      const md = await invoke("paste_html_to_markdown", { html: cleanHtml });
      if (typeof md === "string") return md;
    } catch (_) {
      // fall through to Turndown
    }
  }
  if (
    typeof window !== "undefined" &&
    window.JasperTurndown &&
    typeof window.JasperTurndown.htmlToMarkdown === "function"
  ) {
    try {
      return window.JasperTurndown.htmlToMarkdown(cleanHtml);
    } catch (_) {
      return "";
    }
  }
  return "";
}

/**
 * Handles HTML paste events by converting HTML to Markdown and inserting it.
 * Strips ephemeral `jasper-vault://<token>/` prefixes and routes `data:image/`
 * embeds to `onPaste` attachment creation (Obsidian 1.16 parity).
 * `preventDefault` runs synchronously; conversion is async, so the returned
 * promise resolves once the insert (or fallback) has been dispatched.
 * @param {string} html - The HTML content being pasted.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {ClipboardEvent} event - The paste event.
 * @param {Function} [onPaste] - Image callback, used to save pasted `data:` images as attachments.
 * @param {() => (string|null)} [getNotePath] - Path of the note the view shows now.
 * @returns {Promise<void>}
 */
export async function _handleHtmlPaste(html, view, event, onPaste, getNotePath) {
  event.preventDefault();
  const pathNow = () => (typeof getNotePath === "function" ? getNotePath() : null);
  const notePath = pathNow();
  // Read the plain-text flavor now: clipboardData is only valid during the event.
  const plainText = (event.clipboardData && event.clipboardData.getData("text/plain")) || "";
  let md = "";
  let dataImages = [];
  let linkPlaceholders = [];
  // Very large HTML skips conversion (the DOMParser pre-pass still runs on the
  // UI thread); the plain-text fallback below keeps the paste responsive.
  if (html.length <= _MAX_HTML_PASTE_BYTES) {
    const sanitized = _sanitizePastedHtml(html);
    dataImages = sanitized.dataImages;
    linkPlaceholders = sanitized.linkPlaceholders;
    const cleanHtml = sanitized.html;
    if (cleanHtml.trim()) md = await _htmlToMarkdown(cleanHtml);
  }
  // A tab switch meanwhile left this view closed or showing another note.
  if (pathNow() !== notePath || (view.dom && !view.dom.isConnected)) {
    if (typeof showToast === "function") showToast(I18n.t("toast.paste_note_left"));
    return;
  }
  if (md) {
    for (const { token, wikilink } of linkPlaceholders) {
      md = md.split(token).join(wikilink);
    }
    // Belt-and-suspenders: strip any surviving jasper-vault://<token>/ prefix.
    md = md.replace(_VAULT_URL_TOKEN_RE, "");
    _insertAtSelection(view, md);
  } else if (dataImages.length === 0) {
    const fallback = (plainText || html).replace(_VAULT_URL_TOKEN_RE, "");
    // Bound the fallback insert: the turndown pass was skipped (oversize) so
    // the raw text/html lands in the buffer in one dispatch. Truncate to the
    // same cap that gates the turndown pass, or a multi-MB string freezes the
    // UI thread in the CM6 transaction that follows.
    if (fallback.length > _MAX_HTML_PASTE_BYTES) {
      const truncated = fallback.slice(0, _MAX_HTML_PASTE_BYTES);
      _insertAtSelection(view, truncated);
      if (typeof showToast === "function") {
        const msg = typeof I18n !== "undefined" && I18n.t
          ? I18n.t("toast.paste_truncated", { limit: _MAX_HTML_PASTE_BYTES })
          : `Paste truncated to ${_MAX_HTML_PASTE_BYTES} characters`;
        showToast(msg);
      }
      return;
    }
    _insertAtSelection(view, fallback);
    return;
  }

  // Embedded `data:` images become real attachments instead of megabyte base64 blobs in the note.
  if (dataImages.length > 0 && typeof onPaste === "function") {
    const stamp = _formatPasteDate(new Date());
    dataImages.forEach((img, i) => {
      const mimeExt = _mimeToExt(img.mime);
      const filename = _expandAttachmentFilename(
        _attachmentFormat(),
        mimeExt,
        stamp + (i ? `-${i + 1}` : "")
      );
      try {
        onPaste({ kind: "image", filename, bytes: img.bytes, view, notePath });
      } catch (e) {
        try { console.error("pasted data-image handler threw", e); } catch (_) {}
      }
    });
  }
}

/**
 * Inserts text at the current cursor selection in the editor.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {string} text - The text content to insert.
 */
export function _insertAtSelection(view, text) {
  const sel = view.state.selection.main;
  // CM6 stores LF: counted with CRLF, the caret could land past the end, and
  // the throw lost the paste.
  const insert = String(text || "").replace(/\r\n?/g, "\n");
  view.dispatch({
    changes: { from: sel.from, to: sel.to, insert },
    selection: { anchor: sel.from + insert.length },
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
 * @param {string|null} notePath - The note the event happened in; the read is async.
 */
function _readBlobAndEmit(blob, filename, view, onPaste, notePath) {
  blob
    .arrayBuffer()
    .then((buf) => {
      const bytes = new Uint8Array(buf);
      try {
        onPaste({ kind: "image", filename, bytes, view, notePath });
      } catch (e) {
        try { console.error("attachment paste/drop handler threw", e); } catch (_) {}
      }
    })
    .catch((e) => {
      if (typeof showToast === "function") showToast(I18n.t("toast.paste_image_failed"));
      try { console.error("attachment blob read failed", e); } catch (_) {}
    });
}

/**
 * Handles a single image paste item by reading it and triggering onPaste.
 * @param {DataTransferItem} imgItem - The clipboard item containing the image.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {ClipboardEvent} event - The paste event.
 * @param {Function} onPaste - The callback handling the pasted image.
 * @param {string|null} notePath - The note being pasted into.
 * @returns {boolean} True if the paste was handled, false otherwise.
 */
export function _handleImagePaste(imgItem, view, event, onPaste, notePath) {
  if (typeof onPaste !== "function") return false;
  const blob = imgItem.getAsFile();
  if (!blob) return false;
  event.preventDefault();
  const mimeExt = _mimeToExt(imgItem.type);
  const dateStamp = _formatPasteDate(new Date());
  const filename = _expandAttachmentFilename(_attachmentFormat(), mimeExt, dateStamp);
  _readBlobAndEmit(blob, filename, view, onPaste, notePath);
  return true;
}

/**
 * Handles a single image drop by reading it and triggering onPaste.
 * @param {File} file - The dropped file object.
 * @param {EditorView} view - The CodeMirror editor view.
 * @param {Function} onPaste - The callback handling the dropped image.
 * @param {string|null} notePath - The note being dropped into.
 */
export function _handleImageDrop(file, view, onPaste, notePath) {
  if (typeof onPaste !== "function") return;
  const mimeExt = _mimeToExt(file.type);
  const dateStamp = _formatPasteDate(new Date());
  const filename = _resolveDropFilename(file.name, mimeExt, dateStamp);
  _readBlobAndEmit(file, filename, view, onPaste, notePath);
}
