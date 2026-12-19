/* ═══════════════════════════════════════════════════════
   JASPER UI — plugin_programs.js
   Settings > Community plugins > Programs: running plugin subprocesses
   (with Stop), saved program grants (with Revoke), and recent runs.
   Rust keeps the rules (plugin_exec.rs). The page may only stop and revoke;
   only a Rust-worded native dialog may grant.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _programsRenderGen = 0;

function _renderRunningProgramRow(p) {
  const t = (key, vars) => I18n.t('settings.community_plugins.' + key, vars);
  const levelLabel = p.level === 'shell_or_interpreter' ? t('prog_level_shell') : t('prog_level_program');
  const facts = [p.pluginId || t('conn_unknown'), `PID ${p.pid}`, levelLabel];
  if (p.argsPreview) facts.push(p.argsPreview);
  return `
    <div class="settings-item" data-prog-kind="running">
      <div class="settings-item-info">
        <div class="settings-item-label plugin-connection-address">${_escapeHtml(p.program)}</div>
        <div class="settings-item-desc">${_escapeHtml(facts.join(' · '))}</div>
      </div>
      <div class="settings-item-control settings-item-control--actions">
        <button class="settings-btn" data-program-action="kill"
          data-proc-id="${_escapeHtml(p.procId)}"
          aria-label="${_escapeHtml(`${t('prog_stop_btn')}: ${p.program}`)}">${_escapeHtml(t('prog_stop_btn'))}</button>
      </div>
    </div>`;
}

function _renderProgramGrantRow(pluginId, programPath) {
  const t = (key, vars) => I18n.t('settings.community_plugins.' + key, vars);
  return `
    <div class="settings-item" data-prog-kind="grant">
      <div class="settings-item-info">
        <div class="settings-item-label plugin-connection-address">${_escapeHtml(programPath)}</div>
        <div class="settings-item-desc">${_escapeHtml(`${pluginId || t('conn_unknown')} · ${t('prog_granted')}`)}</div>
      </div>
      <div class="settings-item-control settings-item-control--actions">
        <button class="settings-btn" data-program-action="revoke"
          data-plugin-id="${_escapeHtml(pluginId)}" data-program="${_escapeHtml(programPath)}"
          aria-label="${_escapeHtml(`${t('conn_revoke_btn')}: ${programPath}`)}">${_escapeHtml(t('conn_revoke_btn'))}</button>
      </div>
    </div>`;
}

function _renderRecentProgramRow(r) {
  const t = (key, vars) => I18n.t('settings.community_plugins.' + key, vars);
  const exitText = r.exitCode === null || r.exitCode === undefined
    ? t('prog_exit_stopped')
    : t('prog_exit_code', { code: r.exitCode });
  const facts = [r.pluginId || t('conn_unknown'), exitText];
  if (r.argsPreview) facts.push(r.argsPreview);
  return `
    <div class="settings-item" data-prog-kind="recent">
      <div class="settings-item-info">
        <div class="settings-item-label plugin-connection-address">${_escapeHtml(r.program)}</div>
        <div class="settings-item-desc">${_escapeHtml(facts.join(' · '))}</div>
      </div>
    </div>`;
}

async function _runProgramAction(run) {
  try {
    await run();
  } catch (err) {
    console.error('[settings] plugin program action failed', err);
    if (typeof _routeError === 'function') _routeError(err);
  }
  await _initPluginPrograms();
}

function _bindPluginPrograms(listEl) {
  if (listEl.dataset.delegatedBound) return;
  listEl.dataset.delegatedBound = '1';
  listEl.addEventListener('click', (e) => {
    const btn = e.target.closest('[data-program-action]');
    if (!btn || btn.disabled) return;
    btn.disabled = true;
    const action = btn.getAttribute('data-program-action');
    _runProgramAction(() => {
      if (action === 'kill') return api.killPluginExec(btn.getAttribute('data-proc-id'));
      return api.revokePluginExec(btn.getAttribute('data-plugin-id'), btn.getAttribute('data-program'));
    });
  });
}

async function _initPluginPrograms() {
  const listEl = $('plugin-programs-list');
  const emptyEl = $('plugin-programs-empty');
  if (!listEl || !window.__TAURI__ || typeof api?.pluginExecStatus !== 'function') return;
  const gen = ++_programsRenderGen;
  _bindPluginPrograms(listEl);
  let view;
  try {
    view = await api.pluginExecStatus();
  } catch (err) {
    console.warn('[settings] pluginExecStatus failed', err);
    return;
  }
  if (gen !== _programsRenderGen) return;
  const html = [];
  for (const p of Array.isArray(view?.running) ? view.running : []) {
    html.push(_renderRunningProgramRow(p));
  }
  const grants = view?.grants && typeof view.grants === 'object' ? view.grants : {};
  for (const [pluginId, paths] of Object.entries(grants)) {
    for (const progPath of Array.isArray(paths) ? paths : []) {
      html.push(_renderProgramGrantRow(pluginId, progPath));
    }
  }
  for (const r of Array.isArray(view?.recent) ? view.recent.slice(0, 20) : []) {
    html.push(_renderRecentProgramRow(r));
  }
  listEl.innerHTML = html.join('');
  if (emptyEl) emptyEl.hidden = html.length > 0;
}
