/* ═══════════════════════════════════════════════════════
   JASPER UI — date_fmt.js
   Date/time display helpers for date & datetime properties: ISO parse and
   serialize, a moment-style token formatter, and resolution of the global
   date/time preferences (date_format, first_day_of_week, time_24h in
   jasper.json). Display only: stored frontmatter values stay ISO.

   Same tokens as Rust's template text (periodic_notes/format.rs TOKENS +
   TEMPLATE_TOKENS), plus locale-named months/weekdays via
   Intl.DateTimeFormat. Periodic note FILE names know fewer tokens: use
   formatPeriodicPreview (periodic_notes.js) for those.
   ═══════════════════════════════════════════════════════ */

'use strict';

const DT_DEFAULT_FORMAT = 'YYYY-MM-DD';
const DT_MAX_FORMAT_LEN = 64; // mirrors config/datetime.rs MAX_DATE_FORMAT_LEN

// Longest tokens first so `MMMM`/`GGGG` win over `MM`/`GG`. `[...]` is a literal escape.
const _DT_TOKEN_RE = /\[([^\]]*)\]|YYYY|YY|GGGG|GG|gggg|gg|MMMM|MMM|MM|M|Do|DD|D|WW|W|ww|w|dddd|ddd|HH|H|hh|h|mm|ss|Q|A|a/g;

// Intl locale tag for names/week info. 'auto' uses the OS locale (full tag,
// so en-GB vs en-US resolves its own first weekday / clock).
function _dtLocale() {
  const s = (typeof state !== 'undefined' && state && state.settings) || {};
  const loc = s.locale && s.locale !== 'auto' ? s.locale : (navigator.language || 'en');
  try { return Intl.getCanonicalLocales(loc)[0] || 'en'; } catch (_) { return 'en'; }
}

// Regions whose week starts on Sunday, for engines without Intl weekInfo.
const _DT_SUNDAY_REGIONS = ['US', 'CA', 'JP', 'BR', 'IL', 'KR', 'MX', 'PH', 'TW', 'IN', 'HK', 'ZA', 'AU'];

// Resolved prefs: { format, firstDay: 0=Sun..6=Sat, hour12: bool, locale }.
function dtPrefs() {
  const s = (typeof state !== 'undefined' && state && state.settings) || {};
  const locale = _dtLocale();
  let format = typeof s.date_format === 'string' ? s.date_format : '';
  if (!format.trim() || format.length > DT_MAX_FORMAT_LEN || /[\u0000-\u001f\u007f]/.test(format)) {
    format = DT_DEFAULT_FORMAT;
  }
  const FIXED = { sunday: 0, monday: 1, saturday: 6 };
  let firstDay = FIXED[s.first_day_of_week];
  if (firstDay === undefined) firstDay = _dtLocaleFirstDay(locale);
  let hour12;
  if (s.time_24h === 'on') hour12 = false;
  else if (s.time_24h === 'off') hour12 = true;
  else {
    try { hour12 = !!new Intl.DateTimeFormat(locale, { hour: 'numeric' }).resolvedOptions().hour12; }
    catch (_) { hour12 = false; }
  }
  return { format, firstDay, hour12, locale };
}

function _dtLocaleFirstDay(locale) {
  try {
    const l = new Intl.Locale(locale);
    const info = typeof l.getWeekInfo === 'function' ? l.getWeekInfo() : l.weekInfo;
    if (info && Number.isInteger(info.firstDay)) return info.firstDay % 7; // 7 = Sunday
    const region = l.maximize().region;
    return _DT_SUNDAY_REGIONS.includes(region) ? 0 : 1;
  } catch (_) {
    return 0;
  }
}

// Parse an ISO `YYYY-MM-DD` or `YYYY-MM-DDTHH:mm[:ss]` into a LOCAL Date.
// Local (not UTC) so the picker never shifts a day across timezones.
// Returns null for anything else (shown raw, never rewritten).
function dtParseIso(value) {
  const m = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?$/.exec(String(value || '').trim());
  if (!m) return null;
  const [y, mo, d, h, mi, s] = [m[1], m[2], m[3], m[4] || 0, m[5] || 0, m[6] || 0].map(Number);
  const dt = new Date(y, mo - 1, d, h, mi, s);
  // Reject rollover (2024-02-31 -> Mar 2).
  if (dt.getFullYear() !== y || dt.getMonth() !== mo - 1 || dt.getDate() !== d) return null;
  return dt;
}

// English on purpose: Intl has no ordinal formatter.
function _dtOrdinal(n) {
  const teen = n % 100 >= 11 && n % 100 <= 13;
  return n + ((!teen && { 1: 'st', 2: 'nd', 3: 'rd' }[n % 10]) || 'th');
}

const _p2 = n => String(n).padStart(2, '0');

// Serialize to the Obsidian on-disk shape.
function dtToIso(date, withTime) {
  const d = `${String(date.getFullYear()).padStart(4, '0')}-${_p2(date.getMonth() + 1)}-${_p2(date.getDate())}`;
  return withTime ? `${d}T${_p2(date.getHours())}:${_p2(date.getMinutes())}` : d;
}

