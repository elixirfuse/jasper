/* ═══════════════════════════════════════════════════════
   JASPER UI — publish.js
   Jasper Publish core plugin gating, modal shell, section
   router, and quick publish/open entry points.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _pubState = {
  open: false,
  section: 'review',
  config: null,
  scan: null,
  diffItems: [],
  pendingPickedDir: null,
  editingSiteId: null,
  pendingActions: [],
  compareTarget: null,
  filterQuery: '',
  collapsed: new Map(), // review: section or section/folder -> collapsed by the user
  optionsDraft: null,   // { siteId, options }: unsaved options form while the nav screen is up
};

function isPublishEnabled() {
  return !!(state.corePluginStates && state.corePluginStates.publish);
}

function syncPublishPluginUi() {
  const btn = $('ribbon-publish-btn');
  if (btn) {
    btn.hidden = !isPublishEnabled();
  }
}

function _pubActiveSite() {
  if (!_pubState.config || !Array.isArray(_pubState.config.sites)) return null;
  const id = _pubState.config.activeSiteId;
  return _pubState.config.sites.find(s => s.id === id) || _pubState.config.sites[0] || null;
}

function _ensurePublishModalDom() {
  let overlay = $('publish-modal-overlay');
  if (overlay) return overlay;
  overlay = document.createElement('div');
  overlay.id = 'publish-modal-overlay';
  overlay.className = 'publish-overlay hidden';
  overlay.setAttribute('role', 'dialog');
  overlay.setAttribute('aria-modal', 'true');
  overlay.setAttribute('aria-labelledby', 'publish-modal-title');
  overlay.innerHTML = `
    <div class="publish-modal" id="publish-modal-dialog">
      <div class="publish-modal-header">
        <div class="publish-modal-title" id="publish-modal-title">${_escapeHtml(I18n.t('publish.title'))}</div>
        <button type="button" class="publish-close-btn" id="publish-modal-close" title="${_escapeHtml(I18n.t('generic.close'))}" aria-label="${_escapeHtml(I18n.t('generic.close'))}" data-i18n-title="generic.close" data-i18n-aria-label="generic.close">&times;</button>
      </div>
      <div class="publish-error-banner hidden" id="publish-error-banner"></div>
      <div class="publish-modal-body" id="publish-modal-body"></div>
    </div>
  `;
  document.body.appendChild(overlay);
  $('publish-modal-close').addEventListener('click', closePublishModal);
  overlay.addEventListener('click', e => {
    if (e.target === overlay) closePublishModal();
  });
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && _pubState.open) {
      closePublishModal();
    }
  });
  return overlay;
}

function _pubShowError(msg) {
  const el = $('publish-error-banner');
  if (!el) return;
  if (!msg) {
    el.textContent = '';
    el.classList.add('hidden');
    return;
  }
  el.textContent = msg;
  el.classList.remove('hidden');
}

function _pubSetTitle(title) {
  const el = $('publish-modal-title');
  if (el) el.textContent = title;
}

async function openPublishModal(initialSection) {
  if (!state.activeVaultId && VAULT.length === 0) {
    showToast(I18n.t('publish.no_vault'));
    return;
  }
  _ensurePublishModalDom();
  _pubState.open = true;
  _pubShowError('');
  $('publish-modal-overlay').classList.remove('hidden');
  const body = $('publish-modal-body');
  if (body) body.innerHTML = `<div class="publish-list-sub">${_escapeHtml(I18n.t('publish.loading'))}</div>`;

  try {
    _pubState.config = await api.publishGetConfig();
  } catch (err) {
    _pubShowError((err && err.message) || String(err));
    return;
  }

  const active = _pubActiveSite();
  const targetSection = initialSection || (!active || !active.outputDir ? 'sites' : 'review');
  await showPublishSection(targetSection);
}

function closePublishModal() {
  const overlay = $('publish-modal-overlay');
  if (overlay) overlay.classList.add('hidden');
  _pubState.open = false;
  _pubState.optionsDraft = null;
  _pubShowError('');
}

async function showPublishSection(section, extra) {
  _pubState.section = section;
  _pubShowError('');
  const dialog = $('publish-modal-dialog');
  if (dialog) dialog.classList.toggle('is-wide', section === 'compare' || section === 'options');

  if (section === 'sites') {
    _pubSetTitle(I18n.t('publish.manage_sites'));
    if (typeof _renderPublishSitesSection === 'function') _renderPublishSitesSection();
  } else if (section === 'review') {
    _pubSetTitle(I18n.t('publish.title'));
    if (typeof _renderPublishReviewSection === 'function') await _renderPublishReviewSection();
  } else if (section === 'options') {
    _pubSetTitle(I18n.t('publish.site_options'));
    if (typeof _renderPublishOptionsSection === 'function') _renderPublishOptionsSection();
  } else if (section === 'filters') {
    _pubSetTitle(I18n.t('publish.manage_filters'));
    if (typeof _renderPublishFiltersSection === 'function') _renderPublishFiltersSection();
  } else if (section === 'nav') {
    _pubSetTitle(I18n.t('publish.customize_navigation'));
    if (typeof _renderPublishNavSection === 'function') await _renderPublishNavSection();
  } else if (section === 'compare') {
    _pubSetTitle(I18n.t('publish.compare_with_live'));
    if (typeof _renderPublishCompareSection === 'function') await _renderPublishCompareSection(extra);
  } else if (section === 'progress') {
    _pubSetTitle(I18n.t('publish.upload_changes'));
    if (typeof _renderPublishProgressSection === 'function') await _renderPublishProgressSection(extra);
  }
}

async function publishCurrentFile(relPath) {
  const targetPath = relPath || _activePublishFilePath();
  if (!targetPath) {
    showToast(I18n.t('publish.no_active_file'));
    return;
  }
  _ensurePublishModalDom();
  _pubState.open = true;
  $('publish-modal-overlay').classList.remove('hidden');
  try {
    _pubState.config = await api.publishGetConfig();
  } catch (err) {
    _pubShowError((err && err.message) || String(err));
    return;
  }
  const active = _pubActiveSite();
  if (!active || !active.outputDir) {
    await showPublishSection('sites');
    return;
  }
  await showPublishSection('progress', [{ path: targetPath, action: 'publish' }]);
}

async function openCurrentFileInPublishedSite(relPath) {
  const targetPath = relPath || _activePublishFilePath();
  try {
    await api.publishOpenPreview(null, targetPath || null);
  } catch (err) {
    showToast((err && err.message) || I18n.t('publish.open_failed'));
  }
}

function _activePublishFilePath() {
  if (typeof _activeLeaf !== 'function') return null;
  const leaf = _activeLeaf();
  if (!leaf) return null;
  const tab = (leaf.tabs || []).find(t => t.id === leaf.activeTabId);
  return (tab && tab.path) || null;
}
