/* ═══════════════════════════════════════════════════════
   JASPER UI — periodic_sidebar.js
   Periodic Notes calendar sidebar ItemView (Daily, Weekly, Monthly, Quarterly).
   Shows quick-open buttons, a quarterly selector strip, and a month grid
   with clickable week numbers, month heading, and days, plus existing-note dots.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const ICON_CALENDAR = '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="18" rx="2"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/><rect x="7" y="14" width="3" height="3" rx="0.5"/></svg>';
  const _now = new Date();
  const _calState = { year: _now.getFullYear(), month: _now.getMonth() }; // month 0..11
  let _renderSeq = 0;

  function _existingSet(period, cfg) {
    if (typeof api === 'undefined' || typeof api.listPeriodicNotes !== 'function') {
      return Promise.resolve(new Set());
    }
    return api.listPeriodicNotes(period)
      .then(rows => {
        const out = new Set();
        for (const r of (Array.isArray(rows) ? rows : [])) {
          const d = r && r.date ? dtParseIso(r.date) : null;
          if (d) out.add(formatPeriodicPreview(period, cfg.format, d));
        }
        return out;
      })
      .catch(() => new Set());
  }

  function _usesLocaleWeek(fmt) {
    const stripped = String(fmt || '').replace(/\[[^\]]*\]/g, '');
    return /[wg]/.test(stripped) && !/[WG]/.test(stripped);
  }

  function _quarterDates(year) {
    return [0, 1, 2, 3].map(q => new Date(year, q * 3, 1));
  }

  async function _renderPeriodicSidebar(body, ctx) {
    const prefs = typeof dtPrefs === 'function' ? dtPrefs() : { locale: 'en', firstDay: 1 };
    const today = new Date();
    const todayIso = dtToIso(today, false);
    // _calState can move on during the awaits below: use one copy throughout,
    // and let only the newest render write.
    const { year, month } = _calState;
    const seq = ++_renderSeq;
    const viewDate = new Date(year, month, 1);

    const cfgs = {
      daily: getPeriodicConfig('daily'),
      weekly: getPeriodicConfig('weekly'),
      monthly: getPeriodicConfig('monthly'),
      quarterly: getPeriodicConfig('quarterly'),
    };
    const [dailySet, weeklySet, monthlySet, quarterlySet] = await Promise.all([
      _existingSet('daily', cfgs.daily),
      _existingSet('weekly', cfgs.weekly),
      _existingSet('monthly', cfgs.monthly),
      _existingSet('quarterly', cfgs.quarterly),
    ]);
    if (ctx && typeof ctx.isCurrent === 'function' && !ctx.isCurrent()) return;
    if (seq !== _renderSeq) return;

    const sets = { daily: dailySet, weekly: weeklySet, monthly: monthlySet, quarterly: quarterlySet };
    const quickDefs = [
      { period: 'daily',     key: 'periodic.today' },
      { period: 'weekly',    key: 'periodic.this_week' },
      { period: 'monthly',   key: 'periodic.this_month' },
      { period: 'quarterly', key: 'periodic.this_quarter' },
    ];
    const quickHtml = quickDefs.map(({ period, key }) => {
      const enabled = typeof isPeriodicEnabled === 'function' ? isPeriodicEnabled(period) : true;
      const label = I18n.t(key);
      const formatted = formatPeriodicPreview(period, cfgs[period].format, today);
      const hasNote = sets[period].has(formatted);
      return `<button type="button" class="periodic-quick-btn${enabled ? '' : ' is-disabled'}${hasNote ? ' has-note' : ''}" ` +
        `data-periodic-open="${period}" data-periodic-date="${todayIso}" ${enabled ? '' : 'disabled'}>` +
        `<span class="periodic-quick-label">${_escapeHtml(label)}</span>` +
        `<span class="periodic-quick-value">${_escapeHtml(formatted)}</span>` +
        `</button>`;
    }).join('');

    const qEnabled = typeof isPeriodicEnabled === 'function' ? isPeriodicEnabled('quarterly') : true;
    const activeQuarter = Math.floor(month / 3);
    const quartersHtml = _quarterDates(year).map((qd, idx) => {
      const qIso = dtToIso(qd, false);
      const label = formatPeriodicPreview('quarterly', cfgs.quarterly.format, qd);
      const hasNote = quarterlySet.has(label);
      const isView = idx === activeQuarter;
      return `<button type="button" class="periodic-quarter-btn${isView ? ' is-current' : ''}${hasNote ? ' has-note' : ''}" ` +
        `data-periodic-open="quarterly" data-periodic-date="${qIso}" title="${_escapeHtml(I18n.t('periodic.open_quarter'))}" ` +
        `${qEnabled ? '' : 'disabled'}>` +
        `<span>Q${idx + 1}</span>` +
        `<span class="periodic-sub-label">${_escapeHtml(label)}</span>` +
        `</button>`;
    }).join('');

    const monthTitle = new Intl.DateTimeFormat(prefs.locale, { month: 'long', year: 'numeric' }).format(viewDate);
    const monthIso = dtToIso(viewDate, false);
    const monthEnabled = typeof isPeriodicEnabled === 'function' ? isPeriodicEnabled('monthly') : true;
    const monthHasNote = monthlySet.has(formatPeriodicPreview('monthly', cfgs.monthly.format, viewDate));

    const heads = [`<th class="periodic-wk-col" title="${_escapeHtml(I18n.t('periodic.week_col'))}">${_escapeHtml(I18n.t('periodic.week_col'))}</th>`];
    for (let i = 0; i < 7; i++) {
      const wd = (prefs.firstDay + i) % 7;
      const d = new Date(2023, 0, 1 + wd);
      const short = new Intl.DateTimeFormat(prefs.locale, { weekday: 'narrow' }).format(d);
      heads.push(`<th scope="col">${_escapeHtml(short)}</th>`);
    }

    const lead = (viewDate.getDay() - prefs.firstDay + 7) % 7;
    const gridStart = new Date(year, month, 1 - lead);
    const weekEnabled = typeof isPeriodicEnabled === 'function' ? isPeriodicEnabled('weekly') : true;
    const dayEnabled = typeof isPeriodicEnabled === 'function' ? isPeriodicEnabled('daily') : true;
    const useLocaleW = _usesLocaleWeek(cfgs.weekly.format);

    const rows = [];
    for (let r = 0; r < 6; r++) {
      const rowStart = new Date(gridStart.getFullYear(), gridStart.getMonth(), gridStart.getDate() + r * 7);
      const weekAnchor = new Date(rowStart.getFullYear(), rowStart.getMonth(), rowStart.getDate() + 3);
      const weekIso = dtToIso(weekAnchor, false);
      const weekNum = useLocaleW ? dtLocaleWeek(weekAnchor, prefs.firstDay).week : dtIsoWeek(weekAnchor).week;
      const weekHas = weeklySet.has(formatPeriodicPreview('weekly', cfgs.weekly.format, weekAnchor));
      const cells = [
        `<td class="periodic-wk-cell">` +
        `<button type="button" class="periodic-wk-btn${weekHas ? ' has-note' : ''}" data-periodic-open="weekly" data-periodic-date="${weekIso}" ` +
        `title="${_escapeHtml(I18n.t('periodic.open_week'))}" ${weekEnabled ? '' : 'disabled'}>W${weekNum}</button></td>`,
      ];
      for (let c = 0; c < 7; c++) {
        const d = new Date(rowStart.getFullYear(), rowStart.getMonth(), rowStart.getDate() + c);
        const iso = dtToIso(d, false);
        const cls = ['periodic-day-btn'];
        if (d.getMonth() !== month) cls.push('is-outside');
        if (iso === todayIso) cls.push('is-today');
        if (dailySet.has(formatPeriodicPreview('daily', cfgs.daily.format, d))) cls.push('has-note');
        cells.push(
          `<td><button type="button" class="${cls.join(' ')}" data-periodic-open="daily" data-periodic-date="${iso}" ` +
          `title="${_escapeHtml(I18n.t('periodic.open_day'))}" ${dayEnabled ? '' : 'disabled'}>${d.getDate()}</button></td>`
        );
      }
      rows.push(`<tr>${cells.join('')}</tr>`);
    }

    body.innerHTML = `
      <div class="periodic-sidebar">
        <div class="periodic-quick-grid">${quickHtml}</div>
        <div class="periodic-quarter-strip">${quartersHtml}</div>
        <div class="periodic-cal-header">
          <button type="button" class="periodic-cal-nav" data-periodic-cal="prev" aria-label="${_escapeHtml(I18n.t('date_picker.prev_month'))}">&#8249;</button>
          <button type="button" class="periodic-cal-month${monthHasNote ? ' has-note' : ''}" data-periodic-open="monthly" data-periodic-date="${monthIso}" title="${_escapeHtml(I18n.t('periodic.open_month'))}" ${monthEnabled ? '' : 'disabled'}>${_escapeHtml(monthTitle)}</button>
          <div class="periodic-cal-nav-group">
            <button type="button" class="periodic-cal-today" data-periodic-cal="today">${_escapeHtml(I18n.t('periodic.today'))}</button>
            <button type="button" class="periodic-cal-nav" data-periodic-cal="next" aria-label="${_escapeHtml(I18n.t('date_picker.next_month'))}">&#8250;</button>
          </div>
        </div>
        <table class="periodic-cal-grid" role="grid" aria-label="${_escapeHtml(monthTitle)}">
          <thead><tr>${heads.join('')}</tr></thead>
          <tbody>${rows.join('')}</tbody>
        </table>
      </div>
    `;
  }

  function _bindPeriodicSidebarEvents() {
    document.addEventListener('click', e => {
      const container = e.target.closest && e.target.closest('#panel-periodic-notes .sidebar-view-body');
      if (!container) return;

      const navBtn = e.target.closest('[data-periodic-cal]');
      if (navBtn) {
        const act = navBtn.dataset.periodicCal;
        if (act === 'prev') {
          const d = new Date(_calState.year, _calState.month - 1, 1);
          _calState.year = d.getFullYear();
          _calState.month = d.getMonth();
        } else if (act === 'next') {
          const d = new Date(_calState.year, _calState.month + 1, 1);
          _calState.year = d.getFullYear();
          _calState.month = d.getMonth();
        } else if (act === 'today') {
          const now = new Date();
          _calState.year = now.getFullYear();
          _calState.month = now.getMonth();
        }
        _renderPeriodicSidebar(container, { isCurrent: () => true });
        return;
      }

      const openBtn = e.target.closest('[data-periodic-open]');
      if (openBtn && !openBtn.disabled && typeof openPeriodicNote === 'function') {
        openPeriodicNote(openBtn.dataset.periodicOpen, openBtn.dataset.periodicDate).then(() => {
          _renderPeriodicSidebar(container, { isCurrent: () => true });
        });
      }
    });
  }

  if (typeof registerSidebarView === 'function') {
    registerSidebarView({
      id: 'periodic-notes',
      titleKey: 'panel.periodic_notes',
      icon: ICON_CALENDAR,
      pluginId: 'periodic-notes',
      defaultSide: 'right',
      followsFile: false,
      render: _renderPeriodicSidebar,
    });
  }
  if (typeof document !== 'undefined') {
    _bindPeriodicSidebarEvents();
  }
  if (typeof window !== 'undefined') {
    window._periodicCalState = _calState;
    window._renderPeriodicSidebar = _renderPeriodicSidebar;
  }
})();
