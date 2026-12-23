/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/sync.js
   Sync settings panel: the remote a vault syncs with, the devices on
   it, and what syncs. Mirrors commands/sync.rs. Nothing here shows in
   a build without the `sync` feature.
   ═══════════════════════════════════════════════════════ */

'use strict';

// The tab stays hidden in index.html until initSyncUi (ui/sync_ui.js) finds
// the feature in this build. `#sync-setup` is rendered per vault; the rows
// under it are static, so settings search can find them.
SETTINGS_PANELS.sync = `
    <div id="sync-setup"></div>
    <div id="sync-options" class="hidden">
      <div class="settings-group-heading" data-i18n-text="sync.options_heading">This device</div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-device-name-lbl" data-i18n-text="sync.device_name">Device name</div>
          <div class="settings-item-desc" id="sync-device-name-desc" data-i18n-text="sync.device_name_desc">Shown on your other devices and next to each version in a file's history.</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="sync-device-name" maxlength="128" aria-labelledby="sync-device-name-lbl" aria-describedby="sync-device-name-desc" autocomplete="off" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-conflict-lbl" data-i18n-text="sync.conflict">When a file is edited on two devices at once</div>
        </div>
        <div class="settings-item-control">
          <select class="settings-select" id="sync-conflict" aria-labelledby="sync-conflict-lbl">
            <option value="merge" data-i18n-text="sync.conflict_merge">Merge the changes</option>
            <option value="conflict-file" data-i18n-text="sync.conflict_file">Keep the other device's file and save a conflicted copy</option>
          </select>
        </div>
      </div>
      <div class="settings-group-heading" data-i18n-text="sync.what_syncs_heading">What syncs</div>
      <div class="settings-item sync-item-stacked">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-excluded-lbl" data-i18n-text="sync.excluded_folders">Excluded folders</div>
          <div class="settings-item-desc" id="sync-excluded-desc" data-i18n-text="sync.excluded_folders_desc">One folder per line. Files in these folders are not synced.</div>
        </div>
        <textarea class="settings-input sync-textarea" id="sync-excluded" rows="3" spellcheck="false" aria-labelledby="sync-excluded-lbl" aria-describedby="sync-excluded-desc"></textarea>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-types-lbl" data-i18n-text="sync.types">File types to sync</div>
          <div class="settings-item-desc" id="sync-types-desc" data-i18n-text="sync.types_desc">Notes are always synced. Choose what else to include.</div>
        </div>
        <div class="settings-item-control sync-types" aria-labelledby="sync-types-lbl" aria-describedby="sync-types-desc">
          <div class="sync-type"><span id="sync-type-image-lbl" data-i18n-text="sync.type_image">Images</span><label class="toggle"><input type="checkbox" id="sync-type-image" aria-labelledby="sync-type-image-lbl" /><span class="toggle-track"></span><span class="toggle-knob"></span></label></div>
          <div class="sync-type"><span id="sync-type-audio-lbl" data-i18n-text="sync.type_audio">Audio</span><label class="toggle"><input type="checkbox" id="sync-type-audio" aria-labelledby="sync-type-audio-lbl" /><span class="toggle-track"></span><span class="toggle-knob"></span></label></div>
          <div class="sync-type"><span id="sync-type-video-lbl" data-i18n-text="sync.type_video">Video</span><label class="toggle"><input type="checkbox" id="sync-type-video" aria-labelledby="sync-type-video-lbl" /><span class="toggle-track"></span><span class="toggle-knob"></span></label></div>
          <div class="sync-type"><span id="sync-type-pdf-lbl" data-i18n-text="sync.type_pdf">PDFs</span><label class="toggle"><input type="checkbox" id="sync-type-pdf" aria-labelledby="sync-type-pdf-lbl" /><span class="toggle-track"></span><span class="toggle-knob"></span></label></div>
          <div class="sync-type"><span id="sync-type-other-lbl" data-i18n-text="sync.type_other">Other files</span><label class="toggle"><input type="checkbox" id="sync-type-other" aria-labelledby="sync-type-other-lbl" /><span class="toggle-track"></span><span class="toggle-knob"></span></label></div>
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-max-mb-lbl" data-i18n-text="sync.max_file_mb">Maximum file size (MB)</div>
        </div>
        <div class="settings-item-control">
          <input type="number" class="settings-input settings-input--narrow" id="sync-max-mb" min="1" max="100" step="1" aria-labelledby="sync-max-mb-lbl" />
        </div>
      </div>
      <div class="settings-group-heading" data-i18n-text="sync.history_heading">History and timing</div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-history-days-lbl" data-i18n-text="sync.history_days">Keep earlier versions and deleted files (days)</div>
          <div class="settings-item-desc" id="sync-history-days-desc" data-i18n-text="sync.history_days_desc">How long they stay on the remote. 0 keeps them forever.</div>
        </div>
        <div class="settings-item-control">
          <input type="number" class="settings-input settings-input--narrow" id="sync-history-days" min="0" max="3650" step="1" aria-labelledby="sync-history-days-lbl" aria-describedby="sync-history-days-desc" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-poll-secs-lbl" data-i18n-text="sync.poll_secs">Check for changes every (seconds)</div>
          <div class="settings-item-desc" id="sync-poll-secs-desc" data-i18n-text="sync.poll_secs_desc">How often to look for changes made on other devices. Your own changes are sent right away.</div>
        </div>
        <div class="settings-item-control">
          <input type="number" class="settings-input settings-input--narrow" id="sync-poll-secs" min="5" max="600" step="1" aria-labelledby="sync-poll-secs-lbl" aria-describedby="sync-poll-secs-desc" />
        </div>
      </div>
    </div>`;

