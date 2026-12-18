// Exports Jasper's live CodeMirror 6 + Lezer instances and Obsidian's CM6
// StateFields so community plugins share the exact same CM6 classes/facets.

import * as cmViewNs from "@codemirror/view";
import * as cmStateNs from "@codemirror/state";
import * as cmLanguageNs from "@codemirror/language";
import * as cmCommandsNs from "@codemirror/commands";
import * as cmAutocompleteNs from "@codemirror/autocomplete";
import * as cmSearchNs from "@codemirror/search";
import * as cmLintNs from "@codemirror/lint";
import * as lezerCommonNs from "@lezer/common";
import * as lezerLrNs from "@lezer/lr";
import * as lezerHighlightNs from "@lezer/highlight";

const cmView = { ...cmViewNs };
if (!cmView.PluginField) {
  const noop = { from: () => {} };
  cmView.PluginField = {
    define: noop,
    decorations: noop,
    atomicRanges: noop,
    scrollMargins: noop,
  };
}

export const setEditorMetaEffect = cmStateNs.StateEffect.define();

export const editorInfoField = cmStateNs.StateField.define({
  // Never null, as in Obsidian: plugins read `.file` off it unguarded.
  create: () => ({ file: null }),
  update(val, tr) {
    for (const e of tr.effects) {
      if (e.is(setEditorMetaEffect) && e.value && "info" in e.value) {
        return e.value.info;
      }
    }
    return val;
  },
});

export const editorViewField = cmStateNs.StateField.define({
  create: () => null,
  update(val, tr) {
    for (const e of tr.effects) {
      if (e.is(setEditorMetaEffect) && e.value && "info" in e.value) {
        return e.value.info;
      }
    }
    return val;
  },
});

export const editorEditorField = cmStateNs.StateField.define({
  create: () => null,
  update(val, tr) {
    for (const e of tr.effects) {
      if (e.is(setEditorMetaEffect) && e.value && "editor" in e.value) {
        return e.value.editor;
      }
    }
    return val;
  },
});

export const editorLivePreviewField = cmStateNs.StateField.define({
  create: () => false,
  update(val, tr) {
    for (const e of tr.effects) {
      if (e.is(setEditorMetaEffect) && e.value && "livePreview" in e.value) {
        return !!e.value.livePreview;
      }
    }
    return val;
  },
});

// Obsidian's '@codemirror/language' exports `tokenClassNodeProp`: the CSS
// token classes its HyperMD grammar puts on each node. Plugins find markdown
// constructs with it, e.g. Dataview's Live Preview inline queries look for a
// node whose classes include "inline-code" (and not "formatting") and replace
// node.from - 1 .. node.to + 1. `obsidianTokenNodes` (below) gives Jasper's
// Lezer grammar that node; without it `= this.status` stayed inline code.
export const tokenClassNodeProp = new lezerCommonNs.NodeProp();

// MarkdownConfig for the markdown() extension list. Lezer's InlineCode spans
// the backticks and has only CodeMark children, so the code CONTENT gets its
// own InlineCodeText node, tagged "inline-code" like Obsidian's content
// token. The parse is @lezer/markdown 1.x InlineCode plus that one child.
// A distinct name (not CodeText) keeps fenced-code content untagged: a fence
// starting with "=" is not an inline query.
export const obsidianTokenNodes = {
  defineNodes: [{ name: "InlineCodeText" }],
  parseInline: [{
    name: "InlineCode",
    parse(cx, next, start) {
      if (next != 96 /* '`' */ || (start && cx.char(start - 1) == 96)) return -1;
      let pos = start + 1;
      while (pos < cx.end && cx.char(pos) == 96) pos++;
      const size = pos - start;
      let curSize = 0;
      for (; pos < cx.end; pos++) {
        if (cx.char(pos) == 96) {
          curSize++;
          if (curSize == size && cx.char(pos + 1) != 96) {
            const textFrom = start + size;
            const textTo = pos + 1 - size;
            const children = [cx.elt("CodeMark", start, textFrom)];
            if (textTo > textFrom) children.push(cx.elt("InlineCodeText", textFrom, textTo));
            children.push(cx.elt("CodeMark", textTo, pos + 1));
            return cx.append(cx.elt("InlineCode", start, pos + 1, children));
          }
        } else {
          curSize = 0;
        }
      }
      return -1;
    },
  }],
  props: [tokenClassNodeProp.add({ InlineCodeText: "inline-code" })],
};

const cmLanguage = {
  tokenClassNodeProp,
  ...cmLanguageNs,
};

export const modules = {
  "@codemirror/view": cmView,
  "@codemirror/state": cmStateNs,
  "@codemirror/text": cmStateNs,
  "@codemirror/language": cmLanguage,
  "@codemirror/commands": cmCommandsNs,
  "@codemirror/autocomplete": cmAutocompleteNs,
  "@codemirror/search": cmSearchNs,
  "@codemirror/lint": cmLintNs,
  "@lezer/common": lezerCommonNs,
  "@lezer/lr": lezerLrNs,
  "@lezer/highlight": lezerHighlightNs,
};

export const deprecatedAliases = {
  "@codemirror/closebrackets": cmAutocompleteNs,
  "@codemirror/comment": cmCommandsNs,
  "@codemirror/fold": cmLanguageNs,
  "@codemirror/gutter": cmView,
  "@codemirror/highlight": cmLanguageNs,
  "@codemirror/history": cmCommandsNs,
  "@codemirror/matchbrackets": cmLanguageNs,
  "@codemirror/panel": cmView,
  "@codemirror/rangeset": cmStateNs,
  "@codemirror/rectangular-selection": cmView,
  "@codemirror/stream-parser": cmLanguageNs,
  "@codemirror/tooltip": cmView,
};
