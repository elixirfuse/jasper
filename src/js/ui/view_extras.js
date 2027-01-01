/* ═══════════════════════════════════════════════════════
   JASPER UI — view_extras.js
   Zen mode, the footnotes sidebar view and slide presentation.
   Load order: after sidebar_views_content.js and reading_view.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Session only: reopening the app always shows the full interface.
function toggleZenMode() {
  document.body.classList.toggle('zen-mode');
}

// ── Footnotes view (core plugin `footnotes-view`) ──
function _parseFootnotes(text) {
  const out = [];
  let fence = null;
  String(text).split(/\r?\n/).forEach((line, i) => {
    const f = /^(```|~~~)/.exec(line);
    if (f) fence = fence ? (f[1] === fence ? null : fence) : f[1];
    const m = !fence && /^\[\^([^\]]+)\]:\s*(.*)$/.exec(line);
    if (m) out.push({ id: m[1], text: m[2], line: i + 1 });
  });
  return out;
}

async function _renderFootnotes(body, ctx) {
  if (!ctx.path) { body.innerHTML = _svEmpty('sidebar_views.open_note_prompt'); return; }
  let text = ctx.content;
  if (text == null && window.__TAURI__) text = await api.readFile(ctx.path);
  if (!ctx.isCurrent()) return;
  const notes = _parseFootnotes(text || '');
  if (!notes.length) { body.innerHTML = _svEmpty('footnotes.none'); return; }
  body.innerHTML = notes.map(n =>
    `<div class="sidebar-view-item" tabindex="0" data-path="${_escapeHtml(ctx.path)}" data-line="${n.line}">` +
    `[${_escapeHtml(n.id)}] ${_escapeHtml(n.text)}</div>`).join('');
}

registerSidebarView({ id: 'footnotes', titleKey: 'panel.footnotes', icon: _SV_ICONS.outline, pluginId: 'footnotes-view', defaultSide: 'right', followsFile: true, render: _renderFootnotes });

// ── Slides (core plugin `slides`) ──
// Slides are separated by a line holding only `---`, as in Obsidian.
function _splitSlides(markdown) {
  const lines = String(markdown).replace(/^\uFEFF/, '').split(/\r?\n/);
  let i = 0;
  if (lines[0] === '---') {
    const end = lines.indexOf('---', 1);
    if (end > 0) i = end + 1;
  }
  const slides = [[]];
  let fenced = false;
  for (; i < lines.length; i++) {
    if (/^(```|~~~)/.test(lines[i])) fenced = !fenced;
    if (!fenced && lines[i].trim() === '---') slides.push([]);
    else slides[slides.length - 1].push(lines[i]);
  }
  return slides.map(s => s.join('\n')).filter(s => s.trim());
}

async function startPresentation() {
  const states = await api.getCorePlugins().catch(() => null);
  if (!states || !states.slides) { showToast(I18n.t('slides.disabled')); return; }
  const tab = _activeTab();
  if (!tab || tab.type !== 'md' || !tab.path) return;
  const slides = _splitSlides(tab.dirty ? tab.content : await api.readFile(tab.path));
  if (!slides.length) return;

  const overlay = document.createElement('div');
  overlay.className = 'slides-overlay';
  overlay.tabIndex = -1;
  const body = document.createElement('div');
  body.className = 'slides-body reading-view-body';
  const counter = document.createElement('div');
  counter.className = 'slides-counter';
  overlay.append(body, counter);
  document.body.appendChild(overlay);
  overlay.focus();

  let index = 0;
  let seq = 0;
  const show = async next => {
    index = Math.max(0, Math.min(slides.length - 1, next));
    const mine = ++seq;
    counter.textContent = `${index + 1} / ${slides.length}`;
    const html = await api.renderMarkdownFragment(slides[index], tab.path);
    if (mine !== seq) return;
    body.innerHTML = _sanitizeHtml(html);
    await _rewriteMediaSrcs(body);
    await runPostProcessors(body, tab.path);
  };
  const close = () => {
    document.removeEventListener('keydown', onKey, true);
    overlay.remove();
  };
  // Capture phase: app hotkeys must not act on the note behind the slides.
  const onKey = e => {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') close();
    else if (['ArrowRight', 'ArrowDown', 'PageDown', ' ', 'Enter'].includes(e.key)) show(index + 1);
    else if (['ArrowLeft', 'ArrowUp', 'PageUp', 'Backspace'].includes(e.key)) show(index - 1);
  };
  document.addEventListener('keydown', onKey, true);
  overlay.addEventListener('click', e => {
    if (!e.target.closest('a')) show(index + 1);
  });
  await show(0);
}