// `config` is the SyncConfig as last read (null: not connected), `status`
// the sync thread's last report. Option saves run one after another (`saving`),
// so the last one sent is the one kept; `saveSeq` numbers them.
const _syncPanel = { config: null, status: null, busy: false, saveSeq: 0, saving: Promise.resolve() };

const _SYNC_TYPES = ['image', 'audio', 'video', 'pdf', 'other'];

// Wire the freshly rendered panel. Called from renderSettingsPanel.
async function _initSyncPanel() {
  const setup = document.getElementById('sync-setup');
  const options = document.getElementById('sync-options');
  if (!setup || !options) return;
  // `onchange =` keeps this idempotent across re-opens of the panel.
  options.onchange = _saveSyncOptions;
  _syncPanel.config = null;
  await _loadSyncPanel();
}

// Read the settings again and show the state they mean.
async function _loadSyncPanel() {
  const setup = document.getElementById('sync-setup');
  const options = document.getElementById('sync-options');
  if (!setup || !options) return;
  if (typeof syncAvailable !== 'function' || !syncAvailable()) {
    options.classList.add('hidden');
    return _renderSyncSetup(setup, 'unavailable');
  }
  _syncPanel.status = _syncUi.status;
  try {
    _syncPanel.config = await api.syncConfig();
  } catch (err) {
    options.classList.add('hidden');
    return _renderSyncSetup(setup, err && err.code === 'NoVault' ? 'no-vault' : 'broken', syncErrorMessage(err));
  }
  _renderSyncSetup(setup, _syncPanel.config ? 'connected' : 'connect');
  options.classList.toggle('hidden', !_syncPanel.config);
  if (_syncPanel.config) _reflectSyncOptions(_syncPanel.config);
}

// Called by ui/sync_ui.js whenever the sync status moved.
function _syncStatusChanged(status) {
  const state = document.getElementById('sync-state');
  if (!state) return;
  _syncPanel.status = status;
  _renderSyncState(state);
}

function _syncNode(tag, className, text) {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text != null) el.textContent = text;
  return el;
}

function _syncButton(labelKey, onClick) {
  const button = _syncNode('button', 'settings-btn', I18n.t(labelKey));
  button.type = 'button';
  button.addEventListener('click', onClick);
  return button;
}

function _renderSyncSetup(setup, mode, detail) {
  setup.textContent = '';
  setup.dataset.mode = mode;
  if (mode === 'unavailable' || mode === 'no-vault') {
    const key = mode === 'unavailable' ? 'sync.unavailable' : 'sync.no_vault';
    setup.appendChild(_syncNode('div', 'empty-state settings-empty-card', I18n.t(key)));
    return;
  }
  if (mode === 'broken') {
    // The settings exist and cannot be read. Saying so, and the way out.
    setup.appendChild(_syncNode('div', 'sync-error', detail));
    setup.appendChild(_syncButton('sync.disconnect', async () => {
      try {
        await api.syncDisconnect();
        await _loadSyncPanel();
        refreshSyncStatus();
      } catch (err) { showToast(syncErrorMessage(err)); }
    }));
    return;
  }
  if (mode === 'connect') {
    setup.innerHTML = _SYNC_CONNECT_HTML;
    translateDOMTree(setup);
    _wireSyncConnect(setup);
    return;
  }
  _renderSyncConnected(setup);
}

