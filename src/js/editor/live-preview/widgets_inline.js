// Inline & small CM6 WidgetTypes for Live Preview.

import { WidgetType } from "@codemirror/view";
import { HIGHLIGHT_COLORS } from "../highlight-complete.js";
import { livePreviewDocField } from "./state.js";

const COLOR_TO_EMOJI = Object.fromEntries(HIGHLIGHT_COLORS.map((c) => [c.key, c.emoji]));

export class CheckboxWidget extends WidgetType {
  constructor(ch, checkFrom, checkTo) {
    super();
    this.ch = ch;
    this.checkFrom = checkFrom;
    this.checkTo = checkTo;
  }
  eq(other) {
    return other instanceof CheckboxWidget && other.ch === this.ch && other.checkFrom === this.checkFrom;
  }
  updateDOM(dom) {
    const input = dom.querySelector("input.task-list-item-checkbox");
    if (!input) return false;
    input.setAttribute("data-task", this.ch);
    input.checked = this.ch !== " ";
    return true;
  }
  toDOM(view) {
    const label = document.createElement("label");
    label.className = "task-list-label";
    const input = document.createElement("input");
    input.type = "checkbox";
    input.className = "task-list-item-checkbox";
    input.setAttribute("data-task", this.ch);
    input.checked = this.ch !== " ";
    label.appendChild(input);
    label.addEventListener("mousedown", (e) => e.preventDefault());
    input.addEventListener("change", () => {
      const pos = view.posAtDOM(label);
      const line = view.state.doc.lineAt(pos);
      const m = line.text.match(/\[.\]/);
      if (!m) return;
      const idx = line.from + m.index + 1;
      const cur = view.state.doc.sliceString(idx, idx + 1);
      const next = cur === " " ? "x" : " ";
      view.dispatch({ changes: { from: idx, to: idx + 1, insert: next } });
    });
    return label;
  }
  ignoreEvent() {
    return false;
  }
}

export class BulletWidget extends WidgetType {
  eq(other) {
    return other instanceof BulletWidget;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-lp-bullet";
    span.setAttribute("aria-hidden", "true");
    return span;
  }
}

export class QuoteBorderWidget extends WidgetType {
  constructor(depth) {
    super();
    this.depth = depth || 1;
  }
  eq(other) {
    return other instanceof QuoteBorderWidget && other.depth === this.depth;
  }
  toDOM() {
    const wrap = document.createElement("span");
    wrap.className = "cm-lp-quote-markers";
    wrap.setAttribute("aria-hidden", "true");
    for (let i = 0; i < this.depth; i++) {
      const bar = document.createElement("span");
      bar.className = "cm-blockquote-border";
      wrap.appendChild(bar);
    }
    return wrap;
  }
}

export class ExternalLinkIconWidget extends WidgetType {
  eq(other) {
    return other instanceof ExternalLinkIconWidget;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-lp-ext-icon";
    span.setAttribute("aria-hidden", "true");
    span.innerHTML = `<svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/></svg>`;
    return span;
  }
}

export class HighlightColorSwatchWidget extends WidgetType {
  constructor(color, emojiFrom, emojiTo) {
    super();
    this.color = color;
    this.emojiFrom = emojiFrom;
    this.emojiTo = emojiTo;
  }
  eq(other) {
    return other instanceof HighlightColorSwatchWidget && other.color === this.color && other.emojiFrom === this.emojiFrom;
  }
  toDOM(view) {
    const span = document.createElement("span");
    span.className = "cm-highlight-color-widget";
    span.setAttribute("data-highlight", this.color);
    span.title = this.color;
    span.addEventListener("mousedown", (e) => e.preventDefault());
    span.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const order = HIGHLIGHT_COLORS.map((c) => c.key);
      const nextKey = order[(order.indexOf(this.color) + 1) % order.length];
      const nextEmoji = COLOR_TO_EMOJI[nextKey];
      if (!nextEmoji) return;
      view.dispatch({
        changes: { from: this.emojiFrom, to: this.emojiTo, insert: nextEmoji + " " },
      });
    });
    return span;
  }
  ignoreEvent() {
    return false;
  }
}

export class CodeBlockFlairWidget extends WidgetType {
  constructor(lang, code) {
    super();
    this.lang = lang || "";
    this.code = code || "";
  }
  eq(other) {
    return other instanceof CodeBlockFlairWidget && other.lang === this.lang && other.code === this.code;
  }
  toDOM() {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "code-block-flair";
    btn.setAttribute("aria-label", "Copy code");
    if (this.lang) {
      btn.textContent = codeLanguageLabel(this.lang);
      btn.classList.add("has-lang");
    } else {
      btn.innerHTML = `<svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>`;
    }
    btn.addEventListener("mousedown", (e) => e.preventDefault());
    btn.addEventListener("click", async (e) => {
      e.preventDefault();
      e.stopPropagation();
      try {
        await navigator.clipboard?.writeText(this.code);
      } catch (_) {}
      btn.classList.add("is-copied");
      setTimeout(() => btn.classList.remove("is-copied"), 1200);
    });
    return btn;
  }
  ignoreEvent() {
    return false;
  }
}

