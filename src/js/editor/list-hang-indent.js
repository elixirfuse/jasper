// Hanging indent for wrapped list items: the second and later visual lines of
// "- a long item ..." start under the item text, not at the column edge, as in
// Obsidian (which sets the same text-indent / padding pair on its list lines).
//
// The prefix width (leading indentation, then a bullet widget, "12.", a
// checkbox, or raw markers on the line being edited) depends on the mode, the
// cursor, the font and the theme, so it is measured, not computed: a
// measure pass reads, for each list line in view, how far the item text sits
// from the line's start, and a line decoration sets
//   padding-inline-start: <natural padding + w>; text-indent: -w
// The first line does not move (the two cancel out); every wrapped line
// starts w further in. List lines come from the Markdown syntax tree, so a
// "- " inside a code block is left alone.

import { StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin } from "@codemirror/view";
import { syntaxTree } from "@codemirror/language";

// { visible: [[from, to]...], ranges: Range<Decoration>[] }: the measured
// decorations for the lines in view. Lines out of view keep their last value.
const setHang = StateEffect.define();

const hangField = StateField.define({
  create: () => Decoration.none,
  update(deco, tr) {
    deco = deco.map(tr.changes);
    for (const e of tr.effects) {
      if (!e.is(setHang)) continue;
      const { visible, ranges } = e.value;
      deco = deco.update({
        filter: (from) => !visible.some(([a, b]) => from >= a && from <= b),
        add: ranges,
        sort: true,
      });
    }
    return deco;
  },
  provide: (f) => EditorView.decorations.from(f),
});

// Task box after the list mark: "[ ] ", "[x] ".
const TASK_RE = /^[ \t]*(?:\[[^\]\n]\][ \t]+)?/;

// { lineFrom, textStart } for each list item line in view.
function listLines(view) {
  const out = [];
  const { doc } = view.state;
  const tree = syntaxTree(view.state);
  for (const { from, to } of view.visibleRanges) {
    tree.iterate({
      from, to,
      enter(node) {
        if (node.name !== "ListMark" || node.node.parent?.name !== "ListItem") return;
        const line = doc.lineAt(node.from);
        const m = TASK_RE.exec(doc.sliceString(node.to, line.to));
        const textStart = node.to + m[0].length;
        if (textStart < line.to) out.push({ lineFrom: line.from, textStart });
      },
    });
  }
  return out;
}

function lineElementAt(view, pos) {
  let node = view.domAtPos(pos).node;
  if (node.nodeType !== 1) node = node.parentNode;
  return node && node.closest ? node.closest(".cm-line") : null;
}

function hangDeco(natural, width) {
  return Decoration.line({
    attributes: { style: `padding-inline-start:${natural + width}px;text-indent:-${width}px` },
    hang: `${natural}:${width}`,
  });
}

const hangMeasure = ViewPlugin.fromClass(class {
  constructor(view) {
    this.dead = false;
    this.schedule(view);
  }
  update(u) {
    // Every update can move the prefix: an edit, a resize, the cursor
    // revealing raw markers, live-preview decorations arriving. Unchanged
    // results dispatch nothing, which ends the measure-dispatch cycle.
    this.schedule(u.view);
  }
  destroy() { this.dead = true; }
  schedule(view) {
    view.requestMeasure({
      key: this,
      read: (v) => this.read(v),
      write: (m, v) => this.write(m, v),
    });
  }
  read(view) {
    const current = view.state.field(hangField);
    const found = [];
    for (const { lineFrom, textStart } of listLines(view)) {
      const el = lineElementAt(view, lineFrom);
      const text = view.coordsAtPos(textStart, 1);
      if (!el || !text) continue;
      const rect = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      const lineH = parseFloat(cs.lineHeight) || view.defaultLineHeight;
      // The prefix itself wrapped (very narrow pane): leave the line alone.
      if (text.top - rect.top >= lineH) continue;
      let prev = 0;
      current.between(lineFrom, lineFrom, (from, _to, d) => {
        if (from === lineFrom && d.spec.hang) prev = parseFloat(d.spec.hang.split(":")[1]);
      });
      // Padding without this decoration's share: the theme's own value.
      const natural = parseFloat(cs.paddingInlineStart) - prev;
      const rtl = cs.direction === "rtl";
      const start = rtl
        ? rect.right - parseFloat(cs.paddingInlineStart) - parseFloat(cs.textIndent)
        : rect.left + parseFloat(cs.paddingInlineStart) + parseFloat(cs.textIndent);
      const width = Math.round((rtl ? start - text.left : text.left - start) * 2) / 2;
      if (width >= 0.5) found.push({ lineFrom, natural: Math.round(natural * 2) / 2, width });
    }
    return { found, visible: view.visibleRanges.map((r) => [r.from, r.to]) };
  }
  write({ found, visible }, view) {
    const current = view.state.field(hangField);
    const have = [];
    for (const [a, b] of visible) {
      current.between(a, b, (from, _to, d) => { if (d.spec.hang) have.push(from + "@" + d.spec.hang); });
    }
    const want = found.map((f) => f.lineFrom + "@" + f.natural + ":" + f.width);
    if (have.join() === want.join()) return;
    const ranges = found.map((f) => hangDeco(f.natural, f.width).range(f.lineFrom));
    // No dispatch inside a measure pass: CM is mid-update until it returns.
    queueMicrotask(() => {
      if (!this.dead) view.dispatch({ effects: setHang.of({ visible, ranges }) });
    });
  }
});

export const listHangIndent = [hangField, hangMeasure];