// ── Connected ────────────────────────────────────────────

function _renderSyncConnected(setup) {
  const config = _syncPanel.config;
  const remote = (config && config.remote) || {};
  const webdav = remote.kind === 'web-dav';
  const head = _syncNode('div', 'settings-subheader');
  head.appendChild(_syncNode('span', 'settings-subheader-title', I18n.t(webdav ? 'sync.kind_webdav' : 'sync.kind_git')));
  setup.appendChild(head);
  // The address and the user name are this device's own settings.
  const where = _syncNode('div', 'sync-where', remote.url || '');
  where.title = remote.url || '';
  setup.appendChild(where);
  let detail = webdav
    ? I18n.t('sync.signed_in_as', { name: remote.username || '' })
    : I18n.t('sync.on_branch', { branch: remote.branch || 'main' });
  if (webdav && config.has_password) detail += ' · ' + I18n.t('sync.password_stored_short');
  if (!webdav && remote.mirror) detail += ' · ' + I18n.t('sync.mirror_on');
  setup.appendChild(_syncNode('div', 'settings-item-desc sync-where-detail', detail));

  const state = _syncNode('div', 'sync-state');
  state.id = 'sync-state';
  setup.appendChild(state);
  _renderSyncState(state);

  const tail = _syncNode('div', 'sync-tail');
  if (webdav) tail.appendChild(_passwordRow(config));
  tail.appendChild(_resetRow());
  const disconnect = _syncButton('sync.disconnect', async () => {
    // Two-step confirm. It stops sync here and forgets the password; the
    // remote itself is left as it is.
    if (disconnect.dataset.armed !== '1') {
      disconnect.dataset.armed = '1';
      disconnect.textContent = I18n.t('sync.disconnect_confirm');
      return;
    }
    try {
      await api.syncDisconnect();
      await _loadSyncPanel();
      refreshSyncStatus();
    } catch (err) { showToast(syncErrorMessage(err)); }
  });
  disconnect.classList.add('danger');
  tail.appendChild(disconnect);
  setup.appendChild(tail);
}

// The status line, what to do about it, and the devices on the remote.
// Re-rendered whenever the status moves, so it holds nothing being typed.
function _renderSyncState(el) {
  const status = _syncPanel.status;
  el.textContent = '';
  if (!status) return;
  const paused = status.phase === 'paused';
  const guard = paused && _SYNC_GUARDS.includes(status.pause_reason);
  const line = _syncNode('div', 'sync-state-line');
  line.appendChild(_syncNode('span', 'sync-dot is-' + (status.phase || 'idle')));
  line.appendChild(_syncNode('span', '', syncStatusLabel(status)));
  if (Number(status.last_sync_ms)) {
    line.appendChild(_syncNode('span', 'settings-item-desc', I18n.t('sync.last_sync', { time: _formatSnapshotTime(status.last_sync_ms) })));
  }
  el.appendChild(line);
  // The backend's own words for what went wrong.
  if (status.last_error) el.appendChild(_syncNode('div', 'sync-error', String(status.last_error)));

  const actions = _syncNode('div', 'sync-actions');
  actions.appendChild(_syncButton('sync.sync_now', () => syncAction(() => api.syncNow())));
  if (paused) {
    actions.appendChild(guard
      ? _syncButton('sync.resume_anyway', () => syncAction(() => api.syncResume(status.pause_reason)))
      : _syncButton('sync.resume', () => syncAction(() => api.syncResume())));
  } else {
    actions.appendChild(_syncButton('sync.pause', () => syncAction(() => api.syncPause(true))));
  }
  actions.appendChild(_syncButton('sync.log', () => openSyncLog()));
  actions.appendChild(_syncButton('sync.deleted_files', () => openDeletedFiles()));
  el.appendChild(actions);

  // Names and vault labels come from the remote: textContent only.
  const devices = Array.isArray(status.devices) ? status.devices : [];
  if (devices.length) {
    const list = _syncNode('div', 'sync-devices');
    list.appendChild(_syncNode('div', 'settings-item-label', I18n.t('sync.devices')));
    devices.forEach(device => {
      const row = _syncNode('div', 'sync-device');
      row.appendChild(_syncNode('span', 'sync-device-name', device.name || device.id || ''));
      if (device.label) row.appendChild(_syncNode('span', 'settings-item-desc', device.label));
      if (status.device_id && device.id === status.device_id) {
        row.appendChild(_syncNode('span', 'count-item-badge', I18n.t('sync.this_device')));
      }
      list.appendChild(row);
    });
    el.appendChild(list);
  }
}

