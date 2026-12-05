// Jasper editor — `==` color-highlight autocomplete (Obsidian 1.14 parity).
//
// Typing a highlight opener `==` offers the six Obsidian highlight colors;
// accepting one inserts its emoji (`==🔴 `), which the reading-view renderer
// (src-tauri/src/parse/inline.rs) turns into <mark class="hl-red">. Uses
// @codemirror/autocomplete, which the bundle already ships (lang-html/css
// pull it in); no new dependency. Bundled into cm-editor.bundle.js.

import { autocompletion } from "@codemirror/autocomplete";
import { syntaxTree } from "@codemirror/language";
import { EditorView } from "@codemirror/view";

// Order and names match inline.rs HL_COLORS.
export const HIGHLIGHT_COLORS = [
  { emoji: "\u{1F534}", key: "red" },
  { emoji: "\u{1F7E0}", key: "orange" },
  { emoji: "\u{1F7E1}", key: "yellow" },
  { emoji: "\u{1F7E2}", key: "green" },
  { emoji: "\u{1F535}", key: "blue" },
  { emoji: "\u{1F7E3}", key: "purple" },
];

// I18n is a classic-script `const` (core/l10n.js): a global lexical binding,
// NOT a window property, so reference it bare. Resolved per call because a
// headless fixture may load the bundle without l10n.js.
function _colorName(key) {
  /* global I18n */
  if (typeof I18n === "undefined" || typeof I18n.t !== "function") return key;
  return I18n.t("editor.highlight_color." + key);
}

// Lezer markdown node names for code (inline and fenced).
const _CODE_NODE = /^(InlineCode|FencedCode|CodeBlock|CodeText|CodeMark)$/;

/** Completion source: fires only when `==` just typed is a highlight opener. */
export function highlightColorSource(context) {
  if (!context.matchBefore(/==$/)) return null;
  const line = context.state.doc.lineAt(context.pos);
  const before = line.text.slice(0, context.pos - line.from);
  // `===` is not a highlight delimiter.
  if (/===$/.test(before)) return null;
  // An odd number of earlier `==` on the line means this one closes a mark.
  const prior = (before.slice(0, -2).match(/(?<!=)==(?!=)/g) || []).length;
  if (prior % 2 === 1) return null;
  for (let n = syntaxTree(context.state).resolveInner(context.pos, -1); n; n = n.parent) {
    if (_CODE_NODE.test(n.name)) return null;
  }
  return {
    from: context.pos,
    filter: false,
    options: HIGHLIGHT_COLORS.map((c, i) => ({
      label: c.emoji,
      detail: _colorName(c.key),
      apply: c.emoji + " ",
      type: "text",
      boost: -i, // keep the fixed red→purple order
    })),
  };
}

const _tooltipTheme = EditorView.theme({
  ".cm-tooltip.cm-tooltip-autocomplete": {
    background: "var(--popover, var(--modal-bg))",
    color: "var(--popover-foreground, var(--text))",
    border: "1px solid var(--border)",
    borderRadius: "var(--radius-sm, 4px)",
    boxShadow: "var(--shadow-md)",
  },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
    background: "var(--active-bg)",
    color: "var(--text)",
  },
  ".cm-completionDetail": { color: "var(--text-muted)", fontStyle: "normal", marginLeft: "0.6em" },
});

/** Editor extension: `override` keeps language-data sources (HTML tags in
 *  markdown) off, so this is the only completion the editor offers. */
export function highlightCompletion() {
  return [autocompletion({ override: [highlightColorSource], icons: false }), _tooltipTheme];
}
