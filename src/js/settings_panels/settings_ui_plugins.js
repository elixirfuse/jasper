/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_ui_plugins.js
   Core and community plugin settings panel initialization.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Plugin enable-state panel init (TODO.md §11) ───────────────────────────

// Read core plugin states from disk, sync checkboxes, and wire change
// handlers so toggling a plugin persists the full map immediately. The
// static HTML's checked defaults are the Rust shipped defaults (so a
// first-open panel looks correct before the async call resolves).
async function _initCorePluginsPanel() {
  if (!window.__TAURI__) return; // headless test env — leave static defaults
  let states;
  try {
    states = await api.getCorePlugins();
  } catch (err) {
    console.warn('[settings] getCorePlugins failed, using shipped defaults', err);
    return;
  }
  const toggles = document.querySelectorAll('#settings-content input[data-plugin-id]');
  for (const cb of toggles) {
    const id = cb.getAttribute('data-plugin-id');
    if (!id) continue;
    cb.checked = !!states[id];
    cb.addEventListener('change', () => {
      // Update the in-memory map and persist immediately (no debounce —
      // a toggle is an explicit user action, not a burst).
      states[id] = cb.checked;
      api.setCorePlugins(states).catch(err => {
        console.error('[settings] setCorePlugins failed', err);
      });
    });
  }
}

// Read community plugin enabled ids from disk, sync checkboxes, and wire
// change handlers so toggling a plugin persists the full enabled-ids list.
async function _initCommunityPluginsPanel() {
  const currentDesc = $('setting-community-current-desc');
  if (currentDesc) {
    currentDesc.textContent = I18n.t('settings.community_plugins.current_desc', { count: INSTALLED_PLUGIN_ENTRIES.length });
  }
  for (const entry of INSTALLED_PLUGIN_ENTRIES) {
    const verEl = document.getElementById(`setting-community-plugin-${entry.id}-ver`);
    if (verEl) {
      const verText = I18n.t('settings.community_plugins.version_label', { ver: entry.ver });
      const authorText = entry.author ? ' · ' + I18n.t('settings.community_plugins.by_author', { author: entry.author }) : '';
      verEl.textContent = verText + authorText;
    }
  }

  if (!window.__TAURI__) return; // headless test env — leave static defaults
  let enabledIds;
  try {
    enabledIds = await api.getCommunityPlugins();
  } catch (err) {
    console.warn('[settings] getCommunityPlugins failed, using static defaults', err);
    return;
  }
  const toggles = document.querySelectorAll('#settings-content input[data-plugin-id]');
  const enabledSet = new Set(enabledIds);
  for (const cb of toggles) {
    const id = cb.getAttribute('data-plugin-id');
    if (!id) continue;
    cb.checked = enabledSet.has(id);
    cb.addEventListener('change', () => {
      if (cb.checked) {
        enabledSet.add(id);
        // Consent gate: enabling a community plugin records per-device trust
        // (jasper.json, keyed by vault id) so its main.js is permitted to load
        // on the next vault open. Without this, the enable-state in the synced
        // .jasper/community-plugins.json is set but _bootPlugins skips it as
        // untrusted — the toggle would appear to do nothing until the user
        // also trusts it. Recording trust here makes enable == trust, matching
        // Obsidian's "turn on a plugin = trust it for this device" UX.
        if (state.activeVaultId) {
          api.trustPlugin(state.activeVaultId, id).catch(err => {
            console.error('[settings] trustPlugin failed for', id, err);
          });
        }
      } else {
        enabledSet.delete(id);
      }
      api.setCommunityPlugins(Array.from(enabledSet)).catch(err => {
        console.error('[settings] setCommunityPlugins failed', err);
      });
    });
  }

  // "Restricted mode" — disable every community plugin and reload so none load
  // on the next boot. Matches the reset-all-hotkeys button's immediate-action
  // pattern (no separate confirm modal; the button label is the affordance).
  // Clearing the enabled-ids list is the real gate: _bootPlugins only attempts
  // plugins present in community-plugins.json, so an empty list disables all
  // regardless of the per-device trust store.
  const restrictedBtn = $('setting-community-restricted-btn');
  if (restrictedBtn && !restrictedBtn.dataset.bound) {
    restrictedBtn.dataset.bound = '1';
    restrictedBtn.addEventListener('click', async () => {
      try {
        await api.setCommunityPlugins([]);
        window.location.reload();
      } catch (err) {
        console.error('[settings] restricted mode failed', err);
      }
    });
  }
}
