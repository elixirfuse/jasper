/* ═══════════════════════════════════════════════════════
   JASPER UI — version_history.js
   The history of one file: the snapshots File Recovery keeps on this
   device and, when the vault syncs, the versions on the remote, on one
   timeline. A selected version is shown as its text or as its changes
   against the file on disk, and either kind can be put back.
   Loaded right after file_recovery.js, whose modal it fills.
   ═══════════════════════════════════════════════════════ */

'use strict';

const HISTORY_PAGE = 50;
// How far two texts can differ, in lines on either side, before comparing
// them is refused: the comparison is quadratic in that.
const DIFF_MAX_LINES = 800;

// The file whose history is open.
const _history = {
  path: null,
  // Newest first. `kind` is `local`, a File Recovery snapshot of this device
  // ({ ts, size }), or `sync`, a version on the remote (VersionInfo).
  versions: [],
  selectedIndex: -1,
  // Where the next page of remote versions continues, when there is one.
  next: null,
  // The remote's versions could not be read: the local ones are still shown.
  remoteFailed: false,
  // This device's id, to tell its own versions apart in the list.
  deviceId: '',
  // The selected version is shown as changes against the file on disk.
  diff: false,
  // The restore button is armed: the next click restores.
  armed: false,
  loading: false,
  // Counts the version shown last, so a slow answer for one that is no
  // longer selected is dropped.
  shown: 0,
};

async function openVersionHistory(path) {
  const el = _recoveryModal();
  el.classList.remove('hidden');
  _history.path = path;
  _history.diff = false;
  _history.deviceId = (typeof _syncUi !== 'undefined' && _syncUi.status && _syncUi.status.device_id) || '';
  el.querySelector('#file-recovery-title').textContent = I18n.t('history.title');
  const subtitle = el.querySelector('[data-role="subtitle"]');
  subtitle.textContent = path;
  subtitle.title = path;
  el.querySelector('.file-recovery-back').classList.remove('hidden');
  el.querySelector('[data-role="preview"]').textContent = '';
  el.querySelector('[data-role="list"]').innerHTML = `<div class="empty-state">${_escapeHtml(I18n.t('history.loading'))}</div>`;
  // Nothing of the file whose history was open before carries over.
  _history.versions = [];
  _history.selectedIndex = -1;
  _history.next = null;
  _history.remoteFailed = false;
  _recoveryFooter(false);
  await _loadHistory(true);
}

// The remote's versions are there to be listed when this build has sync and
// the vault uses it. Without them the history is the local snapshots alone.
function _syncVersionsAvailable() {
  return typeof syncConnected === 'function' && syncConnected();
}

// `first` reads both kinds from the start; otherwise one more page of the
// remote's versions is appended.
async function _loadHistory(first) {
  const path = _history.path;
  if (!path || (!first && (_history.loading || !_history.next))) return;
  _history.loading = true;
  const ask = promise => promise.then(value => ({ value }), error => ({ error }));
  try {
    const [locals, remote] = await Promise.all([
      first ? ask(api.listFileSnapshots(path)) : Promise.resolve({ value: [] }),
      _syncVersionsAvailable()
        ? ask(api.syncHistory(path, first ? null : _history.next, HISTORY_PAGE))
        : Promise.resolve({ value: null }),
    ]);
    // Another file's history was opened while these were on their way.
    if (_history.path !== path) return;
    const versions = (Array.isArray(locals.value) ? locals.value : [])
      .map(snapshot => ({ kind: 'local', ts: Number(snapshot.ts) || 0, raw: snapshot }));
    if (remote.value) {
      _history.next = remote.value.next || null;
      versions.push(...(Array.isArray(remote.value.versions) ? remote.value.versions : [])
        .map(info => ({ kind: 'sync', ts: Number(info.ts) || 0, raw: info })));
    }
    if (remote.error) {
      _history.next = null;
      _history.remoteFailed = true;
    }
    // Newest first.
    versions.sort((a, b) => b.ts - a.ts);
    _history.versions = first ? versions : _history.versions.concat(versions);
    _renderHistory();
    if (first) {
      const newest = _history.versions.findIndex(version => !_isDeletion(version));
      if (newest >= 0) await _selectVersion(newest);
    }
  } finally {
    _history.loading = false;
  }
}

function _isDeletion(version) {
  return version.kind === 'sync' && !!version.raw.deleted;
}

function _historyNode(tag, className, text) {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text != null) el.textContent = text;
  return el;
}

