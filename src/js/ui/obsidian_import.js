/* ═══════════════════════════════════════════════════════
   JASPER UI — ui/obsidian_import.js
   Settings > General: copy a vault's `.obsidian/` settings into `.jasper/`.
   The backend only reads `.obsidian/` and never enables plugins or themes.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Lists what would change and what is left behind, so the OK is informed.
function _obsidianImportSummary(report) {
  const count = o => Object.keys(o || {}).length;
  const lines = [I18n.t('settings.general.obsidian_confirm', {
    config: count(report.config), hotkeys: count(report.hotkeys),
    plugins: count(report.core_plugins), types: count(report.types),
  })];
  const skipped = report.skipped || [];
  if (skipped.length) {
    lines.push('', I18n.t('settings.general.obsidian_skipped'), ...skipped.slice(0, 8).map(s => `- ${s}`));
    if (skipped.length > 8) lines.push(`- +${skipped.length - 8}`);
  }
  return lines.join('\n');
}

async function importObsidianSettings() {
  const invoke = (cmd) => window.__TAURI__.core.invoke(cmd);
  try {
    if (!(await invoke('detect_obsidian_vault'))) {
      showToast(I18n.t('settings.general.obsidian_none'));
      return;
    }
    const preview = await invoke('preview_obsidian_import');
    if ((await window.confirm(_obsidianImportSummary(preview))) !== true) return;
    // A pending debounced save would otherwise overwrite the imported values.
    await flushAllDebouncedSaves();
    await invoke('import_obsidian_config');
    state.vaultConfig = await api.getVaultConfig();
    applySettingsToDom(state.vaultConfig);
    await loadHotkeys();
    state.corePluginStates = await api.getCorePlugins();
    if (typeof mountSidebarViews === 'function') mountSidebarViews();
    if (typeof syncCorePluginUi === 'function') syncCorePluginUi();
    if (typeof renderAllPropertiesPanels === 'function') renderAllPropertiesPanels();
    if (state.settingsOpen) _applySettingsToPanel();
    showToast(I18n.t('settings.general.obsidian_done'));
  } catch (err) {
    showToast(I18n.t('settings.general.obsidian_failed', { message: (err && (err.message || err.code)) || String(err) }));
  }
}
