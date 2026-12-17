// In-note find (Cmd/Ctrl+F) for the CM6 editor, accent/transliteration
// insensitive like vault search (`cafe` finds `Café`, `strasse` finds `Straße`).
//
// CM6's SearchQuery has no folding hook, so this panel keeps the user's raw
// text itself and hands CM6 a REGEX query built by the global
// foldSearchPattern() (src/js/core/text_fold.js, the one folding helper).
// The regex runs on the original document, so every match / highlight range
// is an original offset with no mapping step. "Match case" turns folding off
// (exact, case-sensitive literal search). The stock panel can't be reused: it
// would display the generated regex and tick its own "regexp" box.

import { EditorView, keymap, runScopeHandlers } from "@codemirror/view";
import {
  search, SearchQuery, setSearchQuery, getSearchQuery,
  findNext, findPrevious, openSearchPanel, closeSearchPanel, SearchCursor, RegExpCursor,
} from "@codemirror/search";

const MAX_COUNT = 1000; // stop counting matches here ("1000+")

function t(key, fallback) {
  const i18n = globalThis.I18n;
  const v = i18n && typeof i18n.t === "function" ? i18n.t(key) : null;
  return v && v !== key ? v : fallback;
}

// Build the CM6 query for raw user text. Queries we create are remembered so
// the panel can tell them apart from ones CM6 seeds (selection on open).
const ownQueries = new WeakSet();
function buildQuery(raw, matchCase) {
  const fold = globalThis.foldSearchPattern;
  let q;
  if (!raw || matchCase || typeof fold !== "function") {
    q = new SearchQuery({ search: raw, caseSensitive: !!matchCase, literal: true });
  } else {
    q = new SearchQuery({ search: fold(raw), regexp: true, caseSensitive: false });
  }
  ownQueries.add(q);
  return q;
}

function countMatches(state, q) {
  if (!q.valid || !q.search) return 0;
  const cursor = q.regexp
    ? new RegExpCursor(state.doc, q.search, { ignoreCase: !q.caseSensitive })
    : new SearchCursor(state.doc, q.search, 0, state.doc.length,
        q.caseSensitive ? undefined : (s) => s.toLowerCase());
  let n = 0;
  while (n < MAX_COUNT && !cursor.next().done) n++;
  return n;
}

function el(tag, attrs, text) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) e.setAttribute(k, v);
  if (text) e.textContent = text;
  return e;
}

function createFindPanel(view) {
  let matchCase = false;
  const dom = el("div", { class: "jasper-find-panel" });
  const input = el("input", {
    type: "text", "main-field": "true",
    placeholder: t("find.placeholder", "Find in note"),
    "aria-label": t("find.placeholder", "Find in note"),
  });
  const count = el("span", { class: "jasper-find-count", "aria-live": "polite" });
  const caseBtn = el("button", {
    type: "button", "aria-pressed": "false", title: t("find.match_case", "Match case"),
    "aria-label": t("find.match_case", "Match case"),
  }, "Aa");
  const prev = el("button", { type: "button", title: t("find.previous", "Previous match"), "aria-label": t("find.previous", "Previous match") }, "↑");
  const next = el("button", { type: "button", title: t("find.next", "Next match"), "aria-label": t("find.next", "Next match") }, "↓");
  const close = el("button", { type: "button", title: t("find.close", "Close"), "aria-label": t("find.close", "Close") }, "×");
  dom.append(input, count, caseBtn, prev, next, close);

  const refreshCount = () => {
    const n = input.value ? countMatches(view.state, getSearchQuery(view.state)) : 0;
    count.textContent = input.value ? (n >= MAX_COUNT ? `${MAX_COUNT}+` : String(n)) : "";
  };
  const commit = () => {
    view.dispatch({ effects: setSearchQuery.of(buildQuery(input.value, matchCase)) });
  };
  // A query CM6 seeded (selection text on Mod-f) is shown raw, then
  // replaced with the folded one. Deferred: no dispatch inside update().
  const adopt = (q) => {
    input.value = q.search;
    queueMicrotask(commit);
  };

  input.addEventListener("input", commit);
  input.addEventListener("keydown", (e) => {
    // Panel-scoped bindings (Mod-g, F3, Escape) from the keymap below.
    if (runScopeHandlers(view, e, "search-panel")) {
      e.preventDefault();
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      (e.shiftKey ? findPrevious : findNext)(view);
    } else if (e.key === "Escape") {
      e.preventDefault();
      closeSearchPanel(view);
    }
  });
  caseBtn.addEventListener("click", () => {
    matchCase = !matchCase;
    caseBtn.setAttribute("aria-pressed", String(matchCase));
    commit();
  });
  prev.addEventListener("click", () => findPrevious(view));
  next.addEventListener("click", () => findNext(view));
  close.addEventListener("click", () => closeSearchPanel(view));

  return {
    dom,
    top: true,
    mount() {
      const q = getSearchQuery(view.state);
      if (!ownQueries.has(q) && q.search) adopt(q);
      input.focus();
      input.select();
    },
    update(update) {
      for (const tr of update.transactions) {
        for (const e of tr.effects) {
          if (e.is(setSearchQuery) && !ownQueries.has(e.value) && e.value.search) adopt(e.value);
        }
      }
      if (update.docChanged || update.transactions.some((tr) => tr.effects.some((e) => e.is(setSearchQuery)))) {
        refreshCount();
      }
    },
  };
}

// Built once: a theme made per editor is a new style module the document
// keeps for the session (see gutterTheme in cm-editor.js).
const findTheme = EditorView.theme({
  ".cm-searchMatch": { backgroundColor: "var(--accent-soft, rgba(192,74,39,0.25))" },
  ".cm-searchMatch-selected": { backgroundColor: "var(--bg-selection, rgba(192,74,39,0.45))" },
});

// Extension: search state + highlight + our panel + the find keys. Only the
// find bindings are taken from CM6's searchKeymap (not Mod-d / Mod-Alt-g),
// so no app hotkey is shadowed.
export function findExtension() {
  return [
    search({ top: true, createPanel: createFindPanel }),
    keymap.of([
      { key: "Mod-f", run: openSearchPanel, scope: "editor search-panel" },
      { key: "F3", run: findNext, shift: findPrevious, scope: "editor search-panel", preventDefault: true },
      { key: "Mod-g", run: findNext, shift: findPrevious, scope: "editor search-panel", preventDefault: true },
      { key: "Escape", run: closeSearchPanel, scope: "editor search-panel" },
    ]),
    findTheme,
  ];
}

export { buildQuery, countMatches };
