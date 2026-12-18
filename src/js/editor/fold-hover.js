// Fold gutter that shows its arrow only on the line under the pointer, or on
// a folded line, as Obsidian does. CM6 gutter elements are not children of
// their line, so a `.cm-line:hover` rule cannot reach them: the hovered line
// is tracked here and its gutter element gets a class through gutterLineClass.
import { StateField, StateEffect, RangeSet } from "@codemirror/state";
import { EditorView, ViewPlugin, GutterMarker, gutterLineClass } from "@codemirror/view";
import { foldGutter } from "@codemirror/language";

const setHoverLine = StateEffect.define();

class HoverLineMarker extends GutterMarker {
  constructor() {
    super();
    this.elementClass = "cm-hover-line";
  }
}
const hoverMarker = new HoverLineMarker();

// Start of the hovered line, or -1.
const hoverLineField = StateField.define({
  create: () => -1,
  update(pos, tr) {
    if (pos >= 0 && tr.docChanged) pos = tr.changes.mapPos(pos);
    for (const e of tr.effects) if (e.is(setHoverLine)) pos = e.value;
    return pos;
  },
  provide: (f) => gutterLineClass.compute([f], (state) => {
    const pos = state.field(f);
    if (pos < 0 || pos > state.doc.length) return RangeSet.empty;
    return RangeSet.of([hoverMarker.range(state.doc.lineAt(pos).from)]);
  }),
});

const hoverTracker = ViewPlugin.fromClass(class {
  constructor(view) {
    this.view = view;
    this.pos = -1;
    this.onMove = (e) => this.track(e.clientY);
    this.onLeave = () => this.set(-1);
    view.dom.addEventListener("mousemove", this.onMove);
    view.dom.addEventListener("mouseleave", this.onLeave);
  }
  track(clientY) {
    const v = this.view;
    const y = clientY - v.documentTop;
    this.set(y < 0 || y > v.contentHeight ? -1 : v.lineBlockAtHeight(y).from);
  }
  set(pos) {
    // Dispatch only when the line changes, not on every mousemove.
    if (pos === this.pos) return;
    this.pos = pos;
    this.view.dispatch({ effects: setHoverLine.of(pos) });
  }
  destroy() {
    this.view.dom.removeEventListener("mousemove", this.onMove);
    this.view.dom.removeEventListener("mouseleave", this.onLeave);
  }
});

// Same glyphs and titles as CM6's default markers (the app sets no phrases),
// plus a class for the folded state, which stays visible.
function markerDOM(open) {
  const span = document.createElement("span");
  span.className = open ? "cm-fold-marker" : "cm-fold-marker is-folded";
  span.title = open ? "Fold line" : "Unfold line";
  span.textContent = open ? "⌄" : "›";
  return span;
}

const foldHoverTheme = EditorView.theme({
  ".cm-foldGutter .cm-fold-marker": { opacity: "0", transition: "opacity 0.12s" },
  ".cm-foldGutter .cm-hover-line .cm-fold-marker, .cm-foldGutter .cm-fold-marker.is-folded": { opacity: "1" },
});

export function hoverFoldGutter() {
  return [hoverLineField, hoverTracker, foldGutter({ markerDOM }), foldHoverTheme];
}
