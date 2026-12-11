/* ═══════════════════════════════════════════════════════
   JASPER UI — periodic_notes.js
   Periodic Notes (daily, weekly, monthly, quarterly): config helpers,
   format validation/preview, open-or-create (with per-period template and
   folder creation), and previous/next periodic note navigation.
   ═══════════════════════════════════════════════════════ */

'use strict';

const PERIODIC_CADENCES = ['daily', 'weekly', 'monthly', 'quarterly'];

const PERIODIC_DEFAULTS = {
  daily:     'YYYY-MM-DD',
  weekly:    'GGGG-[W]WW',
  monthly:   'YYYY-MM',
  quarterly: 'YYYY-[Q]Q',
};

function getPeriodicConfig(period) {
  const p = PERIODIC_CADENCES.includes(period) ? period : 'daily';
  const cfg = (typeof state !== 'undefined' && state && state.vaultConfig) || {};
  const enabledKey = `periodic_${p}_enabled`;
  const formatKey = `periodic_${p}_format`;
  const folderKey = `periodic_${p}_folder`;
  const templateKey = `periodic_${p}_template`;
  const rawFmt = typeof cfg[formatKey] === 'string' ? cfg[formatKey].trim() : '';
  return {
    enabled: cfg[enabledKey] !== false,
    format: rawFmt && !validatePeriodicFormat(rawFmt) ? rawFmt : PERIODIC_DEFAULTS[p],
    folder: typeof cfg[folderKey] === 'string' ? cfg[folderKey].trim().replace(/^\/+|\/+$/g, '') : '',
    template: typeof cfg[templateKey] === 'string' ? cfg[templateKey].trim() : '',
  };
}

function isPeriodicEnabled(period) {
  const states = (typeof state !== 'undefined' && state && state.corePluginStates) || null;
  if (states) {
    if (period === 'daily' && states['daily-notes'] === false) return false;
    if (period !== 'daily' && states['periodic-notes'] === false) return false;
  }
  return getPeriodicConfig(period).enabled !== false;
}

