/* ═══════════════════════════════════════════════════════
   JASPER UI — postprocessors/callouts.js
   Reading-view callout chrome: the per-type icon and the fold chevron, as
   Obsidian draws them.

   render.rs emits `div.callout[data-callout]` with its fold state already as
   classes (`is-collapsible`, `is-collapsed`), so a folded callout is closed
   from first paint without this file. This adds only fixed, sanitized DOM:
   the icon is looked up in a constant map (the note-controlled type is a
   map key, never markup) and built by getIconElement (obsidian/ui.js), which
   runs the Lucide SVG through the DOMPurify SVG profile.

   The live-preview editor keeps its own type-to-icon map
   (src/js/editor/live-preview/); merge the two when both settle.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Obsidian's built-in callout types and aliases -> Lucide icon id.
const _CALLOUT_ICONS = new Map([
  ['note', 'pencil'],
  ['abstract', 'clipboard-list'], ['summary', 'clipboard-list'], ['tldr', 'clipboard-list'],
  ['info', 'info'],
  ['todo', 'circle-check'],
  ['tip', 'flame'], ['hint', 'flame'], ['important', 'flame'],
  ['success', 'check'], ['check', 'check'], ['done', 'check'],
  ['question', 'circle-help'], ['help', 'circle-help'], ['faq', 'circle-help'],
  ['warning', 'triangle-alert'], ['caution', 'triangle-alert'], ['attention', 'triangle-alert'],
  ['failure', 'x'], ['fail', 'x'], ['missing', 'x'],
  ['danger', 'zap'], ['error', 'zap'],
  ['bug', 'bug'],
  ['example', 'list'],
  ['quote', 'quote'], ['cite', 'quote'],
]);
const _CALLOUT_DEFAULT_ICON = 'pencil';

function _calloutIcon(type) {
  const id = _CALLOUT_ICONS.get(String(type || '').toLowerCase()) || _CALLOUT_DEFAULT_ICON;
  return typeof getIconElement === 'function' ? getIconElement(id) : null;
}

function _decorateCallouts(containerEl) {
  for (const title of containerEl.querySelectorAll('.callout[data-callout] > .callout-title')) {
    const callout = title.parentElement;
    if (!title.querySelector(':scope > .callout-icon')) {
      const icon = document.createElement('div');
      icon.className = 'callout-icon';
      const svg = _calloutIcon(callout.getAttribute('data-callout'));
      if (svg) icon.appendChild(svg);
      title.prepend(icon);
    }
    if (callout.classList.contains('is-collapsible') && !title.querySelector(':scope > .callout-fold')) {
      const fold = document.createElement('div');
      fold.className = 'callout-fold';
      fold.classList.toggle('is-collapsed', callout.classList.contains('is-collapsed'));
      const svg = typeof getIconElement === 'function' ? getIconElement('chevron-down') : null;
      if (svg) fold.appendChild(svg);
      title.appendChild(fold);
    }
  }
}

if (typeof registerPostProcessor === 'function') {
  registerPostProcessor({
    name: 'callouts',
    selector: '.callout[data-callout] > .callout-title',
    // Before plugin processors and the other built-ins: plain DOM, no load.
    sortOrder: 10,
    run: _decorateCallouts,
  });
}

// Fold toggle. Scoped to rendered views (reading view and page previews both
// carry .reading-view-body) and to callouts render.rs marked foldable. It
// toggles two classes and reads no attribute value: no data-* is ever turned
// into a command here.
document.addEventListener('click', e => {
  const title = e.target && e.target.closest
    && e.target.closest('.reading-view-body .callout.is-collapsible > .callout-title');
  if (!title || (e.target.closest('a') && title.contains(e.target.closest('a')))) return;
  const callout = title.parentElement;
  const collapsed = callout.classList.toggle('is-collapsed');
  title.querySelector(':scope > .callout-fold')?.classList.toggle('is-collapsed', collapsed);
});
