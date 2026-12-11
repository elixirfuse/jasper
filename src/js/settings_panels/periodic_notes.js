/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/periodic_notes.js
   Periodic Notes settings panel (Daily, Weekly, Monthly, Quarterly).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const CADENCES = [
    { id: 'daily',     placeholder: 'YYYY-MM-DD' },
    { id: 'weekly',    placeholder: 'GGGG-[W]WW' },
    { id: 'monthly',   placeholder: 'YYYY-MM' },
    { id: 'quarterly', placeholder: 'YYYY-[Q]Q' },
  ];

  SETTINGS_PANELS['periodic-notes'] = CADENCES.map(({ id, placeholder }) => `
    <div class="settings-group-heading" data-i18n-text="settings.periodic.${id}_section">${id[0].toUpperCase() + id.slice(1)} notes</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-periodic-${id}-enabled-lbl" data-i18n-text="settings.periodic.enable_label">Enable</div>
        <div class="settings-item-desc" id="setting-periodic-${id}-enabled-desc" data-i18n-text="settings.periodic.enable_desc">Allow creating and opening this periodic note cadence.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="periodic-${id}-enabled" aria-labelledby="setting-periodic-${id}-enabled-lbl" aria-describedby="setting-periodic-${id}-enabled-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-periodic-${id}-format-lbl" data-i18n-text="settings.periodic.format_label">Date format</div>
        <div class="settings-item-desc" id="setting-periodic-${id}-format-desc" data-i18n-text="settings.periodic.format_desc">Moment-style format for note filenames. Supports / for subfolders.</div>
        <div class="settings-item-desc periodic-preview-row"><span data-i18n-text="settings.periodic.format_preview">Preview:</span> <code id="periodic-${id}-preview"></code></div>
        <div class="settings-item-error hidden" id="periodic-${id}-format-error" role="alert"></div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="periodic-${id}-format" placeholder="${placeholder}" aria-labelledby="setting-periodic-${id}-format-lbl" aria-describedby="setting-periodic-${id}-format-desc" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-periodic-${id}-folder-lbl" data-i18n-text="settings.periodic.folder_label">New file location</div>
        <div class="settings-item-desc" id="setting-periodic-${id}-folder-desc" data-i18n-text="settings.periodic.folder_desc">Folder inside the vault where new notes for this period are created.</div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="periodic-${id}-folder" placeholder="Journal/${id[0].toUpperCase() + id.slice(1)}" aria-labelledby="setting-periodic-${id}-folder-lbl" aria-describedby="setting-periodic-${id}-folder-desc" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-periodic-${id}-template-lbl" data-i18n-text="settings.periodic.template_label">Template file location</div>
        <div class="settings-item-desc" id="setting-periodic-${id}-template-desc" data-i18n-text="settings.periodic.template_desc">Template applied when creating a new note for this period.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select settings-select--wide" id="periodic-${id}-template" aria-labelledby="setting-periodic-${id}-template-lbl" aria-describedby="setting-periodic-${id}-template-desc">
          <option value="" data-i18n-text="settings.periodic.template_none">None</option>
        </select>
      </div>
    </div>
  `).join('');
})();

function _updatePeriodicFormatPreview(period, rawFmt) {
  const previewEl = document.getElementById(`periodic-${period}-preview`);
  const errEl = document.getElementById(`periodic-${period}-format-error`);
  const errMsg = typeof validatePeriodicFormat === 'function' ? validatePeriodicFormat(rawFmt) : '';
  if (errEl) {
    errEl.textContent = errMsg;
    errEl.classList.toggle('hidden', !errMsg);
  }
  if (previewEl) {
    if (errMsg) {
      previewEl.textContent = '';
    } else if (typeof formatPeriodicPreview === 'function') {
      previewEl.textContent = formatPeriodicPreview(period, rawFmt, new Date());
    }
  }
  return errMsg;
}

function _applyPeriodicSettingsToPanel(vaultCfg) {
  const c = vaultCfg || {};
  for (const p of ['daily', 'weekly', 'monthly', 'quarterly']) {
    const en = document.getElementById(`periodic-${p}-enabled`);
    if (en) en.checked = c[`periodic_${p}_enabled`] !== false;
    const fmt = document.getElementById(`periodic-${p}-format`);
    const fmtVal = (typeof c[`periodic_${p}_format`] === 'string' && c[`periodic_${p}_format`].trim())
      ? c[`periodic_${p}_format`].trim()
      : (typeof PERIODIC_DEFAULTS !== 'undefined' ? PERIODIC_DEFAULTS[p] : '');
    if (fmt) fmt.value = fmtVal;
    _updatePeriodicFormatPreview(p, fmtVal);
    const folder = document.getElementById(`periodic-${p}-folder`);
    if (folder) folder.value = typeof c[`periodic_${p}_folder`] === 'string' ? c[`periodic_${p}_folder`] : '';
  }
}

async function _populatePeriodicTemplateSelects(vaultCfg) {
  const c = vaultCfg || (typeof state !== 'undefined' && state.vaultConfig) || {};
  const selects = ['daily', 'weekly', 'monthly', 'quarterly']
    .map(p => ({ p, sel: document.getElementById(`periodic-${p}-template`) }))
    .filter(x => !!x.sel);
  if (selects.length === 0) return;

  let templates = [];
  if (typeof api !== 'undefined' && typeof api.listTemplateFiles === 'function') {
    try { templates = (await api.listTemplateFiles()) || []; } catch (_) { templates = []; }
  }
  const paths = new Set(templates.map(t => t.path));
  for (const { p, sel } of selects) {
    const current = typeof c[`periodic_${p}_template`] === 'string' ? c[`periodic_${p}_template`] : '';
    const opts = [`<option value="" data-i18n-text="settings.periodic.template_none">None</option>`];
    for (const t of templates) {
      opts.push(`<option value="${_escapeHtml(t.path)}">${_escapeHtml(t.name)}</option>`);
    }
    if (current && !paths.has(current)) {
      opts.push(`<option value="${_escapeHtml(current)}">${_escapeHtml(current)}</option>`);
    }
    sel.innerHTML = opts.join('');
    if (typeof translateDOMTree === 'function') translateDOMTree(sel);
    sel.value = current;
  }
}
