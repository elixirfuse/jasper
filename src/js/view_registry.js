/* ═══════════════════════════════════════════════════════
   JASPER UI — view_registry.js
   Dynamic View Type Registry (EH-0003).

   views.js's renderEditorForActiveTab()/renderTabs() used to dispatch on
   tab.type via a hardcoded if/else chain (markdown/empty/graph/canvas) plus a
   TAB_ICONS object lookup. This module replaces both branch points with a
   table: registerView(type, def) stores a definition once at load time, and
   views.js looks it up per tab instead of branching. No new view types are
   introduced here — this file only defines the registry mechanism. views.js
   registers the existing markdown/empty/graph/canvas behaviors through it.

   Minimal View definition shape (all fields optional except none are
   strictly required — a registration with no fields is a no-op view):
     {
       mount(leafId, tab):   called when this tab becomes the active tab in
                             `leafId`'s pane. Owns showing/hiding the leaf's
                             DOM regions and mounting whatever the view needs
                             (CM6 editor, canvas, graph animation, ...).
       unmount(leafId):      called when leaving this view type for another
                             (or when the leaf is torn down). Owns any
                             teardown mount() would otherwise leak (rAF loops,
                             listeners, editor handles).
       icon:                 HTML string rendered into the tab strip before
                             the tab title. renderTabs() falls back to the
                             'md' entry's icon when a tab's icon key has no
                             registered view (unregistered/typo).
     }
   Must load before views.js per index.html's load-bearing script-order
   comment block: views.js calls registerView()/getView() at module init and
   at render time.
   ═══════════════════════════════════════════════════════ */

'use strict';

// type (string) -> View definition. Keyed on tab.type ('graph'/'canvas'/'md'/
// 'empty'/...), not tab.icon — icon lookups fall back to the 'md' entry, but
// mount/unmount dispatch has no such fallback (an unregistered tab.type is a
// programming error, not a runtime state to paper over).
const viewRegistry = new Map();

// Registers (or overwrites) the View definition for `type`. Overwriting is
// intentional, not guarded against: it lets a future plugin system replace a
// built-in view's behavior by re-registering the same type key.
function registerView(type, def) {
  if (!def || typeof def.mount !== 'function') {
    // Not fatal (icon-only registrations are legal), but a def with no mount()
    // makes its tabs render nothing — surface it instead of failing silently.
    console.warn(`[view_registry] registerView('${type}') has no mount(); tab will render nothing`);
  }
  viewRegistry.set(type, def || {});
}

// Looks up the View definition for `type`, or null if nothing is registered.
// Callers must handle null themselves (e.g. treat it as the default markdown
// behavior) rather than this function guessing a fallback.
function getView(type) {
  return viewRegistry.get(type) || null;
}
