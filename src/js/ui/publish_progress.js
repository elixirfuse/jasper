/* ═══════════════════════════════════════════════════════
   JASPER UI — publish_progress.js
   Sequential cancellable publish/unpublish progress queue
   listening to Tauri `publish://progress` events.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _pubProgressUnlisten = null;

async function _renderPublishProgressSection(actions) {
  const body = $('publish-modal-body');
  const site = _pubActiveSite();
  if (!body || !site) return;

  const list = Array.isArray(actions) ? actions : [];
  const rowsByPath = new Map();

  body.innerHTML = `
    <div class="publish-sections" id="pub-progress-list"></div>
    <div class="publish-preview-bar hidden" id="pub-progress-done-bar">
      <span class="publish-list-sub">${_escapeHtml(I18n.t('publish.publish_complete'))}</span>
      <div class="publish-toolbar-btns">
        <button type="button" class="publish-icon-btn mod-cta" id="pub-prog-open-live">${_escapeHtml(I18n.t('publish.open_live'))}</button>
        <button type="button" class="publish-icon-btn" id="pub-prog-open-folder">${_escapeHtml(I18n.t('publish.open_output_folder'))}</button>
      </div>
    </div>
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn" id="pub-prog-back">${_escapeHtml(I18n.t('publish.back'))}</button>
      <button type="button" class="publish-icon-btn mod-danger" id="pub-prog-stop">${_escapeHtml(I18n.t('publish.stop'))}</button>
    </div>
  `;

  const container = $('pub-progress-list');
  for (const item of list) {
    const row = document.createElement('div');
    row.className = 'publish-list-item';
    const initialStatus = item.action === 'delete'
      ? I18n.t('publish.status_to_delete')
      : I18n.t('publish.status_to_publish');
    row.innerHTML = `
      <span class="publish-tree-name">${_escapeHtml(item.path)}</span>
      <span class="publish-flair" data-flair>${_escapeHtml(initialStatus)}</span>
    `;
    container.appendChild(row);
    rowsByPath.set(item.path, row.querySelector('[data-flair]'));
  }

  let running = true;
  const stopBtn = $('pub-prog-stop');
  const finishUi = () => {
    running = false;
    if (stopBtn) {
      stopBtn.textContent = I18n.t('publish.done');
      stopBtn.classList.remove('mod-danger');
      stopBtn.classList.add('mod-cta');
    }
  };

  stopBtn?.addEventListener('click', () => {
    if (running) {
      api.publishCancel().catch(() => {});
    } else {
      closePublishModal();
    }
  });
  $('pub-prog-back')?.addEventListener('click', () => {
    if (running) api.publishCancel().catch(() => {});
    showPublishSection('review');
  });
  $('pub-prog-open-live')?.addEventListener('click', () => api.publishOpenPreview(site.id, null).catch(e => _pubShowError(e.message || String(e))));
  $('pub-prog-open-folder')?.addEventListener('click', () => api.publishOpenOutputFolder(site.id).catch(e => _pubShowError(e.message || String(e))));

  if (typeof _pubProgressUnlisten === 'function') {
    _pubProgressUnlisten();
    _pubProgressUnlisten = null;
  }

  _pubProgressUnlisten = await api.listenPublishProgress(ev => {
    if (!ev) return;
    if (ev.status === 'complete') {
      finishUi();
      return;
    }
    const flair = rowsByPath.get(ev.path);
    if (!flair) return;
    const labelMap = {
      uploading: I18n.t('publish.status_uploading'),
      published: I18n.t('publish.status_published'),
      deleted: I18n.t('publish.status_deleted'),
      failed: I18n.t('publish.status_failed'),
      cancelled: I18n.t('publish.status_cancelled'),
    };
    flair.textContent = labelMap[ev.status] || ev.status;
    flair.className = 'publish-flair' +
      (ev.status === 'published' ? ' is-new' : ev.status === 'failed' ? ' is-deleted' : '');
  });

  try {
    const res = await api.publishApplyChanges(site.id, list);
    // A stop and files that failed also end without an error (and with a
    // 'complete' event). The rows say which; "complete" would be wrong.
    if (res && !res.cancelled && !(res.failed || []).length) {
      $('pub-progress-done-bar')?.classList.remove('hidden');
    }
  } catch (err) {
    _pubShowError((err && err.message) || String(err));
  } finally {
    if (typeof _pubProgressUnlisten === 'function') {
      _pubProgressUnlisten();
      _pubProgressUnlisten = null;
    }
    finishUi();
  }
}