// Display names Obsidian shows for a fence's language id. Proper nouns, not
// translated. Unknown ids are shown as written.
const CODE_LANGUAGE_NAMES = {
  js: "JavaScript", javascript: "JavaScript", jsx: "JSX", mjs: "JavaScript", cjs: "JavaScript",
  ts: "TypeScript", typescript: "TypeScript", tsx: "TSX",
  py: "Python", python: "Python", rb: "Ruby", ruby: "Ruby",
  rs: "Rust", rust: "Rust", go: "Go", golang: "Go",
  c: "C", h: "C", cpp: "C++", "c++": "C++", cc: "C++", hpp: "C++", cs: "C#", csharp: "C#",
  java: "Java", kt: "Kotlin", kotlin: "Kotlin", swift: "Swift", scala: "Scala",
  php: "PHP", pl: "Perl", perl: "Perl", lua: "Lua", r: "R", dart: "Dart",
  sh: "Shell", shell: "Shell", bash: "Bash", zsh: "Zsh", fish: "Fish",
  ps1: "PowerShell", powershell: "PowerShell", bat: "Batch", cmd: "Batch",
  html: "HTML", xml: "XML", svg: "SVG", css: "CSS", scss: "SCSS", sass: "Sass", less: "Less",
  json: "JSON", jsonc: "JSON", yaml: "YAML", yml: "YAML", toml: "TOML", ini: "INI",
  md: "Markdown", markdown: "Markdown", sql: "SQL", graphql: "GraphQL", gql: "GraphQL",
  diff: "Diff", dockerfile: "Dockerfile", docker: "Dockerfile", makefile: "Makefile",
  tex: "TeX", latex: "LaTeX", haskell: "Haskell", hs: "Haskell", elixir: "Elixir", ex: "Elixir",
  erlang: "Erlang", clojure: "Clojure", clj: "Clojure", ocaml: "OCaml", fsharp: "F#",
  zig: "Zig", nim: "Nim", vue: "Vue", svelte: "Svelte", txt: "Text", text: "Text", plaintext: "Text",
};

export function codeLanguageLabel(lang) {
  const key = String(lang || "").trim().toLowerCase();
  return Object.prototype.hasOwnProperty.call(CODE_LANGUAGE_NAMES, key) ? CODE_LANGUAGE_NAMES[key] : String(lang);
}

export class MathWidget extends WidgetType {
  constructor(tex, isBlock, from, to) {
    super();
    this.tex = tex;
    this.isBlock = isBlock;
    this.from = from;
    this.to = to;
  }
  eq(other) {
    return other instanceof MathWidget && other.tex === this.tex && other.isBlock === this.isBlock;
  }
  toDOM(view) {
    const el = document.createElement(this.isBlock ? "div" : "span");
    el.className = this.isBlock
      ? "cm-lp-math-block cm-embed-block math math-display"
      : "cm-lp-math-inline math math-inline";
    el.textContent = this.isBlock ? `\\[${this.tex}\\]` : `\\(${this.tex}\\)`;
    el.addEventListener("click", (e) => {
      if (e.target.closest(".cm-lp-edit-btn")) return;
      focusWidgetSource(view, el, this.from);
    });
    if (this.isBlock) {
      el.appendChild(makeEditButton(view, this.from));
    }
    renderMathAsync(el);
    return el;
  }
  ignoreEvent() {
    return false;
  }
  get estimatedHeight() {
    return this.isBlock ? 56 : 20;
  }
}

async function renderMathAsync(el) {
  try {
    if (typeof globalThis._ensureMathJaxLoaded === "function") {
      await globalThis._ensureMathJaxLoaded();
    }
    if (!el.isConnected) return;
    if (globalThis.MathJax?.typesetPromise) {
      await globalThis.MathJax.typesetPromise([el]);
      // Every edit of the block makes a new widget; MathJax would keep them all.
      globalThis.MathJax.typesetClear?.([el]);
      if (typeof globalThis._neutralizeMathJaxOutput === "function") {
        globalThis._neutralizeMathJaxOutput(el);
      }
    }
  } catch (_) {}
}

/**
 * Put the caret at the source of the widget drawn as `dom`. The position is
 * looked up now: a widget whose eq() leaves out its position keeps its DOM, and
 * the `fallback` it was built with, while the text above it changes.
 */
export function focusWidgetSource(view, dom, fallback) {
  let pos = fallback;
  try { pos = view.posAtDOM(dom); } catch (_) { /* no longer drawn */ }
  // An open math block shows its preview below the source: go to the start.
  const blocks = view.state.field(livePreviewDocField, false)?.doc.blocks || [];
  if (!blocks.some((b) => b.from === pos)) {
    const above = blocks.find((b) => b.kind === "math_block" && b.to === pos);
    if (above) pos = above.from;
  }
  view.dispatch({ selection: { anchor: Math.max(0, Math.min(pos, view.state.doc.length)) } });
  view.focus();
}

// The button must be a direct child of its widget's root element.
export function makeEditButton(view, focusPos) {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "cm-lp-edit-btn";
  btn.setAttribute("aria-label", "Edit block");
  btn.innerHTML = `<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>`;
  btn.addEventListener("mousedown", (e) => e.preventDefault());
  btn.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    focusWidgetSource(view, btn.parentElement || btn, focusPos);
  });
  return btn;
}
