// Public entry point for Jasper's CodeMirror 6 Live Preview extension.

import { Decoration, EditorView } from "@codemirror/view";
import { Prec } from "@codemirror/state";
import {
  decodeHref,
  editorFocusField,
  interactionStatePlugin,
  isSafeUrl,
  livePreviewConfigFacet,
  livePreviewDocField,
  setFocusEffect,
} from "./state.js";
import {
  livePreviewBlockField,
  livePreviewInlinePlugin,
  rustLivePreviewSyncPlugin,
} from "./decorations.js";

/**
 * Assemble the CM6 extension array for Obsidian-parity Live Preview.
 * @param {object} opts
 */
export function livePreviewExtension(opts = {}) {
  let downPos = null;
  let wasCursorInside = false;

  return [
    livePreviewConfigFacet.of(opts),
    editorFocusField,
    livePreviewDocField,
    interactionStatePlugin,
    livePreviewBlockField,
    // Below plugin editor extensions: a plugin widget that replaces a whole
    // construct must win over the replace decorations that hide its markup.
    // Dataview's inline query replaces `= expr` backticks included; with the
    // backtick-hiding replace on top, CM drew neither and the query vanished.
    Prec.low(livePreviewInlinePlugin),
    rustLivePreviewSyncPlugin,
    EditorView.atomicRanges.of((view) => {
      const p = view.plugin(livePreviewInlinePlugin);
      return p ? p.atomicRanges : Decoration.none;
    }),
    EditorView.editorAttributes.of({ class: "cm-live-preview" }),
    EditorView.domEventHandlers({
      focus(_e, view) {
        if (!view.state.field(editorFocusField, false)) {
          view.dispatch({ effects: setFocusEffect.of(true) });
        }
        return false;
      },
      blur(_e, view) {
        if (view.state.field(editorFocusField, false)) {
          view.dispatch({ effects: setFocusEffect.of(false) });
        }
        return false;
      },
      mousedown(e, view) {
        downPos = { x: e.clientX, y: e.clientY };
        const wiki = e.target?.closest?.(".cm-lp-wikilink");
        const link = e.target?.closest?.(".cm-lp-link, .cm-lp-url");
        wasCursorInside = false;
        if (wiki || link) {
          const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
          if (pos != null && view.hasFocus) {
            const sel = view.state.selection.main;
            const el = wiki || link;
            const from = view.posAtDOM(el, 0);
            const to = from + (el.textContent?.length || 0);
            wasCursorInside = sel.from >= from - 2 && sel.to <= to + 2;
          }
        }
        return false;
      },
      click(e, view) {
        if (e.button !== 0 || e.altKey) return false;
        if (downPos && Math.hypot(e.clientX - downPos.x, e.clientY - downPos.y) > 4) {
          return false;
        }
        const cfg = view.state.facet(livePreviewConfigFacet);
        const mod = e.metaKey || e.ctrlKey;

        const wiki = e.target?.closest?.(".cm-lp-wikilink");
        if (wiki && (mod || !wasCursorInside)) {
          const target = wiki.getAttribute("data-wikilink");
          if (target && typeof cfg.onLinkClick === "function") {
            e.preventDefault();
            cfg.onLinkClick(target);
            return true;
          }
        }

        const link = e.target?.closest?.(".cm-lp-link, .cm-lp-url");
        if (link && (mod || !wasCursorInside)) {
          const href = link.getAttribute("data-href");
          if (href && isSafeUrl(href)) {
            e.preventDefault();
            if (/^(?:https?|mailto|tel|jasper|obsidian):/i.test(href)) {
              cfg.onExternalLinkClick?.(href);
            } else {
              // `[x](My%20Note.md)`, the form the app writes with wikilinks off.
              const target = decodeHref(href);
              if (isSafeUrl(target)) cfg.onLinkClick?.(target, { markdown: true });
            }
            return true;
          }
        }

        const tag = e.target?.closest?.(".cm-lp-tag");
        if (tag && !e.altKey) {
          const name = tag.getAttribute("data-tag");
          if (name && typeof cfg.onTagClick === "function") {
            e.preventDefault();
            cfg.onTagClick(name);
            return true;
          }
        }
        return false;
      },
    }),
  ];
}
