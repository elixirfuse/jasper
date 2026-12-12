// Jasper editor — CodeMirror 6 slash-command suggest extension.
//
// Provides high-priority keymap interception, user-edit-gated update hooks,
// blur dismissal, and scroll tracking so the classic-script slash command
// controller (slash_commands.js) can stay decoupled from CM6 internals.

import { Prec } from "@codemirror/state";
import { EditorView, ViewPlugin, keymap } from "@codemirror/view";
import { syntaxTree } from "@codemirror/language";

const _CODE_NODE = /^(InlineCode|FencedCode|CodeBlock|CodeText|CodeMark)$/;

function _isInCode(state, pos) {
  for (let n = syntaxTree(state).resolveInner(pos, -1); n; n = n.parent) {
    if (_CODE_NODE.test(n.name)) return true;
  }
  return false;
}

/**
 * Create CM6 extensions that drive an external slash-command popover.
 *
 * @param {object|null} hooks
 * @returns {import("@codemirror/state").Extension}
 */
export function slashSuggestExtension(hooks) {
  if (!hooks) return [];

  const isActive = (view) =>
    Boolean(!view.composing && hooks.isOpen && hooks.isOpen(view));

  const keyHandler = (name) => (view) => {
    if (!isActive(view)) return false;
    return Boolean(hooks.onKey && hooks.onKey(name, view));
  };

  return [
    Prec.highest(
      keymap.of([
        { key: "ArrowUp", run: keyHandler("ArrowUp") },
        { key: "ArrowDown", run: keyHandler("ArrowDown") },
        { key: "PageUp", run: keyHandler("PageUp") },
        { key: "PageDown", run: keyHandler("PageDown") },
        { key: "Home", run: keyHandler("Home") },
        { key: "End", run: keyHandler("End") },
        { key: "Ctrl-n", run: keyHandler("Ctrl-n") },
        { key: "Ctrl-p", run: keyHandler("Ctrl-p") },
        { key: "Enter", run: keyHandler("Enter") },
        { key: "Tab", run: keyHandler("Tab") },
        { key: "Escape", run: keyHandler("Escape") },
      ]),
    ),
    EditorView.updateListener.of((update) => {
      if (!update.docChanged && !update.selectionSet && !update.focusChanged) {
        return;
      }
      const userEdit =
        update.docChanged &&
        update.transactions.some(
          (tr) => tr.isUserEvent("input") || tr.isUserEvent("delete"),
        );
      const sel = update.state.selection.main;
      const inCode = sel.empty ? _isInCode(update.state, sel.head) : false;
      if (typeof hooks.onUpdate === "function") {
        hooks.onUpdate(update.view, {
          docChanged: update.docChanged,
          selectionSet: update.selectionSet,
          focusChanged: update.focusChanged,
          userEdit,
          inCode,
        });
      }
    }),
    EditorView.domEventHandlers({
      blur(_event, view) {
        if (typeof hooks.onBlur === "function") hooks.onBlur(view);
        return false;
      },
    }),
    ViewPlugin.fromClass(
      class {
        constructor(view) {
          this.view = view;
          this._onScroll = () => {
            if (typeof hooks.onScroll === "function") hooks.onScroll(view);
          };
          view.scrollDOM.addEventListener("scroll", this._onScroll, {
            passive: true,
          });
        }
        destroy() {
          this.view.scrollDOM.removeEventListener("scroll", this._onScroll);
          if (typeof hooks.onDestroy === "function") {
            hooks.onDestroy(this.view);
          }
        }
      },
    ),
  ];
}