// Mirror of Rust `periodic_notes::is_valid_periodic_format`. Returns '' or an error string.
function validatePeriodicFormat(fmt) {
  const s = typeof fmt === 'string' ? fmt.trim() : '';
  if (!s || s.length > 64) {
    return (typeof I18n !== 'undefined' && I18n.t('settings.periodic.format_invalid')) || 'Invalid format';
  }
  if (/[\u0000-\u001f\u007f]/.test(s) || s.startsWith('/') || s.endsWith('/') ||
      s.includes('\\') || s.includes('..') || s.includes('//') || /[:*?"<>|]/.test(s)) {
    return (typeof I18n !== 'undefined' && I18n.t('settings.periodic.format_invalid')) || 'Invalid format';
  }
  return '';
}

// Month/weekday names in periodic file names are always English (en-US, so
// `MMM` is "Sep" not en-GB "Sept"), matching Rust's periodic_notes/format.rs
// tables. A synced vault must get the same file name for the same day on
// every device and from the CLI, whatever each one's UI language is.
const PERIODIC_NAME_LOCALE = 'en-US';

function formatPeriodicPreview(period, fmt, date) {
  const d = date instanceof Date ? date : new Date();
  const useFmt = (typeof fmt === 'string' && !validatePeriodicFormat(fmt))
    ? fmt.trim()
    : (PERIODIC_DEFAULTS[period] || 'YYYY-MM-DD');
  const prefs = typeof dtPrefs === 'function' ? dtPrefs() : { firstDay: 1 };
  return dtFormat(d, useFmt, PERIODIC_NAME_LOCALE, prefs.firstDay);
}

// Tell Rust which weekday the locale starts on, so `first_day_of_week: auto`
// names weeks (`ww`/`gggg`) the same in Rust-created notes, the CLI and this
// preview. Locale week data only exists here (Intl). Best effort: on failure
// Rust keeps its Monday default.
function syncPeriodicWeekStart() {
  if (typeof api === 'undefined' || typeof api.setLocaleFirstDay !== 'function') return;
  if (typeof dtPrefs !== 'function') return;
  try {
    const p = api.setLocaleFirstDay(dtPrefs().firstDay);
    if (p && typeof p.catch === 'function') p.catch(() => {});
  } catch (_) { /* outside Tauri */ }
}

function _resolvePeriodicDateArg(dateOrIso) {
  if (dateOrIso instanceof Date && !Number.isNaN(dateOrIso.getTime())) return dateOrIso;
  if (typeof dateOrIso === 'string' && dateOrIso.trim()) {
    const parsed = typeof dtParseIso === 'function' ? dtParseIso(dateOrIso.trim()) : null;
    if (parsed) return parsed;
  }
  return new Date();
}

function _localTimeHms(d) {
  const p2 = n => String(n).padStart(2, '0');
  return `${p2(d.getHours())}:${p2(d.getMinutes())}:${p2(d.getSeconds())}`;
}

function _periodicRelAndTitle(period, date) {
  const cfg = getPeriodicConfig(period);
  const stem = formatPeriodicPreview(period, cfg.format, date).trim();
  const relPath = cfg.folder ? `${cfg.folder}/${stem}.md` : `${stem}.md`;
  const title = stem.includes('/') ? stem.slice(stem.lastIndexOf('/') + 1) : stem;
  return { relPath, title, cfg };
}

async function _syncTreeAfterPeriodicCreate(relPath) {
  if (relPath.includes('/') && typeof reloadVaultTree === 'function') {
    await reloadVaultTree();
  } else if (Array.isArray(VAULT) && !VAULT.some(n => n.type === 'file' && n.rel_path === relPath)) {
    const name = relPath.includes('/') ? relPath.slice(relPath.lastIndexOf('/') + 1) : relPath;
    VAULT.push({ type: 'file', name, depth: 0, rel_path: relPath });
    if (typeof renderFileTree === 'function') renderFileTree();
  }
}

async function _fallbackOpenPeriodicNote(period, date) {
  const { relPath, title, cfg } = _periodicRelAndTitle(period, date);
  let contents = '';
  let templateWarning = null;
  if (cfg.template) {
    try {
      const exp = await api.expandTemplate(cfg.template, title, true);
      contents = exp && typeof exp.body === 'string' ? exp.body : '';
    } catch (_) {
      templateWarning = cfg.template;
    }
  }
  const parts = relPath.split('/').slice(0, -1);
  let acc = '';
  for (const part of parts) {
    acc = acc ? `${acc}/${part}` : part;
    try { await api.createFolder(acc); } catch (e) { if (!e || e.code !== 'AlreadyExists') break; }
  }
  let created = false;
  try {
    const node = await api.createNote(relPath, contents);
    const actualRel = (node && node.rel_path) || relPath;
    await _syncTreeAfterPeriodicCreate(actualRel);
    openFileInEditor(title, actualRel);
    created = true;
  } catch (e) {
    if (e && e.code === 'AlreadyExists') {
      openFileInEditor(title, relPath);
    } else {
      showToast(I18n.t('periodic.create_failed', { message: (e && (e.message || e.code)) || e }));
      return null;
    }
  }
  if (created && templateWarning) {
    showToast(I18n.t('periodic.template_missing', { path: templateWarning }));
  } else if (created) {
    showToast(I18n.t('periodic.created', { name: `${title}.md` }));
  }
  if (created && typeof scheduleSidebarViewsRefresh === 'function') scheduleSidebarViewsRefresh();
  return { rel_path: relPath, title, created, template_warning: templateWarning };
}

async function openPeriodicNote(period, dateOrIso) {
  const p = PERIODIC_CADENCES.includes(period) ? period : 'daily';
  if (!isPeriodicEnabled(p)) {
    showToast(I18n.t('periodic.disabled', { period: I18n.t(`periodic.${p}`) }));
    return null;
  }
  const d = _resolvePeriodicDateArg(dateOrIso);
  const dateIso = dtToIso(d, false);
  const timeStr = _localTimeHms(new Date());

  if (typeof api.openOrCreatePeriodicNote === 'function') {
    try {
      const res = await api.openOrCreatePeriodicNote(p, dateIso, timeStr);
      if (res && res.created) {
        await _syncTreeAfterPeriodicCreate(res.rel_path);
      }
      openFileInEditor(res.title, res.rel_path);
      if (res && res.created) {
        if (res.template_warning) {
          showToast(I18n.t('periodic.template_missing', { path: res.template_warning }));
        } else {
          showToast(I18n.t('periodic.created', { name: `${res.title}.md` }));
        }
        if (typeof scheduleSidebarViewsRefresh === 'function') scheduleSidebarViewsRefresh();
      }
      return res;
    } catch (err) {
      // Fall back to createNote only if the command is absent (e.g. headless stub).
      if (err && err.code && err.code !== 'UnknownCommand') {
        showToast(`${(err && (err.message || err.code)) || err}`);
        return null;
      }
    }
  }
  return _fallbackOpenPeriodicNote(p, d);
}

async function navigatePeriodicNote(direction, periodOpt = 'auto') {
  const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (!tab || tab.type !== 'md' || !tab.path) {
    showToast(I18n.t('periodic.not_in_periodic_note'));
    return null;
  }
  try {
    const target = await api.navigatePeriodicNote(periodOpt || 'auto', tab.path, direction, true);
    if (!target) {
      showToast(I18n.t(direction === 'next' ? 'periodic.no_next' : 'periodic.no_previous'));
      return null;
    }
    openFileInEditor(displayName(target), target);
    return target;
  } catch (err) {
    showToast(`${(err && (err.message || err.code)) || err}`);
    return null;
  }
}
