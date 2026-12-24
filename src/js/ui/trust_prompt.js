/* ═══════════════════════════════════════════════════════
   JASPER UI — js/ui/trust_prompt.js
   Isolated plugin permissions review window.
   Strict DOM construction (textContent only — never innerHTML
   with plugin-supplied or scanned strings).
   ═══════════════════════════════════════════════════════ */
(function () {
  'use strict';

  const BUILTIN_THEMES = new Set(['jasper', 'slate', 'obsidian', 'shadcn']);
  const HEX_COLOR_RE = /^#[0-9a-fA-F]{3,8}$/;
  const ALLOWED_ICONS = new Set([
    'terminal',
    'shield-alert',
    'shield',
    'globe-lock',
    'server',
    'globe',
    'cpu',
    'code-2',
    'folder-open',
    'key-round',
    'package',
    'monitor',
    'refresh-cw',
    'info',
    'fingerprint',
    'chevron-right',
  ]);
  const INLINE_CHIP_LIMIT = 5;

  const SEVERITY_LABEL = {
    high: 'High risk',
    medium: 'Caution',
    low: 'Info',
  };

  let _token = '';
  let _submitted = false;
  let _schemeMql = null;
  let _schemeListener = null;

  function _iconEl(name, size) {
    const safeName = ALLOWED_ICONS.has(name) ? name : 'shield';
    const lucide = window.__jasperLucideIcons;
    const inner = lucide && Object.prototype.hasOwnProperty.call(lucide, safeName)
      ? lucide[safeName]
      : '';
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('width', String(size || 16));
    svg.setAttribute('height', String(size || 16));
    svg.setAttribute('fill', 'none');
    svg.setAttribute('stroke', 'currentColor');
    svg.setAttribute('stroke-width', '2');
    svg.setAttribute('stroke-linecap', 'round');
    svg.setAttribute('stroke-linejoin', 'round');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('class', 'svg-icon lucide-' + safeName);
    if (inner) {
      svg.innerHTML = inner;
    }
    return svg;
  }

  function _applySchemeClass(isDark) {
    const root = document.documentElement;
    root.classList.toggle('theme-dark', isDark);
    root.classList.toggle('theme-light', !isDark);
  }

  function applyTheme(payload) {
    const root = document.documentElement;
    const theme = BUILTIN_THEMES.has(payload.css_theme) ? payload.css_theme : 'jasper';
    root.dataset.theme = theme;

    if (_schemeMql && _schemeListener) {
      _schemeMql.removeEventListener('change', _schemeListener);
      _schemeMql = null;
      _schemeListener = null;
    }

    const mode = payload.theme_mode || 'system';
    if (mode === 'light') {
      _applySchemeClass(false);
    } else if (mode === 'dark') {
      _applySchemeClass(true);
    } else if (window.matchMedia) {
      _schemeMql = window.matchMedia('(prefers-color-scheme: dark)');
      _applySchemeClass(_schemeMql.matches);
      _schemeListener = (ev) => _applySchemeClass(ev.matches);
      _schemeMql.addEventListener('change', _schemeListener);
    } else {
      _applySchemeClass(true);
    }

    if (typeof payload.accent_color === 'string' && HEX_COLOR_RE.test(payload.accent_color)) {
      root.style.setProperty('--accent', payload.accent_color);
    } else {
      root.style.removeProperty('--accent');
    }
  }

  function _buildChip(text, isMore) {
    const span = document.createElement('span');
    span.className = isMore ? 'tp-chip tp-chip-more' : 'tp-chip';
    span.textContent = text;
    return span;
  }

  function _buildCard(item) {
    const li = document.createElement('li');
    const sev = item.severity === 'high' || item.severity === 'medium' ? item.severity : 'low';
    li.className = 'tp-card';
    li.dataset.severity = sev;
    li.dataset.permissionId = item.id || '';
    if (item.full_access === true) li.dataset.fullAccess = 'true';

    const iconWrap = document.createElement('div');
    iconWrap.className = 'tp-card-icon';
    iconWrap.setAttribute('aria-hidden', 'true');
    iconWrap.appendChild(_iconEl(item.icon, 16));
    li.appendChild(iconWrap);

    const content = document.createElement('div');
    content.className = 'tp-card-content';

    const head = document.createElement('div');
    head.className = 'tp-card-head';

    const title = document.createElement('h3');
    title.className = 'tp-card-title';
    title.textContent = item.title || 'Permission';
    head.appendChild(title);

    const badge = document.createElement('span');
    badge.className = 'tp-card-badge';
    badge.textContent = SEVERITY_LABEL[sev] || 'Info';
    head.appendChild(badge);
    content.appendChild(head);

    if (item.full_access === true) {
      const alert = document.createElement('strong');
      alert.className = 'tp-card-alert';
      alert.textContent = 'Gives full access to your computer';
      content.appendChild(alert);
    }

    if (item.summary) {
      const summary = document.createElement('p');
      summary.className = 'tp-card-summary';
      summary.textContent = item.summary;
      content.appendChild(summary);
    }

    const details = Array.isArray(item.details) ? item.details : [];
    const moreCount = Number(item.more_count) || 0;
    if (details.length > 0 || moreCount > 0) {
      const visible = details.slice(0, INLINE_CHIP_LIMIT);
      const hidden = details.slice(INLINE_CHIP_LIMIT);

      const chipRow = document.createElement('div');
      chipRow.className = 'tp-chips';
      for (const d of visible) {
        chipRow.appendChild(_buildChip(d, false));
      }
      if (hidden.length === 0 && moreCount > 0) {
        chipRow.appendChild(_buildChip(`+${moreCount} more`, true));
      }
      content.appendChild(chipRow);

      if (hidden.length > 0) {
        const disclosure = document.createElement('details');
        disclosure.className = 'tp-more-details';
        const summary = document.createElement('summary');
        summary.appendChild(_iconEl('chevron-right', 14));
        const label = document.createElement('span');
        label.textContent = `Show ${hidden.length + moreCount} more`;
        summary.appendChild(label);
        disclosure.appendChild(summary);

        const moreRow = document.createElement('div');
        moreRow.className = 'tp-chips';
        for (const d of hidden) {
          moreRow.appendChild(_buildChip(d, false));
        }
        if (moreCount > 0) {
          moreRow.appendChild(_buildChip(`+${moreCount} more`, true));
        }
        disclosure.appendChild(moreRow);
        content.appendChild(disclosure);
      }
    }

    if (item.note) {
      const note = document.createElement('p');
      note.className = 'tp-card-note';
      note.appendChild(_iconEl('info', 14));
      const noteText = document.createElement('span');
      noteText.textContent = item.note;
      note.appendChild(noteText);
      content.appendChild(note);
    }

    li.appendChild(content);
    return li;
  }

  function render(payload) {
    applyTheme(payload);
    _token = payload.token || '';
    const risk = payload.risk_level === 'high' || payload.risk_level === 'medium'
      ? payload.risk_level
      : 'low';
    document.body.dataset.risk = risk;

    const headerIcon = document.getElementById('tp-header-icon');
    headerIcon.textContent = '';
    headerIcon.appendChild(_iconEl(risk === 'high' ? 'shield-alert' : 'shield', 20));

    const titleEl = document.getElementById('tp-title');
    const name = payload.plugin_name || payload.plugin_id || 'this plugin';
    titleEl.textContent = payload.changed ? `Update ${name}?` : `Trust ${name}?`;

    const riskPill = document.getElementById('tp-risk-pill');
    riskPill.dataset.severity = risk;
    riskPill.textContent = SEVERITY_LABEL[risk];
    riskPill.hidden = false;

    const metaEl = document.getElementById('tp-meta');
    metaEl.textContent = '';
    const addMetaPart = (text, asCode) => {
      if (metaEl.childNodes.length > 0) {
        const sep = document.createElement('span');
        sep.className = 'tp-meta-sep';
        sep.textContent = '·';
        sep.setAttribute('aria-hidden', 'true');
        metaEl.appendChild(sep);
      }
      if (asCode) {
        const code = document.createElement('code');
        code.textContent = text;
        metaEl.appendChild(code);
      } else {
        const span = document.createElement('span');
        span.textContent = text;
        metaEl.appendChild(span);
      }
    };
    if (payload.plugin_author) addMetaPart(`by ${payload.plugin_author}`, false);
    if (payload.plugin_version) addMetaPart(`v${payload.plugin_version}`, false);
    if (payload.plugin_id) addMetaPart(payload.plugin_id, true);
    if (payload.vault_path) addMetaPart(payload.vault_path, true);
    if (payload.code_hash_short) addMetaPart(`${payload.code_hash_short}…`, true);

    const changedBanner = document.getElementById('tp-changed-banner');
    const sameCode = payload.permissions_changed === true && payload.code_changed === false;
    if (payload.changed) {
      const iconWrap = document.getElementById('tp-changed-icon');
      iconWrap.textContent = '';
      iconWrap.appendChild(_iconEl('refresh-cw', 16));
      document.getElementById('tp-changed-heading').textContent = sameCode
        ? "This plugin's permissions changed"
        : payload.permissions_changed
          ? "This plugin's code and permissions changed"
          : "This plugin's code changed";
      const detailEl = document.getElementById('tp-changed-detail');
      if (sameCode) detailEl.textContent = 'Its code is the version you already trusted.';
      else detailEl.textContent = payload.prev_hash_short
        ? `${payload.prev_hash_short}… → ${payload.code_hash_short}…`
        : `New hash: ${payload.code_hash_short}…`;
      changedBanner.hidden = false;
    } else {
      changedBanner.hidden = true;
    }

    const perms = Array.isArray(payload.permissions) ? payload.permissions : [];
    const sectionTitle = document.getElementById('tp-section-title');
    sectionTitle.textContent = perms.length === 1
      ? '1 permission requires your review'
      : `${perms.length} permissions require your review`;

    const listEl = document.getElementById('tp-list');
    listEl.textContent = '';
    for (const item of perms) {
      listEl.appendChild(_buildCard(item));
    }

    const trustBtn = document.getElementById('tp-trust');
    trustBtn.textContent = sameCode ? 'Approve Permissions' : payload.changed ? 'Trust New Version' : 'Trust & Enable';
    trustBtn.classList.toggle('tp-btn-high-risk', risk === 'high');

    const cancelBtn = document.getElementById('tp-cancel');
    cancelBtn.focus();
  }

  function _invoke() {
    return window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke;
  }

  async function _submit(approved) {
    if (_submitted) return;
    _submitted = true;
    const cancelBtn = document.getElementById('tp-cancel');
    const trustBtn = document.getElementById('tp-trust');
    if (cancelBtn) cancelBtn.disabled = true;
    if (trustBtn) trustBtn.disabled = true;
    const invoke = _invoke();
    if (invoke) {
      try {
        await invoke('resolve_plugin_trust_prompt', { token: _token, approved: Boolean(approved) });
      } catch (err) {
        console.error('[trust_prompt] resolve failed:', err);
      }
    }
  }

  function _bindControls() {
    const cancelBtn = document.getElementById('tp-cancel');
    const trustBtn = document.getElementById('tp-trust');
    if (cancelBtn) {
      cancelBtn.addEventListener('click', () => _submit(false));
    }
    if (trustBtn) {
      trustBtn.addEventListener('click', () => _submit(true));
    }
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        _submit(false);
      }
    });
  }

  async function init() {
    _submitted = false;
    _bindControls();
    const invoke = _invoke();
    if (!invoke) return;
    try {
      const payload = await invoke('get_plugin_trust_prompt');
      render(payload);
      window.requestAnimationFrame(() => {
        const header = document.getElementById('tp-header');
        const body = document.getElementById('tp-body');
        const footer = document.getElementById('tp-footer');
        const h = (header ? header.offsetHeight : 0)
          + (body ? body.scrollHeight : 0)
          + (footer ? footer.offsetHeight : 0)
          + 4;
        invoke('ready_plugin_trust_prompt', { token: _token, height: h }).catch(() => {});
      });
    } catch (err) {
      console.error('[trust_prompt] load failed:', err);
    }
  }

  window.__jasperTrustPrompt = { render, applyTheme, init };

  if (!window.__JASPER_TRUST_PROMPT_MANUAL__) {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', () => {
        if (_invoke()) init();
      });
    } else if (_invoke()) {
      init();
    }
  }
})();
