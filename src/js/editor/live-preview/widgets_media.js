// Audio / video / PDF embed widget for Live Preview.
//
// These targets used to fall through to NoteEmbedWidget, which renders a
// target as Markdown: a binary file has none to show. The reading view gives
// audio/video their own element (parse/render.rs::emit_link) and PDFs a
// first-page canvas (postprocessors/pdf.js); this widget matches both.

import { WidgetType } from "@codemirror/view";
import { makeEditButton } from "./widgets_inline.js";

// Same extension sets as the attachment view (view_mounts.js::_ATTACHMENT_KINDS)
// and parse/render.rs::media_tag.
const MEDIA_KINDS = [
  ["audio", /\.(mp3|wav|m4a|ogg|flac)$/i],
  ["video", /\.(mp4|webm|mov|ogv)$/i],
  ["pdf", /\.pdf$/i],
];

// "audio" | "video" | "pdf" for an embed target (ignoring `#subpath`), else null.
export function mediaEmbedKind(target) {
  const clean = (target || "").split("#")[0];
  const hit = MEDIA_KINDS.find(([, re]) => re.test(clean));
  return hit ? hit[0] : null;
}

export class MediaEmbedWidget extends WidgetType {
  constructor({ kind, target, src, callbacks, from, to }) {
    super();
    this.kind = kind;
    this.target = target;
    // Until the Rust parse supplies the resource prefix, `src` is the bare
    // vault path, which would load against the app origin. Wait for the URL.
    this.src = typeof src === "string" && /^(?:jasper-vault|https?):/i.test(src) ? src : null;
    this.callbacks = callbacks;
    this.from = from;
    this.to = to;
  }
  eq(other) {
    return other instanceof MediaEmbedWidget && other.kind === this.kind
      && other.target === this.target && other.src === this.src;
  }
  toDOM(view) {
    const wrap = document.createElement("div");
    wrap.className = `cm-embed-block cm-lp-media-embed internal-embed is-${this.kind}`;
    if (this.kind === "pdf") {
      this._buildPdf(wrap);
    } else if (this.src) {
      const el = document.createElement(this.kind);
      el.controls = true;
      // Fetch only what the controls need until the user presses play.
      el.preload = "metadata";
      el.src = this.src;
      wrap.appendChild(el);
    } else {
      wrap.textContent = this.target;
    }
    wrap.appendChild(makeEditButton(view, this.from));
    return wrap;
  }
  // Title (opens the PDF in its own tab) plus the first page once pdf.js has
  // rendered it. With no renderer or a failed render, the title alone stays.
  _buildPdf(wrap) {
    const title = document.createElement("div");
    title.className = "cm-lp-note-embed-title";
    title.textContent = this.target;
    title.addEventListener("click", (e) => {
      e.stopPropagation();
      this.callbacks?.onLinkClick?.(this.target);
    });
    wrap.appendChild(title);
    const render = globalThis._renderPdfPreview;
    if (!this.src || typeof render !== "function") return;
    render(this.src).then((canvas) => {
      if (canvas && wrap.isConnected) title.after(canvas);
    }).catch(() => {});
  }
  ignoreEvent() {
    // Let clicks reach the native media controls instead of moving the caret.
    return true;
  }
  get estimatedHeight() {
    return this.kind === "audio" ? 54 : 240;
  }
}
