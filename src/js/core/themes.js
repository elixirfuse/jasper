/* ═══════════════════════════════════════════════════════
   JASPER UI — themes.js
   Obsidian-style two-axis theming control plane.

   Two orthogonal axes, both applied on <html> (document.documentElement):
   - Named theme  → data-theme="jasper" | "obsidian" | "shadcn" | <community folder name>
                    (global setting state.settings.css_theme)
   - Color scheme → class .theme-dark / .theme-light
                    (global setting state.settings.theme: system|light|dark)

   The raw CSS palette lives in styles/themes.css keyed by those selectors; the
   semantic alias layer (base.css :root) is stable. See themes.css header.

   Community themes: the CSS is fetched from .jasper/themes/<name>/theme.css and
   injected as <style id="jasper-theme-css">. Community CSS uses Obsidian's
   variable names, so we also flag <html class="theme-community"> to activate an
   Obsidian→Jasper compatibility alias layer (themes.css). Named theme stays
   data-theme="jasper" (neutral token baseline) under the injected CSS.

   Both apply functions read the GLOBAL state.settings (not the per-vault config
   passed to applySettingsToDom). They no-op safely before state.settings exists.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Built-in named themes. A css_theme value outside this set is treated as a
// community theme (must match a scanned .jasper/themes/ folder).
const BUILTIN_THEMES = ['jasper', 'slate', 'obsidian', 'shadcn'];

// Community theme folder names are user/synced input that becomes a data-theme
// value, an option value, and (escaped) option text. Validate shape before use.
const _THEME_NAME_RE = /^[a-z0-9][a-z0-9 _-]{0,63}$/i;

// OS color-scheme media query, queried once. Null when matchMedia is
// unavailable (some test contexts) — callers guard on it.
const _mql = (typeof window !== 'undefined' && window.matchMedia)
  ? window.matchMedia('(prefers-color-scheme: dark)')
  : null;
let _schemeListenerBound = false;

// Cache of the last scan: [{ name, dir, trusted }, ...]. Populated by _ensureCommunityList.
let _communityThemes = [];

// Refresh _communityThemes from the backend scan. No-op / keeps the cache
// outside the Tauri runtime or when no vault is open.
async function _ensureCommunityList() {
  if (typeof api === 'undefined' || !api.listThemes || !window.__TAURI__) return _communityThemes;
  try {
    const list = await api.listThemes();
    _communityThemes = Array.isArray(list)
      ? list.map(t => ({ name: t.name, dir: t.dir, trusted: t.trusted === true }))
      : [];
  } catch (_) {
    // NoVault or scan error: leave the cache as-is.
  }
  return _communityThemes;
}

// JS mirror of the Rust remote-reference guard (jasper-ui css.rs
// contains_remote_reference). Belt-and-suspenders: the backend already rejects
// such files, but re-check before injecting in case CSS reaches this path
// another way. Same rules: comments stripped and escapes decoded first, then
// every url() target and every image-set() string is judged as the URL
// parser would read it.
function _containsRemoteRef(css) {
  const l = _decodeCssForScan(String(css)).toLowerCase();
  if (l.includes('@import')) return true;
  for (let from = 0, at; (at = l.indexOf('url(', from)) !== -1;) {
    const end = _cssFindClose(l, at + 4);
    if (end === -1) return true; // unterminated: err safe, as Rust does
    if (_cssTargetIsRemote(_cssUnquote(l.slice(at + 4, end - 1)))) return true;
    from = end;
  }
  for (let from = 0, at; (at = l.indexOf('image-set(', from)) !== -1;) {
    const start = at + 'image-set('.length;
    const end = _cssFindClose(l, start);
    const inner = l.slice(start, end === -1 ? l.length : end - 1);
    for (const m of inner.matchAll(/"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'/g)) {
      if (_cssTargetIsRemote(m[1] !== undefined ? m[1] : m[2])) return true;
    }
    from = end === -1 ? l.length : end;
  }
  return false;
}

function _decodeCssForScan(css) {
  const noComments = css.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, '');
  return noComments.replace(/\\(?:([0-9a-fA-F]{1,6})\s?|([\s\S]))/g, (_m, hex, ch) => {
    if (hex === undefined) return ch;
    const cp = parseInt(hex, 16);
    return cp > 0x10FFFF ? '' : String.fromCodePoint(cp);
  });
}

// Index just past the `)` closing the function whose argument starts at
// `start`, honouring quotes and nested parens; -1 if unterminated.
function _cssFindClose(s, start) {
  let depth = 0, quote = null;
  for (let k = start; k < s.length; k++) {
    const c = s[k];
    if (quote) {
      if (c === '\\') k++;
      else if (c === quote) quote = null;
    } else if (c === '"' || c === "'") quote = c;
    else if (c === '(') depth++;
    else if (c === ')') { if (depth === 0) return k + 1; depth--; }
  }
  return -1;
}

function _cssUnquote(arg) {
  const a = arg.trim();
  return a.length >= 2 && (a[0] === '"' || a[0] === "'") && a[a.length - 1] === a[0] ? a.slice(1, -1) : a;
}

// As the URL parser reads it: C0 controls and spaces trimmed, tab/CR/LF
// dropped, `\` as `/`. Remote: `//host`, http(s), or any scheme other than
// data:, jasper-vault: and asset:.
function _cssTargetIsRemote(raw) {
  const t = String(raw)
    .replace(/^[\u0000-\u0020]+|[\u0000-\u0020]+$/g, '')
    .replace(/[\t\n\r]/g, '')
    .replace(/\\/g, '/')
    .toLowerCase();
  if (!t) return false;
  if (t.startsWith('//')) return true;
  const m = /^([a-z][a-z0-9+.-]*):/.exec(t);
  return !!m && !['data', 'jasper-vault', 'asset'].includes(m[1]);
}

// Remove the injected community-theme <style>, if present.
function _removeInjectedThemeCss() {
  const el = document.getElementById('jasper-theme-css');
  if (el) el.remove();
}

// Inject a community theme's theme.css. Returns true on success. On any error
// (read failure, remote-reference rejection) toasts and falls back to no CSS.
// Touches nothing once `current()` is false: another theme was picked meanwhile.
async function _injectThemeCss(dir, name, current) {
  try {
    const css = await api.readThemeCss(dir);
    if (!current()) return false;
    if (_containsRemoteRef(css)) {
      _removeInjectedThemeCss();
      if (typeof showToast === 'function') {
        showToast(I18n.t('settings.appearance.theme_load_error', { name }));
      }
      return false;
    }
    let el = document.getElementById('jasper-theme-css');
    if (!el) {
      el = document.createElement('style');
      el.id = 'jasper-theme-css';
      document.head.appendChild(el);
    }
    el.textContent = css;
    return true;
  } catch (_) {
    if (!current()) return false;
    _removeInjectedThemeCss();
    if (typeof showToast === 'function') {
      showToast(I18n.t('settings.appearance.theme_load_error', { name }));
    }
    return false;
  }
}

function _redrawThemedCanvases() {
  // Graph leaves idle (no rAF) once settled, so repaint them explicitly.
  if (typeof _kickAllGraphs === 'function') _kickAllGraphs();
  if (typeof CANVAS_STATE === 'undefined' || typeof drawCanvasScene !== 'function') return;
  for (const s of CANVAS_STATE.values()) drawCanvasScene(s);
}

// ── Obsidian compat values CSS cannot derive ──
// Plugins write hsl(var(--accent-h), var(--accent-s), var(--accent-l)) and
// rgba(var(--color-red-rgb), .2). Neither the HSL components nor an "r, g, b"
// triplet can be computed from a color in CSS, so they are computed here and
// written inline on <body>, which is where Obsidian itself puts the accent.
// obsidian-compat.css holds static fallbacks for the moment before this runs.
const _COMPAT_RGB_COLORS = ['red', 'orange', 'yellow', 'green', 'cyan', 'blue', 'purple', 'pink'];
let _colorProbeCtx = null;

// Any CSS color (hex, oklch(), color-mix()) -> [r, g, b] sRGB bytes, or null
// when the engine cannot parse it. A 2D canvas does the conversion; the
// sentinel tells "rejected" apart from a real color.
function _cssColorToRgb(value) {
  const v = String(value || '').trim();
  if (!v) return null;
  try {
    if (!_colorProbeCtx) {
      const c = document.createElement('canvas');
      c.width = c.height = 1;
      _colorProbeCtx = c.getContext('2d', { willReadFrequently: true });
    }
    const ctx = _colorProbeCtx;
    if (!ctx) return null;
    const SENTINEL = '#010203';
    ctx.fillStyle = SENTINEL;
    ctx.fillStyle = v;
    if (ctx.fillStyle === SENTINEL && v.toLowerCase() !== SENTINEL) return null;
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return d[3] === 0 ? null : [d[0], d[1], d[2]];
  } catch (_) {
    return null; // no canvas (fixture) or a tainted context: keep the CSS fallback
  }
}

function _rgbToHsl([r, g, b]) {
  const rn = r / 255, gn = g / 255, bn = b / 255;
  const max = Math.max(rn, gn, bn), min = Math.min(rn, gn, bn);
  const l = (max + min) / 2;
  const d = max - min;
  if (d === 0) return [0, 0, Math.round(l * 100)];
  const s = d / (1 - Math.abs(2 * l - 1));
  let h;
  if (max === rn) h = ((gn - bn) / d) % 6;
  else if (max === gn) h = (bn - rn) / d + 2;
  else h = (rn - gn) / d + 4;
  return [Math.round((h * 60 + 360) % 360), Math.round(s * 100), Math.round(l * 100)];
}

function _syncCompatDerivedVars() {
  const body = document.body;
  if (!body || typeof getComputedStyle !== 'function') return;
  const cs = getComputedStyle(body);
  // Accent: always the user's brand accent, community theme or not (the alias
  // layer deliberately does not let a theme replace --accent either).
  const accent = _cssColorToRgb(cs.getPropertyValue('--accent'));
  if (accent) {
    const [h, sat, l] = _rgbToHsl(accent);
    body.style.setProperty('--accent-h', String(h));
    body.style.setProperty('--accent-s', sat + '%');
    body.style.setProperty('--accent-l', l + '%');
  }
  // Palette triplets: only for the built-in themes. A community theme ships
  // its own --color-*-rgb, and an inline value would override it.
  const community = body.classList.contains('theme-community');
  for (const name of _COMPAT_RGB_COLORS) {
    const prop = `--color-${name}-rgb`;
    const rgb = community ? null : _cssColorToRgb(cs.getPropertyValue(`--color-${name}`));
    if (rgb) body.style.setProperty(prop, rgb.join(', '));
    else body.style.removeProperty(prop);
  }
}

// Everything that follows a theme or scheme change, in one place so no exit
// path forgets a step: repaint the canvas-drawn views, refresh the computed
// compat values, then tell plugins (workspace 'css-change').
function _notifyThemeChanged() {
  _redrawThemedCanvases();
  _syncCompatDerivedVars();
  // Safe unguarded: Events.trigger isolates each plugin handler.
  window.__pluginApp?.workspace?.trigger?.('css-change');
}

// Apply the named theme (state.settings.css_theme) to <html>. Built-ins set the
// data-theme attribute; a community theme keeps data-theme="jasper" (neutral
// token baseline), adds .theme-community (activates the Obsidian compat alias
// layer), and injects its CSS. Unknown/absent → the jasper default.
let _themeSeq = 0;
let _themePick = 0; // choices made in the settings
async function applyTheme() {
  const seq = ++_themeSeq;
  const current = () => seq === _themeSeq;
  const t = (typeof state !== 'undefined' && state.settings && state.settings.css_theme) || 'jasper';
  const root = document.documentElement;

  // .theme-community activates the Obsidian→Jasper compat alias layer; it lives
  // on <body> (where community CSS sets its Obsidian vars, so the aliases can
  // read them via the cascade). Toggle it on both for symmetry with the scheme
  // class, but the compat CSS is scoped to body.theme-community.
  const setCommunity = on => {
    root.classList.toggle('theme-community', on);
    if (document.body) document.body.classList.toggle('theme-community', on);
  };

  if (BUILTIN_THEMES.includes(t)) {
    root.dataset.theme = t;
    setCommunity(false);
    _removeInjectedThemeCss();
    _notifyThemeChanged();
    return;
  }

  // Community theme path.
  const fallBackToDefault = () => {
    root.dataset.theme = 'jasper';
    setCommunity(false);
    _removeInjectedThemeCss();
    _notifyThemeChanged();
  };
  if (!_THEME_NAME_RE.test(t)) { fallBackToDefault(); return; }
  await _ensureCommunityList();
  if (!current()) return;
  const found = _communityThemes.find(x => x.name === t);
  if (!found || !found.trusted) { fallBackToDefault(); return; }

  root.dataset.theme = 'jasper'; // neutral token baseline under community CSS
  const ok = await _injectThemeCss(found.dir, t, current);
  if (!current()) return;
  setCommunity(ok);
  _notifyThemeChanged();
}

// Apply the color scheme (state.settings.theme) to <html>. 'system' follows the
// OS via matchMedia and re-applies live while still in system mode.
function applyColorScheme() {
  const pref = (typeof state !== 'undefined' && state.settings && state.settings.theme) || 'system';
  const dark = pref === 'dark' || (pref === 'system' && !!(_mql && _mql.matches));
  // Set on BOTH <html> (built-in :root[data-theme] selectors) and <body>
  // (Obsidian community themes scope their selectors to body.theme-dark).
  for (const el of [document.documentElement, document.body]) {
    if (!el) continue;
    el.classList.toggle('theme-dark', dark);
    el.classList.toggle('theme-light', !dark);
  }
  _notifyThemeChanged();

  if (_mql && !_schemeListenerBound) {
    _schemeListenerBound = true;
    _mql.addEventListener('change', () => {
      const p = (state.settings && state.settings.theme) || 'system';
      if (p === 'system') applyColorScheme();
    });
  }
}

// Localized display name for a built-in theme; falls back to the raw name.
function _themeDisplayName(name) {
  const key = 'settings.appearance.theme_name_' + name;
  const t = (typeof I18n !== 'undefined' && I18n.t) ? I18n.t(key) : name;
  return (t && t !== key) ? t : name;
}

// Populate + wire the Themes <select> (#setting-theme-select) and the Manage
// button. Called from renderSettingsPanel('appearance'). Idempotent across
// panel re-opens (assigns .onchange/.onclick). Built-ins first, then scanned
// community themes.
async function _initThemesControl() {
  const select = document.getElementById('setting-theme-select');
  if (!select) return;
  const current = (state.settings && state.settings.css_theme) || 'jasper';

  await _ensureCommunityList();

  let html = '';
  for (const name of BUILTIN_THEMES) {
    html += `<option value="${_escapeHtml(name)}">${_escapeHtml(_themeDisplayName(name))}</option>`;
  }
  for (const t of _communityThemes) {
    // Community names are untrusted: validate shape, escape into the DOM.
    if (!_THEME_NAME_RE.test(t.name)) continue;
    html += `<option value="${_escapeHtml(t.name)}">${_escapeHtml(t.name)}</option>`;
  }
  select.innerHTML = html;

  const known = BUILTIN_THEMES.includes(current) || _communityThemes.some(t => t.name === current);
  select.value = known ? current : 'jasper';

  select.onchange = async () => {
    const pick = ++_themePick;
    const v = select.value;
    if (!state.settings) state.settings = {};
    if (!BUILTIN_THEMES.includes(v)) {
      const chosen = _communityThemes.find(x => x.name === v);
      if (chosen && typeof api !== 'undefined' && typeof api.trustTheme === 'function') {
        try {
          await api.trustTheme(chosen.dir);
          chosen.trusted = true;
        } catch (e) {
          if (typeof showToast === 'function') showToast(String(e.message || e));
          return;
        }
        if (pick !== _themePick) return; // another theme was picked meanwhile
      }
    }
    state.settings.css_theme = v;
    if (typeof _persistSettings === 'function') _persistSettings();
    applyTheme();
  };

  const manage = document.getElementById('setting-theme-manage');
  if (manage) {
    manage.onclick = () => {
      if (typeof api === 'undefined' || !api.openThemesFolder) return;
      api.openThemesFolder().catch(e => {
        if (typeof showToast === 'function') showToast(String(e.message || e));
      });
    };
  }
}