function _passwordRow(config) {
  const row = _syncNode('div', 'settings-item');
  const info = _syncNode('div', 'settings-item-info');
  const label = _syncNode('div', 'settings-item-label', I18n.t('sync.change_password'));
  label.id = 'sync-password-lbl';
  const desc = _syncNode('div', 'settings-item-desc', I18n.t('sync.change_password_desc'));
  desc.id = 'sync-password-desc';
  info.appendChild(label);
  info.appendChild(desc);
  const control = _syncNode('div', 'settings-item-control sync-inline');
  const input = document.createElement('input');
  input.type = 'password';
  input.className = 'settings-input';
  input.id = 'sync-new-password';
  input.autocomplete = 'new-password';
  input.setAttribute('aria-labelledby', label.id);
  input.setAttribute('aria-describedby', desc.id);
  const save = _syncButton('sync.save_password', async () => {
    const value = input.value;
    if (!value || _syncPanel.busy) return;
    _syncPanel.busy = true;
    save.disabled = true;
    try {
      // The one path that writes a password. It asks for confirmation.
      await api.syncConnect(config.remote, config.remote.username || '', value);
      input.value = ''; // never leave the secret in the DOM
      await _loadSyncPanel();
    } catch (err) {
      if (!err || err.code !== 'Cancelled') showToast(syncErrorMessage(err));
    } finally {
      _syncPanel.busy = false;
      save.disabled = false;
    }
  });
  control.appendChild(input);
  control.appendChild(save);
  row.appendChild(info);
  row.appendChild(control);
  return row;
}

function _resetRow() {
  const row = _syncNode('div', 'settings-item');
  const info = _syncNode('div', 'settings-item-info');
  const label = _syncNode('div', 'settings-item-label', I18n.t('sync.reset_state'));
  label.id = 'sync-reset-lbl';
  const desc = _syncNode('div', 'settings-item-desc', I18n.t('sync.reset_state_desc'));
  desc.id = 'sync-reset-desc';
  info.appendChild(label);
  info.appendChild(desc);
  const control = _syncNode('div', 'settings-item-control');
  const button = _syncButton('sync.reset_state_btn', async () => {
    try {
      await api.syncResetState();
      showToast(I18n.t('sync.reset_state_done'));
    } catch (err) { showToast(syncErrorMessage(err)); }
  });
  button.setAttribute('aria-labelledby', label.id);
  button.setAttribute('aria-describedby', desc.id);
  control.appendChild(button);
  row.appendChild(info);
  row.appendChild(control);
  return row;
}

// ── Connect ──────────────────────────────────────────────