function _renderHistory() {
  const el = _recoveryModal();
  const list = el.querySelector('[data-role="list"]');
  const versions = _history.versions;
  _historyFooter(versions.length > 0);
  if (!versions.length) {
    list.innerHTML = `<div class="empty-state">${_escapeHtml(I18n.t(_history.remoteFailed ? 'history.sync_unavailable' : 'history.no_versions'))}</div>`;
    return;
  }
  list.textContent = '';
  if (_history.remoteFailed) list.appendChild(_historyNode('div', 'file-recovery-note', I18n.t('history.sync_unavailable')));
  let day = '';
  versions.forEach((version, index) => {
    const label = _dayLabel(version.ts);
    if (label !== day) {
      day = label;
      list.appendChild(_historyNode('div', 'file-recovery-day', label));
    }
    list.appendChild(_versionRow(version, index));
  });
  if (_history.next) {
    const more = document.createElement('button');
    more.type = 'button';
    more.className = 'settings-btn file-recovery-more';
    more.dataset.recovery = 'more';
    more.textContent = I18n.t('history.load_more');
    list.appendChild(more);
  }
}

// One version as a row. Device names and old paths come from the remote, so
// they go in through textContent only.
function _versionRow(version, index) {
  const row = document.createElement('div');
  row.className = 'file-recovery-item file-recovery-version';
  row.setAttribute('role', 'option');
  row.tabIndex = 0;
  row.setAttribute('aria-selected', 'false');
  row.dataset.recoveryIndex = String(index);
  row.appendChild(_historyNode('span', 'file-recovery-time', _formatSnapshotTime(version.ts)));
  if (version.kind === 'local') {
    row.dataset.recoveryTs = String(version.raw.ts);
    row.appendChild(_historyNode('span', 'file-recovery-badge', I18n.t('history.local')));
    return row;
  }
  const info = version.raw;
  row.appendChild(_historyNode('span', 'file-recovery-badge', info.device || info.dev || ''));
  if (_history.deviceId && info.dev === _history.deviceId) {
    row.appendChild(_historyNode('span', 'file-recovery-badge', I18n.t('sync.this_device')));
  }
  if (info.deleted) row.appendChild(_historyNode('span', 'file-recovery-badge is-deleted', I18n.t('history.deleted')));
  else if (info.prev_path && info.prev_path !== _history.path) {
    row.appendChild(_historyNode('span', 'file-recovery-note', I18n.t('history.renamed_from', { path: info.prev_path })));
  }
  return row;
}

// Pure: the heading a version is listed under. Exposed for tests.
function _dayLabel(ts) {
  const at = new Date(Number(ts) || 0);
  const midnight = new Date(at);
  midnight.setHours(0, 0, 0, 0);
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  // Rounded, so a day of 23 or 25 hours still counts as one.
  const ago = Math.round((today - midnight) / 86400000);
  if (ago === 0) return I18n.t('history.today');
  if (ago === 1) return I18n.t('history.yesterday');
  return at.toLocaleDateString(I18n.currentLocale || undefined, { year: 'numeric', month: 'long', day: 'numeric' });
}

function _historyFooter(visible) {
  const version = _history.versions[_history.selectedIndex];
  _recoveryFooter(visible, !!version && !_isDeletion(version));
  const diff = _recoveryModal().querySelector('[data-recovery="diff"]');
  diff.classList.toggle('hidden', !version || _isDeletion(version));
  diff.textContent = I18n.t(_history.diff ? 'history.hide_changes' : 'history.show_changes');
  diff.setAttribute('aria-pressed', String(_history.diff));
}

async function _selectVersion(index) {
  const version = _history.versions[index];
  if (!version) return;
  _history.selectedIndex = index;
  const el = _recoveryModal();
  el.querySelectorAll('[data-recovery-index]').forEach(row => {
    const on = Number(row.dataset.recoveryIndex) === index;
    row.classList.toggle('active', on);
    row.setAttribute('aria-selected', String(on));
  });
  _historyFooter(true);
  const preview = el.querySelector('[data-role="preview"]');
  const shown = ++_history.shown;
  preview.classList.remove('file-recovery-diff');
  preview.textContent = I18n.t('history.loading');
  let view;
  try {
    view = await _versionView(version);
  } catch (err) {
    view = { error: err };
  }
  if (shown !== _history.shown) return;
  preview.classList.toggle('file-recovery-diff', !!view.lines);
  if (view.error) preview.textContent = _versionErrorText(view.error);
  else if (view.lines) _renderDiff(preview, view.lines);
  else preview.textContent = view.text;
}

function _toggleHistoryDiff() {
  _history.diff = !_history.diff;
  if (_history.selectedIndex >= 0) _selectVersion(_history.selectedIndex);
}