// ISO 8601 week-year and week number (1..53). Uses UTC day math to avoid DST drift.
function dtIsoWeek(date) {
  const utc = Date.UTC(date.getFullYear(), date.getMonth(), date.getDate());
  const dow = (new Date(utc).getUTCDay() + 6) % 7 + 1; // 1=Mon..7=Sun
  const thu = new Date(utc + (4 - dow) * 86400000);
  const year = thu.getUTCFullYear();
  const jan1 = Date.UTC(year, 0, 1);
  const week = Math.floor((thu.getTime() - jan1) / 86400000 / 7) + 1;
  return { year, week };
}

// Locale week-year and week number for `firstDay` (0=Sun, 1=Mon, 6=Sat).
function dtLocaleWeek(date, firstDay) {
  const fd = Number.isInteger(firstDay) ? ((firstDay % 7) + 7) % 7 : 1;
  if (fd === 1) return dtIsoWeek(date);
  const utc = Date.UTC(date.getFullYear(), date.getMonth(), date.getDate());
  const dow = (new Date(utc).getUTCDay() - fd + 7) % 7;
  const weekStart = utc - dow * 86400000;
  const weekEnd = weekStart + 6 * 86400000;
  const startY = new Date(weekStart).getUTCFullYear();
  const endY = new Date(weekEnd).getUTCFullYear();
  const year = endY > startY ? endY : startY;
  const jan1 = Date.UTC(year, 0, 1);
  const jan1Dow = (new Date(jan1).getUTCDay() - fd + 7) % 7;
  const week1Start = jan1 - jan1Dow * 86400000;
  const week = Math.floor((weekStart - week1Start) / 86400000 / 7) + 1;
  return { year, week };
}

function dtQuarter(date) {
  return Math.floor(date.getMonth() / 3) + 1;
}

// Format `date` with moment-style tokens. Unknown characters pass through.
function dtFormat(date, fmt, locale, firstDayOpt) {
  locale = locale || _dtLocale();
  const name = (opts) => { try { return new Intl.DateTimeFormat(locale, opts).format(date); } catch (_) { return ''; } };
  const h = date.getHours();
  const h12 = h % 12 === 0 ? 12 : h % 12;
  let isoW = null;
  let locW = null;
  const getIsoW = () => isoW || (isoW = dtIsoWeek(date));
  const getLocW = () => locW || (locW = dtLocaleWeek(date, firstDayOpt !== undefined ? firstDayOpt : dtPrefs().firstDay));
  return String(fmt).replace(_DT_TOKEN_RE, (tok, lit) => {
    if (lit !== undefined) return lit;
    switch (tok) {
      case 'YYYY': return String(date.getFullYear()).padStart(4, '0');
      case 'YY':   return _p2(date.getFullYear() % 100);
      case 'GGGG': return String(getIsoW().year).padStart(4, '0');
      case 'GG':   return _p2(((getIsoW().year % 100) + 100) % 100);
      case 'gggg': return String(getLocW().year).padStart(4, '0');
      case 'gg':   return _p2(((getLocW().year % 100) + 100) % 100);
      case 'MMMM': return name({ month: 'long' });
      case 'MMM':  return name({ month: 'short' });
      case 'MM':   return _p2(date.getMonth() + 1);
      case 'M':    return String(date.getMonth() + 1);
      case 'Do':   return _dtOrdinal(date.getDate());
      case 'DD':   return _p2(date.getDate());
      case 'D':    return String(date.getDate());
      case 'WW':   return _p2(getIsoW().week);
      case 'W':    return String(getIsoW().week);
      case 'ww':   return _p2(getLocW().week);
      case 'w':    return String(getLocW().week);
      case 'dddd': return name({ weekday: 'long' });
      case 'ddd':  return name({ weekday: 'short' });
      case 'Q':    return String(dtQuarter(date));
      case 'HH':   return _p2(h);
      case 'H':    return String(h);
      case 'hh':   return _p2(h12);
      case 'h':    return String(h12);
      case 'mm':   return _p2(date.getMinutes());
      case 'ss':   return _p2(date.getSeconds());
      case 'A':    return dtDayPeriod(date, locale);
      case 'a':    return dtDayPeriod(date, locale).toLowerCase();
      default:     return tok;
    }
  });
}

// Locale AM/PM label (e.g. "PM", "午後").
function dtDayPeriod(date, locale) {
  try {
    const parts = new Intl.DateTimeFormat(locale || _dtLocale(), { hour: 'numeric', hour12: true }).formatToParts(date);
    const p = parts.find(x => x.type === 'dayPeriod');
    if (p) return p.value;
  } catch (_) { /* fall through */ }
  return date.getHours() < 12 ? 'AM' : 'PM';
}

// Display string for a stored property value. Unparseable values are
// returned verbatim so nothing the user typed by hand is hidden.
function dtDisplay(value, kind) {
  const date = dtParseIso(value);
  if (!date) return String(value == null ? '' : value);
  const p = dtPrefs();
  let out = dtFormat(date, p.format, p.locale);
  if (kind === 'datetime') out += ' ' + dtFormat(date, p.hour12 ? 'h:mm A' : 'HH:mm', p.locale);
  return out;
}
