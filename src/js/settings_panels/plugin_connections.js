/* ═══════════════════════════════════════════════════════
   JASPER UI — plugin_connections.js
   Settings > Community plugins: which addresses plugins contacted, with
   block, unblock and remove-permission buttons.
   Rust keeps the rules (plugin_net.rs). Whatever loosens one (unblocking,
   turning the question off) is confirmed there by a native dialog, so the
   calls below can come back unchanged.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _CONNECTION_STATE_KEYS = {
  always: 'conn_always',
  for_now: 'conn_for_now',
  denied: 'conn_denied',
  blocked: 'conn_blocked',
};

let _connectionsRenderGen = 0;

function _renderConnectionRow(c) {
  const t = (key, vars) => I18n.t('settings.community_plugins.' + key, vars);
  const stateKey = _CONNECTION_STATE_KEYS[c.state];
  const facts = [c.plugin || t('conn_unknown')];
  if (c.requests) facts.push(t('conn_requests', { count: c.requests }));
  if (c.refused) facts.push(t('conn_refused', { count: c.refused }));
  if (c.local) facts.push(t('conn_local'));
  if (stateKey) facts.push(t(stateKey));
  const button = (action, key) => `<button class="settings-btn" data-connection-action="${action}"
    data-plugin-id="${_escapeHtml(c.plugin)}" data-address="${_escapeHtml(c.address)}"
    aria-label="${_escapeHtml(`${t(key)}: ${c.address}`)}">${_escapeHtml(t(key))}</button>`;
  const revoke = c.state === 'always' || c.state === 'for_now'
    ? button('revoke', 'conn_revoke_btn') : '';
  const block = c.state === 'blocked'
    ? button('unblock', 'conn_unblock_btn') : button('block', 'conn_block_btn');
  return `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label plugin-connection-address">${_escapeHtml(c.address)}</div>
        <div class="settings-item-desc">${_escapeHtml(facts.join(' · '))}</div>
      </div>
      <div class="settings-item-control settings-item-control--actions">${revoke}${block}</div>
    </div>`;
}

async function _runConnectionAction(run) {
  try {
    await run();
  } catch (err) {
    console.error('[settings] plugin connection change failed', err);
    if (typeof _routeError === 'function') _routeError(err);
  }
  await _initPluginConnections();
}

function _bindPluginConnections(listEl, askEl) {
  if (listEl.dataset.delegatedBound) return;
  listEl.dataset.delegatedBound = '1';
  listEl.addEventListener('click', (e) => {
    const btn = e.target.closest('[data-connection-action]');
    if (!btn || btn.disabled) return;
    btn.disabled = true; // one native question per click
    const address = btn.getAttribute('data-address');
    const action = btn.getAttribute('data-connection-action');
    _runConnectionAction(() => {
      if (action === 'block') return api.blockPluginHost(address);
      if (action === 'unblock') return api.unblockPluginHost(address);
      return api.revokePluginConnection(btn.getAttribute('data-plugin-id'), address);
    });
  });
  askEl.addEventListener('change', () => {
    askEl.disabled = true;
    _runConnectionAction(() => api.setPluginAskNewHosts(askEl.checked));
  });
}

async function _initPluginConnections() {
  const listEl = $('plugin-connections-list');
  const askEl = $('plugin-connections-ask');
  if (!listEl || !askEl || !window.__TAURI__) return;
  const gen = ++_connectionsRenderGen;
  _bindPluginConnections(listEl, askEl);
  let view;
  try {
    view = await api.pluginConnections();
  } catch (err) {
    console.warn('[settings] pluginConnections failed', err);
    return;
  }
  if (gen !== _connectionsRenderGen) return;
  const rows = Array.isArray(view?.connections) ? view.connections : [];
  askEl.checked = view?.ask_new_hosts === true;
  askEl.disabled = false;
  listEl.innerHTML = rows.map(_renderConnectionRow).join('');
  $('plugin-connections-empty').hidden = rows.length > 0;
  $('plugin-connections-truncated').hidden = view?.truncated !== true;
}