// What to show for a version: its text, or its changes against the file on
// disk. A deletion has neither.
async function _versionView(version) {
  const path = _history.path;
  const ref = version.kind === 'sync'
    ? { path: version.raw.path, dev: version.raw.dev, id: version.raw.id }
    : null;
  if (ref && version.raw.deleted) return { text: I18n.t('history.is_deletion') };
  if (!_history.diff) {
    return { text: ref ? await api.syncReadVersion(ref) : await api.readFileSnapshot(path, version.raw.ts) };
  }
  // The remote's versions are compared by the backend; a local snapshot
  // against the file here.
  return { lines: ref ? await api.syncDiff(path, ref) : await _localDiff(path, version.raw.ts) };
}

async function _localDiff(path, ts) {
  const [old, now] = await Promise.all([
    api.readFileSnapshot(path, ts),
    api.readFile(path).catch(err => {
      // Deleted since: every line is a removal.
      if (err && err.code === 'NotFound') return '';
      throw err;
    }),
  ]);
  const lines = _lineDiff(old, now);
  if (!lines) throw { code: 'TooLargeToCompare' };
  return lines;
}

function _versionErrorText(err) {
  if (err && err.code === 'NotText') return I18n.t('history.no_text');
  if (err && err.code === 'TooLargeToCompare') return I18n.t('history.too_large_to_compare');
  if (err && err.code === 'Missing') return I18n.t('history.missing');
  return String(err && err.message || err);
}

// The diff as rows of text. Nothing here is parsed as HTML.
function _renderDiff(preview, lines) {
  preview.textContent = '';
  if (!lines.some(line => line.kind !== 'same')) {
    preview.classList.remove('file-recovery-diff');
    preview.textContent = I18n.t('history.no_changes');
    return;
  }
  for (const line of lines) {
    const row = document.createElement('div');
    row.className = 'publish-diff-line' + (line.kind === 'add' ? ' is-add' : line.kind === 'del' ? ' is-del' : '');
    row.textContent = (line.kind === 'add' ? '+ ' : line.kind === 'del' ? '- ' : '  ') + line.text;
    preview.appendChild(row);
  }
}

// Pure: the diff of `old` against `new` as [{ kind, text }], the shape the
// backend's own diff has (`kind` is same, add or del). Null when the texts
// differ too much to compare here. Exposed for tests.
function _lineDiff(oldText, newText) {
  const a = _splitLines(String(oldText || ''));
  const b = _splitLines(String(newText || ''));
  // What the two share at the front and the back needs no comparing.
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const n = a.length - head - tail;
  const m = b.length - head - tail;
  if (n > DIFF_MAX_LINES || m > DIFF_MAX_LINES) return null;
  // Longest common subsequence of the two middles, from the end backwards.
  const width = m + 1;
  const table = new Uint16Array((n + 1) * width);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      table[i * width + j] = a[head + i] === b[head + j]
        ? table[(i + 1) * width + j + 1] + 1
        : Math.max(table[(i + 1) * width + j], table[i * width + j + 1]);
    }
  }
  const out = [];
  for (let i = 0; i < head; i++) out.push({ kind: 'same', text: a[i] });
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[head + i] === b[head + j]) {
      out.push({ kind: 'same', text: a[head + i] });
      i++;
      j++;
    } else if (table[(i + 1) * width + j] >= table[i * width + j + 1]) {
      out.push({ kind: 'del', text: a[head + i] });
      i++;
    } else {
      out.push({ kind: 'add', text: b[head + j] });
      j++;
    }
  }
  for (; i < n; i++) out.push({ kind: 'del', text: a[head + i] });
  for (; j < m; j++) out.push({ kind: 'add', text: b[head + j] });
  for (let k = tail; k > 0; k--) out.push({ kind: 'same', text: a[a.length - k] });
  return out;
}

// Pure. Lines as the backend's `str::lines` sees them: no text is no lines,
// and a trailing line break ends the last line rather than starting an empty
// one.
function _splitLines(text) {
  if (text === '') return [];
  const lines = text.split(/\r?\n/);
  if (lines.length > 1 && lines[lines.length - 1] === '') lines.pop();
  return lines;
}

// Put the selected version back as the file on disk. What is there now is
// kept in File Recovery first, by the backend.
async function _restoreSelected() {
  const version = _history.versions[_history.selectedIndex];
  const path = _history.path;
  if (!version || _isDeletion(version)) return;
  const restore = _recoveryModal().querySelector('[data-recovery="restore"]');
  restore.disabled = true;
  try {
    if (version.kind === 'local') await api.restoreFileSnapshot(path, version.raw.ts);
    else await api.syncRestore(path, { path: version.raw.path, dev: version.raw.dev, id: version.raw.id });
    showToast(I18n.t('history.restored'));
    _refreshOpenTabsFor(path);
    // Our own write is no watcher event, and the note may have been deleted.
    if (typeof reloadVaultTree === 'function') reloadVaultTree();
  } catch (err) {
    showToast(_versionErrorText(err));
  }
  // Read again: what is on disk and on the remote has moved.
  _history.armed = false;
  await _loadHistory(true);
}
