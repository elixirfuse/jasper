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

const tokenClassNodeProp = new lezerCommonNs.NodeProp();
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