// Trusted static markup. Values typed here are read from the controls.
const _SYNC_CONNECT_HTML = `
    <div class="settings-subheader">
      <span class="settings-subheader-title" data-i18n-text="sync.intro_title">Sync this vault</span>
    </div>
    <div class="settings-item-desc sync-intro" data-i18n-text="sync.intro_desc">Keep this vault in sync with your other devices through a private git repository or a WebDAV share. Files are stored so that anyone with access to that storage can read them.</div>
    <form class="sync-form" id="sync-connect-form">
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-kind-lbl" data-i18n-text="sync.remote_kind">Remote type</div>
        </div>
        <div class="settings-item-control">
          <select class="settings-select" id="sync-kind" aria-labelledby="sync-kind-lbl">
            <option value="git" data-i18n-text="sync.kind_git">Private git repository</option>
            <option value="web-dav" data-i18n-text="sync.kind_webdav">WebDAV share</option>
          </select>
        </div>
      </div>
      <div class="settings-item sync-item-stacked">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-url-lbl" data-i18n-text="sync.url">Address</div>
        </div>
        <input type="text" class="settings-input sync-input-wide" id="sync-url" aria-labelledby="sync-url-lbl" autocomplete="off" spellcheck="false" />
      </div>
      <div class="settings-item sync-item-stacked" data-sync-kind="git">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-branch-lbl" data-i18n-text="sync.branch">Branch</div>
        </div>
        <input type="text" class="settings-input sync-input-wide" id="sync-branch" value="main" aria-labelledby="sync-branch-lbl" autocomplete="off" spellcheck="false" />
      </div>
      <div class="settings-item" data-sync-kind="git">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-mirror-lbl" data-i18n-text="sync.mirror">Keep readable copies of files</div>
          <div class="settings-item-desc" id="sync-mirror-desc" data-i18n-text="sync.mirror_desc">Also store each file at its normal path, so the notes can be browsed on the hosting site.</div>
        </div>
        <div class="settings-item-control">
          <label class="toggle"><input type="checkbox" id="sync-mirror" checked aria-labelledby="sync-mirror-lbl" aria-describedby="sync-mirror-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>
      <div class="settings-item sync-item-stacked hidden" data-sync-kind="web-dav">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-username-lbl" data-i18n-text="sync.username">User name</div>
        </div>
        <input type="text" class="settings-input sync-input-wide" id="sync-username" autocomplete="username" aria-labelledby="sync-username-lbl" />
      </div>
      <div class="settings-item sync-item-stacked hidden" data-sync-kind="web-dav">
        <div class="settings-item-info">
          <div class="settings-item-label" id="sync-password-lbl" data-i18n-text="sync.password">Password</div>
          <div class="settings-item-desc" id="sync-password-desc" data-i18n-text="sync.password_desc">Stored in the keychain. Jasper cannot show it again.</div>
        </div>
        <input type="password" class="settings-input sync-input-wide" id="sync-password" autocomplete="new-password" aria-labelledby="sync-password-lbl" aria-describedby="sync-password-desc" />
      </div>
      <div class="sync-form-actions">
        <span class="sync-message" id="sync-message" role="status" aria-live="polite"></span>
        <button type="submit" class="settings-btn primary" id="sync-connect-btn" data-i18n-text="sync.connect">Connect</button>
      </div>
    </form>
    <div class="sync-preview hidden" id="sync-preview"></div>`;

function _wireSyncConnect(setup) {
  const form = setup.querySelector('#sync-connect-form');
  const kind = form.querySelector('#sync-kind');
  kind.onchange = () => _showSyncKind(form, kind.value);
  form.onsubmit = e => { e.preventDefault(); _connectSync(form); };
  _showSyncKind(form, kind.value);
}

function _showSyncKind(form, kind) {
  const webdav = kind === 'web-dav';
  form.querySelectorAll('[data-sync-kind]').forEach(row => {
    row.classList.toggle('hidden', (row.dataset.syncKind === 'web-dav') !== webdav);
  });
  const url = form.querySelector('#sync-url');
  url.placeholder = I18n.t(webdav ? 'sync.url_placeholder_webdav' : 'sync.url_placeholder_git');
}

async function _connectSync(form) {
  if (_syncPanel.busy) return;
  const message = form.querySelector('#sync-message');
  const box = form.parentElement.querySelector('#sync-preview');
  const webdav = form.querySelector('#sync-kind').value === 'web-dav';
  const url = form.querySelector('#sync-url').value.trim();
  const username = webdav ? form.querySelector('#sync-username').value.trim() : '';
  const password = webdav ? form.querySelector('#sync-password').value : '';
  const remote = webdav
    ? { kind: 'web-dav', url, username }
    : {
      kind: 'git',
      url,
      branch: form.querySelector('#sync-branch').value.trim() || 'main',
      mirror: form.querySelector('#sync-mirror').checked,
    };
  box.classList.add('hidden');
  if (!url) {
    message.textContent = I18n.t('sync.error.url_required');
    return;
  }
  _syncPanel.busy = true;
  const button = form.querySelector('#sync-connect-btn');
  button.disabled = true;
  try {
    message.textContent = I18n.t('sync.checking');
    // What is already there, said here before the native dialog asks.
    const preview = await api.syncPreview(remote, username, password);
    _renderSyncPreview(box, preview);
    message.textContent = I18n.t('sync.connecting');
    await api.syncConnect(remote, username, password);
    // Stored now. A failed attempt leaves it, to be tried again.
    form.querySelector('#sync-password').value = '';
    await _loadSyncPanel();
    refreshSyncStatus();
  } catch (err) {
    message.textContent = err && err.code === 'Cancelled' ? '' : syncErrorMessage(err);
  } finally {
    _syncPanel.busy = false;
    button.disabled = false;
  }
}

