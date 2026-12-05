/* ═══════════════════════════════════════════════════════
   JASPER UI — date_picker.js
   Calendar / time popup for date & datetime properties (Obsidian 1.16
   parity). One popup at a time (it is a transient anchored dialog like the
   tooltip, not per-leaf view state). Depends on date_fmt.js (dtPrefs,
   dtParseIso, dtToIso, dtFormat, dtDayPeriod) and I18n.

   openDatePicker({ anchor, value, kind: 'date'|'datetime', onCommit })
     onCommit(isoString)  — a day was chosen (Enter/click), or Today
     onCommit('')         — Clear
   Escape / outside click closes without committing.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _dp = null; // { el, anchor, kind, view: Date (1st of month), focus: Date, onCommit, onDocDown }

function closeDatePicker(restoreFocus) {
  if (!_dp) return;
  const { el, anchor, onDocDown } = _dp;
  document.removeEventListener('mousedown', onDocDown, true);
  el.remove();
  _dp = null;
  if (restoreFocus && anchor && anchor.isConnected) anchor.focus();
}

function openDatePicker({ anchor, value, kind, onCommit }) {
  closeDatePicker(false);
  const parsed = dtParseIso(value);
  const now = new Date();
  const focus = parsed ? new Date(parsed) : new Date(now.getFullYear(), now.getMonth(), now.getDate(), now.getHours(), now.getMinutes());
  const el = document.createElement('div');
  el.className = 'date-picker';
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'false');
  el.setAttribute('aria-label', I18n.t(kind === 'datetime' ? 'date_picker.label_datetime' : 'date_picker.label'));
  el.dataset.kind = kind;
  _dp = {
    el, anchor, kind, onCommit,
    selected: parsed ? dtToIso(parsed, false) : null,
    focus,
    view: new Date(focus.getFullYear(), focus.getMonth(), 1),
    onDocDown: (e) => { if (_dp && !_dp.el.contains(e.target) && e.target !== _dp.anchor) closeDatePicker(false); },
  };
  el.addEventListener('keydown', _dpKeydown);
  el.addEventListener('click', _dpClick);
  document.body.appendChild(el);
  _dpRender();
  _dpPosition();
  document.addEventListener('mousedown', _dp.onDocDown, true);
  _dpFocusDay();
}

function _dpRender() {
  const { el, kind, view, focus, selected } = _dp;
  const p = dtPrefs();
  const esc = typeof _escapeHtml === 'function' ? _escapeHtml : (s => String(s));
  const title = new Intl.DateTimeFormat(p.locale, { month: 'long', year: 'numeric' }).format(view);
  const todayIso = dtToIso(new Date(), false);
  const focusIso = dtToIso(focus, false);
  // Weekday header in first-day order. 2023-01-01 was a Sunday.
  const heads = [];
  for (let i = 0; i < 7; i++) {
    const wd = (p.firstDay + i) % 7;
    const d = new Date(2023, 0, 1 + wd);
    const short = new Intl.DateTimeFormat(p.locale, { weekday: 'short' }).format(d);
    const long = new Intl.DateTimeFormat(p.locale, { weekday: 'long' }).format(d);
    heads.push(`<th role="columnheader" scope="col" data-weekday="${wd}" abbr="${esc(long)}"><span aria-hidden="true">${esc(short)}</span><span class="sr-only">${esc(long)}</span></th>`);
  }
  // Grid starts on the firstDay on/before the 1st; always 6 rows.
  const lead = (view.getDay() - p.firstDay + 7) % 7;
  const start = new Date(view.getFullYear(), view.getMonth(), 1 - lead);
  const fullFmt = new Intl.DateTimeFormat(p.locale, { dateStyle: 'full' });
  const rows = [];
  for (let r = 0; r < 6; r++) {
    const cells = [];
    for (let c = 0; c < 7; c++) {
      const d = new Date(start.getFullYear(), start.getMonth(), start.getDate() + r * 7 + c);
      const iso = dtToIso(d, false);
      const cls = ['dp-day'];
      if (d.getMonth() !== view.getMonth()) cls.push('dp-outside');
      if (iso === todayIso) cls.push('dp-today');
      if (iso === selected) cls.push('dp-selected');
      cells.push(
        `<td role="gridcell" class="${cls.join(' ')}" data-date="${iso}" tabindex="${iso === focusIso ? 0 : -1}" ` +
        `aria-selected="${iso === selected}"${iso === todayIso ? ' aria-current="date"' : ''} ` +
        `aria-label="${esc(fullFmt.format(d))}">${d.getDate()}</td>`,
      );
    }
    rows.push(`<tr>${cells.join('')}</tr>`);
  }
  let time = '';
  if (kind === 'datetime') {
    const h = focus.getHours();
    const hv = p.hour12 ? (h % 12 === 0 ? 12 : h % 12) : h;
    const ampm = p.hour12
      ? `<select class="dp-ampm" aria-label="${esc(I18n.t('date_picker.am_pm'))}">` +
        `<option value="am"${h < 12 ? ' selected' : ''}>${esc(dtDayPeriod(new Date(2023, 0, 1, 9), p.locale))}</option>` +
        `<option value="pm"${h >= 12 ? ' selected' : ''}>${esc(dtDayPeriod(new Date(2023, 0, 1, 21), p.locale))}</option></select>`
      : '';
    time =
      `<div class="dp-time" role="group" aria-label="${esc(I18n.t('date_picker.time'))}">` +
      `<input class="dp-hour" type="number" inputmode="numeric" min="${p.hour12 ? 1 : 0}" max="${p.hour12 ? 12 : 23}" value="${String(hv).padStart(2, '0')}" aria-label="${esc(I18n.t('date_picker.hour'))}" />` +
      `<span aria-hidden="true">:</span>` +
      `<input class="dp-minute" type="number" inputmode="numeric" min="0" max="59" value="${String(focus.getMinutes()).padStart(2, '0')}" aria-label="${esc(I18n.t('date_picker.minute'))}" />` +
      `${ampm}</div>`;
  }
  el.innerHTML =
    `<div class="dp-header">` +
    `<button type="button" class="dp-nav dp-prev" data-dp="prev" aria-label="${esc(I18n.t('date_picker.prev_month'))}">&#8249;</button>` +
    `<div class="dp-title" aria-live="polite">${esc(title)}</div>` +
    `<button type="button" class="dp-nav dp-next" data-dp="next" aria-label="${esc(I18n.t('date_picker.next_month'))}">&#8250;</button>` +
    `</div>` +
    `<table class="dp-grid" role="grid" aria-label="${esc(title)}"><thead><tr>${heads.join('')}</tr></thead><tbody>${rows.join('')}</tbody></table>` +
    time +
    `<div class="dp-footer">` +
    `<button type="button" class="dp-btn" data-dp="today">${esc(I18n.t('date_picker.today'))}</button>` +
    `<button type="button" class="dp-btn" data-dp="clear">${esc(I18n.t('date_picker.clear'))}</button>` +
    `</div>`;
}

function _dpPosition() {
  const { el, anchor } = _dp;
  const r = anchor && anchor.getBoundingClientRect ? anchor.getBoundingClientRect() : { left: 8, bottom: 8, top: 8 };
  const w = el.offsetWidth, h = el.offsetHeight;
  const vw = window.innerWidth, vh = window.innerHeight;
  let left = Math.min(Math.max(8, r.left), Math.max(8, vw - w - 8));
  let top = r.bottom + 4;
  if (top + h > vh - 8 && r.top - h - 4 >= 8) top = r.top - h - 4; // flip above
  el.style.left = `${left}px`;
  el.style.top = `${Math.max(8, Math.min(top, vh - h - 8))}px`;
}

function _dpFocusDay() {
  const cell = _dp && _dp.el.querySelector('td[tabindex="0"]');
  if (cell) cell.focus();
}

// Move focus by days/months, re-rendering when it leaves the shown month.
function _dpMove(days, months) {
  const f = _dp.focus;
  let next;
  if (months) {
    const target = new Date(f.getFullYear(), f.getMonth() + months, 1);
    const last = new Date(target.getFullYear(), target.getMonth() + 1, 0).getDate();
    next = new Date(target.getFullYear(), target.getMonth(), Math.min(f.getDate(), last), f.getHours(), f.getMinutes());
  } else {
    next = new Date(f.getFullYear(), f.getMonth(), f.getDate() + days, f.getHours(), f.getMinutes());
  }
  _dpReadTime(); // keep edited time across re-render
  next.setHours(_dp.focus.getHours(), _dp.focus.getMinutes());
  _dp.focus = next;
  _dp.view = new Date(next.getFullYear(), next.getMonth(), 1);
  _dpRender();
  _dpFocusDay();
}

// Pull the hour/minute inputs into _dp.focus (datetime only). Clamps junk.
function _dpReadTime() {
  if (_dp.kind !== 'datetime') return;
  const p = dtPrefs();
  const hEl = _dp.el.querySelector('.dp-hour');
  const mEl = _dp.el.querySelector('.dp-minute');
  if (!hEl || !mEl) return;
  let h = parseInt(hEl.value, 10);
  let m = parseInt(mEl.value, 10);
  if (!Number.isFinite(m)) m = 0;
  m = Math.min(59, Math.max(0, m));
  if (p.hour12) {
    if (!Number.isFinite(h)) h = 12;
    h = Math.min(12, Math.max(1, h)) % 12;
    const ap = _dp.el.querySelector('.dp-ampm');
    if (ap && ap.value === 'pm') h += 12;
  } else {
    if (!Number.isFinite(h)) h = 0;
    h = Math.min(23, Math.max(0, h));
  }
  _dp.focus.setHours(h, m, 0, 0);
}

function _dpCommit(date) {
  const { kind, onCommit } = _dp;
  _dpReadTime();
  const d = new Date(date.getFullYear(), date.getMonth(), date.getDate(), _dp.focus.getHours(), _dp.focus.getMinutes());
  const iso = dtToIso(d, kind === 'datetime');
  closeDatePicker(true);
  if (onCommit) onCommit(iso);
}

function _dpClick(e) {
  const btn = e.target.closest('[data-dp]');
  if (btn) {
    const act = btn.dataset.dp;
    if (act === 'prev') { _dpMove(0, -1); return; }
    if (act === 'next') { _dpMove(0, 1); return; }
    if (act === 'today') { _dpCommit(new Date()); return; }
    if (act === 'clear') {
      const cb = _dp.onCommit;
      closeDatePicker(true);
      if (cb) cb('');
    }
    return;
  }
  const cell = e.target.closest('td[data-date]');
  if (cell) _dpCommit(dtParseIso(cell.dataset.date));
}

function _dpKeydown(e) {
  if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeDatePicker(true); return; }
  const inGrid = !!e.target.closest('td[data-date]');
  if (!inGrid) {
    // Enter in a time field commits the focused day with the typed time.
    if (e.key === 'Enter' && e.target.closest('.dp-time')) { e.preventDefault(); _dpCommit(_dp.focus); }
    return;
  }
  const dow = (_dp.focus.getDay() - dtPrefs().firstDay + 7) % 7;
  const moves = {
    ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [-7, 0], ArrowDown: [7, 0],
    PageUp: [0, e.shiftKey ? -12 : -1], PageDown: [0, e.shiftKey ? 12 : 1],
    Home: [-dow, 0], End: [6 - dow, 0],
  };
  if (moves[e.key]) { e.preventDefault(); _dpMove(...moves[e.key]); return; }
  if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); _dpCommit(_dp.focus); }
}
