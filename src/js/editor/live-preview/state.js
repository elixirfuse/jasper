// Live Preview CM6 StateField, Facets, interaction tracking, and safety helpers.

import { Facet, StateEffect, StateField } from "@codemirror/state";
import { ViewPlugin } from "@codemirror/view";
import { parseLivePreviewFallback } from "./fallback-parser.js";

export const setRustLivePreviewEffect = StateEffect.define();
export const setFocusEffect = StateEffect.define();
// A plugin registered or removed a code-block processor: rebuild the block
// widgets (the set of rendered fence languages changed, the doc did not).
export const refreshPluginBlocksEffect = StateEffect.define();
// The mouse button went up: draw the markers the selection now reveals.
export const pointerReleasedEffect = StateEffect.define();

export const livePreviewConfigFacet = Facet.define({
  combine: (vals) => (vals.length ? vals[vals.length - 1] : {}),
});

export const editorFocusField = StateField.define({
  create() {
    return false;
  },
  update(value, tr) {
    for (const eff of tr.effects) {
      if (eff.is(setFocusEffect)) return !!eff.value;
    }
    return value;
  },
});

export const livePreviewDocField = StateField.define({
  create(state) {
    return {
      doc: parseLivePreviewFallback(state.doc.toString()),
      resolvedLinks: Object.create(null),
      resourcePrefix: null,
      version: 0,
    };
  },
  update(value, tr) {
    let next = value;
    if (tr.docChanged) {
      next = {
        doc: parseLivePreviewFallback(tr.newDoc.toString()),
        resolvedLinks: value.resolvedLinks,
        resourcePrefix: value.resourcePrefix,
        version: value.version + 1,
      };
    }
    for (const eff of tr.effects) {
      if (eff.is(setRustLivePreviewEffect) && eff.value && eff.value.version === next.version) {
        next = {
          doc: eff.value.doc || next.doc,
          resolvedLinks: eff.value.resolvedLinks || next.resolvedLinks,
          resourcePrefix: eff.value.resourcePrefix ?? next.resourcePrefix,
          version: next.version,
        };
      }
    }
    return next;
  },
});

export const interactionStatePlugin = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.mouseDown = false;
      this._onDown = () => { this.mouseDown = true; };
      this._onUp = () => {
        if (!this.mouseDown) return;
        this.mouseDown = false;
        // The selection moved while the button was down, when the inline
        // plugin keeps its decorations still, so nothing would redraw them.
        // After this event, so CM6 and the click handlers see the old layout;
        // not between the two presses of a double click.
        setTimeout(() => {
          if (this.destroyed || this.mouseDown) return;
          view.dispatch({ effects: pointerReleasedEffect.of(null) });
        }, 0);
      };
      view.dom.addEventListener("mousedown", this._onDown, true);
      window.addEventListener("mouseup", this._onUp, true);
      window.addEventListener("blur", this._onUp);
      this._view = view;
    }
    destroy() {
      this.destroyed = true;
      this._view.dom.removeEventListener("mousedown", this._onDown, true);
      window.removeEventListener("mouseup", this._onUp, true);
      window.removeEventListener("blur", this._onUp);
    }
  },
);

export function overlapsSelection(state, from, to, hasFocus) {
  if (!hasFocus) return false;
  for (const r of state.selection.ranges) {
    if (r.from <= to && r.to >= from) return true;
  }
  return false;
}

export function lineHasSelection(state, pos, hasFocus) {
  if (!hasFocus) return false;
  const line = state.doc.lineAt(Math.max(0, Math.min(pos, state.doc.length)));
  return overlapsSelection(state, line.from, line.to, hasFocus);
}

const SAFE_URL_RE = /^(?:https?|mailto|tel|jasper|obsidian|jasper-vault):/i;
export function isSafeUrl(url) {
  if (typeof url !== "string" || !url) return false;
  const stripped = url.replace(/[\u0000-\u0020]+/g, "");
  if (/^[a-z][a-z0-9+.-]*:/i.test(stripped)) return SAFE_URL_RE.test(stripped);
  return !stripped.startsWith("//");
}

/** Percent-decoded link target; as written when it holds a stray `%`. */
export function decodeHref(href) {
  try { return decodeURIComponent(href); } catch (_) { return href; }
}

export function sanitizeFragmentHtml(html) {
  if (typeof globalThis._sanitizeHtml === "function") return globalThis._sanitizeHtml(html);
  if (typeof globalThis.DOMPurify !== "undefined" && globalThis.DOMPurify?.sanitize) {
    // No data-* at all without the app's allowlist config: the delegated
    // [data-action] handler would turn a surviving one into an app command.
    return globalThis.DOMPurify.sanitize(html, { ALLOW_DATA_ATTR: false });
  }
  const div = document.createElement("div");
  div.textContent = String(html || "");
  return div.innerHTML;
}

export function buildVaultMediaUrl(target, resolvedLinks, resourcePrefix) {
  if (!target) return null;
  if (EXTERNAL_OR_ABS(target)) return isSafeUrl(target) ? target : null;
  const resolved = resolvedLinks && Object.prototype.hasOwnProperty.call(resolvedLinks, target)
    ? resolvedLinks[target]
    : null;
  const path = resolved || target;
  if (!resourcePrefix) return path;
  const encoded = path.split("/").map(encodeURIComponent).join("/");
  return resourcePrefix + encoded;
}

function EXTERNAL_OR_ABS(u) {
  return /^(?:https?:|jasper-vault:|\/)/i.test(u);
}