function _renderSyncPreview(box, preview) {
  box.textContent = '';
  const devices = preview && Array.isArray(preview.devices) ? preview.devices : [];
  const names = devices.map(device => device.name || device.id || '').filter(Boolean).join(', ');
  // Device names come from the remote: textContent only.
  box.appendChild(_syncNode('div', '', devices.length === 0
    ? I18n.t('sync.preview_no_devices')
    : devices.length === 1
      ? I18n.t('sync.preview_one_device', { name: names })
      : I18n.t('sync.preview_many_devices', { count: devices.length, names })));
  box.appendChild(_syncNode('div', '', I18n.t('sync.preview_files', { count: Number(preview.files) || 0 })));
  if (preview.other_vault) box.appendChild(_syncNode('div', 'sync-warning', I18n.t('sync.preview_other_vault')));
  if (preview.cloud_folder) box.appendChild(_syncNode('div', 'sync-warning', I18n.t('sync.preview_cloud_folder')));
  box.appendChild(_syncNode('div', 'settings-item-desc', I18n.t('sync.confirm_hint')));
  box.classList.remove('hidden');
}

// ── Options ──────────────────────────────────────────────

const _SYNC_TYPED_FIELDS = ['sync-device-name', 'sync-excluded', 'sync-max-mb', 'sync-history-days', 'sync-poll-secs'];

// `keepTyped`: a typed field that no longer holds what was last shown or sent
// (`_settled`) is being typed in, and keeps it.
function _reflectSyncOptions(config, keepTyped) {
  const filter = config.filter || {};
  const types = filter.types || {};
  const show = (id, value) => {
    const el = document.getElementById(id);
    if (keepTyped && el.value !== el._settled) return;
    el.value = value;
    el._settled = el.value;
  };
  show('sync-device-name', config.device_name || '');
  document.getElementById('sync-conflict').value = config.conflict === 'conflict-file' ? 'conflict-file' : 'merge';
  show('sync-excluded', Array.isArray(filter.excluded_folders) ? filter.excluded_folders.join('\n') : '');
  _SYNC_TYPES.forEach(type => {
    document.getElementById('sync-type-' + type).checked = !!types[type];
  });
  show('sync-max-mb', config.max_file_mb);
  show('sync-history-days', config.history_days);
  show('sync-poll-secs', config.poll_secs);
}

// Saved as each control changes, like the rest of the settings.
async function _saveSyncOptions() {
  const config = _syncPanel.config;
  if (!config) return;
  const value = id => document.getElementById(id).value;
  const folders = value('sync-excluded').split(/\r?\n/).map(s => s.trim()).filter(Boolean);
  const types = {};
  _SYNC_TYPES.forEach(type => { types[type] = document.getElementById('sync-type-' + type).checked; });
  const next = {
    remote: config.remote,
    device_name: value('sync-device-name'),
    conflict: value('sync-conflict'),
    filter: { excluded_folders: folders, types },
    max_file_mb: Number(value('sync-max-mb')) || 0,
    history_days: Number(value('sync-history-days')) || 0,
    poll_secs: Number(value('sync-poll-secs')) || 0,
    has_password: config.has_password,
  };
  _SYNC_TYPED_FIELDS.forEach(id => { document.getElementById(id)._settled = value(id); });
  const seq = ++_syncPanel.saveSeq;
  const vaultId = state.activeVaultId;
  const save = _syncPanel.saving.then(() => {
    // Queued behind a slow save while the window switched vaults.
    if (state.activeVaultId !== vaultId) return null;
    return api.syncSetConfig(next);
  });
  _syncPanel.saving = save.catch(() => {});
  try {
    const saved = await save;
    if (!saved || state.activeVaultId !== vaultId) return;
    _syncPanel.config = saved;
    // The backend's clamps win, so a field never shows an unsaved value. A
    // later save still on its way reflects its own answer.
    // The panel may be closed by now, or open again with what was read before
    // this save.
    if (seq === _syncPanel.saveSeq && document.getElementById('sync-options')) _reflectSyncOptions(saved, true);
  } catch (err) {
    showToast(syncErrorMessage(err));
  }
}
