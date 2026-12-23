//! Self-contained CSS and JS assets emitted into `<output_dir>/assets/` for
//! every published Jasper site.

pub const PUBLISH_SITE_CSS: &str = r#"/* Jasper Publish — Self-contained Static Site Stylesheet */
:root {
  --jp-bg: #18181b;
  --jp-bg-alt: #1f1f24;
  --jp-bg-elev: #27272e;
  --jp-border: rgba(255, 255, 255, 0.1);
  --jp-text: #e8e8ed;
  --jp-muted: #9b9ba8;
  --jp-accent: #e06c47;
  --jp-accent-soft: rgba(224, 108, 71, 0.16);
  --jp-code-bg: #121215;
  --jp-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
  --jp-nav-w: 268px;
  --jp-aside-w: 268px;
  --jp-font-sans: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Inter, sans-serif;
  --jp-font-mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
}
:root[data-theme="light"] {
  --jp-bg: #fbfbfa;
  --jp-bg-alt: #f3f2ef;
  --jp-bg-elev: #ffffff;
  --jp-border: rgba(0, 0, 0, 0.1);
  --jp-text: #1c1b18;
  --jp-muted: #65635d;
  --jp-accent: #c04a27;
  --jp-accent-soft: rgba(192, 74, 39, 0.12);
  --jp-code-bg: #f1efe9;
  --jp-shadow: 0 12px 32px rgba(0, 0, 0, 0.12);
}
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  background: var(--jp-bg);
  color: var(--jp-text);
  font-family: var(--jp-font-sans);
  line-height: 1.65;
  -webkit-font-smoothing: antialiased;
}
a { color: var(--jp-accent); text-decoration: none; }
a:hover { text-decoration: underline; }
a.wikilink-unresolved { color: var(--jp-muted); text-decoration: underline dotted; cursor: default; }
.jp-shell {
  display: grid;
  grid-template-columns: var(--jp-nav-w) minmax(0, 1fr) var(--jp-aside-w);
  min-height: 100vh;
}
.jp-shell.no-nav { grid-template-columns: minmax(0, 1fr) var(--jp-aside-w); }
.jp-shell.no-aside { grid-template-columns: var(--jp-nav-w) minmax(0, 1fr); }
.jp-shell.no-nav.no-aside { grid-template-columns: minmax(0, 1fr); }
.jp-topbar {
  display: none;
  position: sticky;
  top: 0;
  z-index: 30;
  align-items: center;
  justify-content: space-between;
  padding: 10px 16px;
  background: var(--jp-bg-alt);
  border-bottom: 1px solid var(--jp-border);
}
.jp-nav {
  position: sticky;
  top: 0;
  height: 100vh;
  overflow-y: auto;
  background: var(--jp-bg-alt);
  border-right: 1px solid var(--jp-border);
  padding: 16px 12px 24px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.jp-brand {
  display: flex;
  align-items: center;
  gap: 10px;
  font-weight: 600;
  font-size: 15px;
  color: var(--jp-text);
  padding: 4px 6px;
}
.jp-brand img { width: 24px; height: 24px; border-radius: 5px; object-fit: cover; }
.jp-search-btn {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  padding: 7px 10px;
  border: 1px solid var(--jp-border);
  border-radius: 7px;
  background: var(--jp-bg);
  color: var(--jp-muted);
  font-size: 13px;
  cursor: pointer;
}
.jp-search-btn:hover { border-color: var(--jp-accent); color: var(--jp-text); }
.jp-search-btn kbd {
  font-family: var(--jp-font-mono);
  font-size: 11px;
  padding: 1px 5px;
  border-radius: 4px;
  border: 1px solid var(--jp-border);
}
.jp-nav-tree, .jp-nav-tree ul { list-style: none; margin: 0; padding: 0; }
.jp-nav-tree ul { padding-left: 14px; border-left: 1px solid var(--jp-border); margin-left: 8px; }
.jp-nav-folder-btn {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  background: none;
  border: none;
  color: var(--jp-text);
  font-size: 13px;
  font-weight: 500;
  padding: 4px 6px;
  border-radius: 5px;
  cursor: pointer;
  text-align: left;
}
.jp-nav-folder-btn:hover { background: var(--jp-bg-elev); }
.jp-nav-folder-btn .jp-caret { font-size: 10px; color: var(--jp-muted); transition: transform 0.12s; }
.jp-nav-folder.is-collapsed > ul { display: none; }
.jp-nav-folder.is-collapsed > .jp-nav-folder-btn .jp-caret { transform: rotate(-90deg); }
.jp-nav-link {
  display: block;
  padding: 4px 8px;
  border-radius: 5px;
  color: var(--jp-muted);
  font-size: 13px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.jp-nav-link:hover { background: var(--jp-bg-elev); color: var(--jp-text); text-decoration: none; }
.jp-nav-link.is-active { background: var(--jp-accent-soft); color: var(--jp-accent); font-weight: 600; }
.jp-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.jp-panes-container {
  display: flex;
  flex: 1;
  min-width: 0;
}
.jp-shell.is-stacked .jp-panes-container {
  overflow-x: auto;
  align-items: stretch;
}
.jp-article-pane {
  flex: 1 1 auto;
  min-width: 0;
  padding: 36px 40px 64px;
}
.jp-shell.is-stacked .jp-article-pane {
  flex: 0 0 680px;
  max-width: 680px;
  min-height: 100vh;
  border-right: 1px solid var(--jp-border);
  background: var(--jp-bg);
  position: relative;
}
.jp-article-inner { margin: 0 auto; }
.jp-readable .jp-article-inner { max-width: 720px; }
.jp-page-title {
  margin: 0 0 20px;
  font-size: 2rem;
  line-height: 1.25;
  letter-spacing: -0.02em;
}
.jp-content img, .jp-content video { max-width: 100%; height: auto; border-radius: 6px; }
.jp-content pre {
  background: var(--jp-code-bg);
  border: 1px solid var(--jp-border);
  border-radius: 8px;
  padding: 14px 16px;
  overflow-x: auto;
  font-family: var(--jp-font-mono);
  font-size: 0.9em;
}
.jp-content code {
  font-family: var(--jp-font-mono);
  font-size: 0.9em;
  background: var(--jp-code-bg);
  padding: 2px 5px;
  border-radius: 4px;
}
.jp-content pre code { background: none; padding: 0; }
.jp-content blockquote {
  margin: 16px 0;
  padding: 4px 16px;
  border-left: 3px solid var(--jp-accent);
  color: var(--jp-muted);
}
.jp-content table { border-collapse: collapse; width: 100%; margin: 16px 0; }
.jp-content th, .jp-content td {
  border: 1px solid var(--jp-border);
  padding: 8px 12px;
  text-align: left;
}
.jp-content th { background: var(--jp-bg-alt); }
.callout {
  border: 1px solid var(--jp-border);
  border-left: 4px solid var(--jp-accent);
  background: var(--jp-bg-alt);
  border-radius: 8px;
  padding: 10px 14px;
  margin: 14px 0;
}
.callout-title { font-weight: 600; margin-bottom: 4px; }
mark { background: rgba(245, 200, 70, 0.32); color: inherit; padding: 0 3px; border-radius: 3px; }
.jp-backlinks {
  margin-top: 44px;
  padding-top: 20px;
  border-top: 1px solid var(--jp-border);
}
.jp-backlinks h2 { font-size: 13px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--jp-muted); margin: 0 0 12px; }
.jp-backlink-item {
  display: block;
  padding: 10px 12px;
  border: 1px solid var(--jp-border);
  border-radius: 8px;
  margin-bottom: 8px;
  background: var(--jp-bg-alt);
}
.jp-backlink-item:hover { border-color: var(--jp-accent); text-decoration: none; }
.jp-backlink-title { font-weight: 600; color: var(--jp-text); font-size: 14px; }
.jp-backlink-excerpt { color: var(--jp-muted); font-size: 12px; margin-top: 3px; }
.jp-aside {
  position: sticky;
  top: 0;
  height: 100vh;
  overflow-y: auto;
  border-left: 1px solid var(--jp-border);
  padding: 16px 14px 24px;
  display: flex;
  flex-direction: column;
  gap: 20px;
}
.jp-aside-toolbar { display: flex; justify-content: flex-end; gap: 8px; }
.jp-icon-btn {
  background: var(--jp-bg-alt);
  border: 1px solid var(--jp-border);
  color: var(--jp-text);
  border-radius: 6px;
  padding: 5px 10px;
  font-size: 12px;
  cursor: pointer;
}
.jp-icon-btn:hover { border-color: var(--jp-accent); }
.jp-section-label {
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--jp-muted);
  margin-bottom: 8px;
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.jp-graph-canvas {
  width: 100%;
  height: 210px;
  border: 1px solid var(--jp-border);
  border-radius: 8px;
  background: var(--jp-bg-alt);
  display: block;
}
.jp-toc-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
.jp-toc-link { display: block; font-size: 12.5px; color: var(--jp-muted); padding: 2px 0; }
.jp-toc-link:hover, .jp-toc-link.is-active { color: var(--jp-accent); text-decoration: none; }
.jp-toc-lvl-2 { padding-left: 10px; }
.jp-toc-lvl-3 { padding-left: 20px; }
.jp-toc-lvl-4, .jp-toc-lvl-5, .jp-toc-lvl-6 { padding-left: 28px; }
.jp-search-modal {
  position: fixed;
  inset: 0;
  z-index: 60;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: flex-start;
  justify-content: center;
  padding-top: 10vh;
}
.jp-search-modal[hidden] { display: none; }
.jp-search-dialog {
  width: min(620px, 92vw);
  background: var(--jp-bg-elev);
  border: 1px solid var(--jp-border);
  border-radius: 12px;
  box-shadow: var(--jp-shadow);
  overflow: hidden;
}
.jp-search-input {
  width: 100%;
  padding: 14px 16px;
  border: none;
  border-bottom: 1px solid var(--jp-border);
  background: transparent;
  color: var(--jp-text);
  font-size: 15px;
  outline: none;
}
.jp-search-results { max-height: 55vh; overflow-y: auto; padding: 6px; }
.jp-search-result {
  display: block;
  padding: 8px 12px;
  border-radius: 8px;
  color: var(--jp-text);
}
.jp-search-result:hover, .jp-search-result.is-selected { background: var(--jp-accent-soft); text-decoration: none; }
.jp-search-result-title { font-weight: 600; font-size: 14px; }
.jp-search-result-meta { font-size: 12px; color: var(--jp-muted); }
.jp-hover-popover {
  position: fixed;
  z-index: 70;
  max-width: 340px;
  padding: 12px 14px;
  border-radius: 10px;
  background: var(--jp-bg-elev);
  border: 1px solid var(--jp-border);
  box-shadow: var(--jp-shadow);
  pointer-events: none;
  font-size: 13px;
}
.jp-hover-popover[hidden] { display: none; }
.jp-hover-title { font-weight: 600; margin-bottom: 4px; }
.jp-hover-excerpt { color: var(--jp-muted); font-size: 12px; }
.jp-auto-index-list { list-style: none; padding: 0; margin: 16px 0; display: grid; gap: 8px; }
.jp-auto-index-list a {
  display: block;
  padding: 10px 14px;
  border: 1px solid var(--jp-border);
  border-radius: 8px;
  background: var(--jp-bg-alt);
}
@media (max-width: 960px) {
  .jp-shell, .jp-shell.no-nav, .jp-shell.no-aside { grid-template-columns: minmax(0, 1fr); }
  .jp-topbar { display: flex; }
  .jp-nav {
    position: fixed;
    left: 0; top: 0; bottom: 0;
    z-index: 50;
    width: var(--jp-nav-w);
    transform: translateX(-100%);
    transition: transform 0.16s ease;
  }
  .jp-nav.is-open { transform: translateX(0); box-shadow: var(--jp-shadow); }
  .jp-aside { position: static; height: auto; border-left: none; border-top: 1px solid var(--jp-border); }
  .jp-article-pane { padding: 24px 18px 48px; }
}
"#;

pub const PUBLISH_SITE_JS: &str = r#"/* Jasper Publish — Self-contained Static Site Runtime */
(function () {
  'use strict';

  var rootEl = document.documentElement;
  var bodyEl = document.body;
  var baseRoot = (bodyEl && bodyEl.getAttribute('data-base-root')) || '';
  var currentRel = (bodyEl && bodyEl.getAttribute('data-page-url')) || '';
  var stackedMode = !!(bodyEl && bodyEl.getAttribute('data-stacked') === 'true');
  var hoverEnabled = !!(bodyEl && bodyEl.getAttribute('data-hover') === 'true');
  var siteData = null;
  var searchIndex = null;

  function esc(s) {
    return String(s == null ? '' : s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function resolveUrl(relFromRoot) {
    if (!relFromRoot) return baseRoot + 'index.html';
    return baseRoot + String(relFromRoot).split('/').map(encodeURIComponent).join('/');
  }

  // The key of a link's page in site-data.json ('' for a link off this site).
  function siteRelOf(href) {
    try {
      var root = new URL(baseRoot || './', window.location.href).pathname;
      var path = new URL(href, window.location.href).pathname;
      return path.indexOf(root) === 0 ? decodeURIComponent(path.slice(root.length)) : '';
    } catch (_) {
      return '';
    }
  }

  function applyTheme(theme) {
    var resolved = theme;
    if (theme === 'system') {
      resolved = window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches
        ? 'light' : 'dark';
    }
    rootEl.setAttribute('data-theme', resolved === 'light' ? 'light' : 'dark');
  }

  var defaultTheme = (bodyEl && bodyEl.getAttribute('data-default-theme')) || 'system';
  var savedTheme = null;
  try { savedTheme = localStorage.getItem('jasper-publish-theme'); } catch (_) {}
  applyTheme(savedTheme || defaultTheme);

  document.addEventListener('click', function (e) {
    var toggle = e.target.closest('[data-jp-theme-toggle]');
    if (toggle) {
      var cur = rootEl.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
      var next = cur === 'light' ? 'dark' : 'light';
      applyTheme(next);
      try { localStorage.setItem('jasper-publish-theme', next); } catch (_) {}
      drawGraph();
    }
    var navToggle = e.target.closest('[data-jp-nav-toggle]');
    if (navToggle) {
      var nav = document.querySelector('.jp-nav');
      if (nav) nav.classList.toggle('is-open');
    }
    var folderBtn = e.target.closest('.jp-nav-folder-btn');
    if (folderBtn) {
      var li = folderBtn.closest('.jp-nav-folder');
      if (li) li.classList.toggle('is-collapsed');
    }
  });

  function loadSiteData() {
    if (siteData) return Promise.resolve(siteData);
    return fetch(resolveUrl('assets/site-data.json'))
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (d) { siteData = d; return d; })
      .catch(function () { return null; });
  }

  function loadSearchIndex() {
    if (searchIndex) return Promise.resolve(searchIndex);
    return fetch(resolveUrl('assets/search-index.json'))
      .then(function (r) { return r.ok ? r.json() : []; })
      .then(function (d) { searchIndex = Array.isArray(d) ? d : []; return searchIndex; })
      .catch(function () { return []; });
  }

  function renderNavNode(node) {
    if (node.kind === 'folder') {
      var childrenHtml = (node.children || []).map(renderNavNode).join('');
      return '<li class="jp-nav-folder">' +
        '<button type="button" class="jp-nav-folder-btn"><span class="jp-caret">&#9662;</span><span>' + esc(node.name) + '</span></button>' +
        '<ul>' + childrenHtml + '</ul></li>';
    }
    var active = node.url === currentRel ? ' is-active' : '';
    return '<li><a class="jp-nav-link' + active + '" href="' + esc(resolveUrl(node.url)) + '" data-jp-url="' + esc(node.url) + '">' + esc(node.title) + '</a></li>';
  }

  function initNavAndBacklinks() {
    loadSiteData().then(function (data) {
      if (!data) return;
      var navHost = document.getElementById('jp-nav-tree');
      if (navHost && Array.isArray(data.nav)) {
        navHost.innerHTML = data.nav.map(renderNavNode).join('');
      }
      var backHost = document.getElementById('jp-backlinks-list');
      if (backHost && data.backlinks) {
        var hits = data.backlinks[currentRel] || [];
        if (hits.length === 0) {
          backHost.innerHTML = '<div class="jp-backlink-excerpt">No backlinks</div>';
        } else {
          backHost.innerHTML = hits.map(function (h) {
            return '<a class="jp-backlink-item" href="' + esc(resolveUrl(h.url)) + '" data-jp-url="' + esc(h.url) + '">' +
              '<div class="jp-backlink-title">' + esc(h.title) + '</div>' +
              (h.excerpt ? '<div class="jp-backlink-excerpt">' + esc(h.excerpt) + '</div>' : '') +
              '</a>';
          }).join('');
        }
      }
      drawGraph();
    });
  }

  var globalGraphMode = false;
  function drawGraph() {
    var canvas = document.getElementById('jp-graph-canvas');
    if (!canvas || !siteData || !siteData.graph) return;
    var ctx = canvas.getContext('2d');
    if (!ctx) return;
    var w = canvas.clientWidth || 240;
    var h = canvas.clientHeight || 210;
    var dpr = window.devicePixelRatio || 1;
    canvas.width = w * dpr;
    canvas.height = h * dpr;
    ctx.scale(dpr, dpr);

    var nodes = siteData.graph.nodes || [];
    var edges = siteData.graph.edges || [];
    var activeSet = null;
    if (!globalGraphMode && currentRel) {
      activeSet = {};
      activeSet[currentRel] = true;
      edges.forEach(function (edge) {
        if (edge.source === currentRel) activeSet[edge.target] = true;
        if (edge.target === currentRel) activeSet[edge.source] = true;
      });
    }
    var visibleNodes = activeSet ? nodes.filter(function (n) { return !!activeSet[n.id]; }) : nodes.slice(0, 60);
    var pos = {};
    var cx = w / 2, cy = h / 2, rad = Math.min(w, h) * 0.35;
    visibleNodes.forEach(function (n, idx) {
      if (n.id === currentRel) {
        pos[n.id] = { x: cx, y: cy, node: n };
      } else {
        var angle = (idx / Math.max(1, visibleNodes.length)) * Math.PI * 2;
        pos[n.id] = { x: cx + Math.cos(angle) * rad, y: cy + Math.sin(angle) * rad, node: n };
      }
    });

    var style = getComputedStyle(rootEl);
    var textCol = style.getPropertyValue('--jp-text').trim() || '#e8e8ed';
    var mutedCol = style.getPropertyValue('--jp-muted').trim() || '#888';
    var accentCol = style.getPropertyValue('--jp-accent').trim() || '#e06c47';

    ctx.clearRect(0, 0, w, h);
    ctx.strokeStyle = mutedCol;
    ctx.globalAlpha = 0.35;
    edges.forEach(function (edge) {
      var a = pos[edge.source], b = pos[edge.target];
      if (!a || !b) return;
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();
    });
    ctx.globalAlpha = 1;
    var rendered = [];
    Object.keys(pos).forEach(function (id) {
      var p = pos[id];
      var isCur = id === currentRel;
      ctx.beginPath();
      ctx.arc(p.x, p.y, isCur ? 6 : 4, 0, Math.PI * 2);
      ctx.fillStyle = isCur ? accentCol : textCol;
      ctx.fill();
      ctx.font = '11px sans-serif';
      ctx.fillStyle = isCur ? accentCol : mutedCol;
      ctx.fillText(p.node.title.slice(0, 18), p.x + 8, p.y + 4);
      rendered.push(p);
    });
    canvas._jpNodes = rendered;
  }

  document.addEventListener('click', function (e) {
    if (e.target && e.target.id === 'jp-graph-mode') {
      globalGraphMode = !globalGraphMode;
      e.target.textContent = globalGraphMode ? 'Global' : 'Local';
      drawGraph();
    }
    var canvas = document.getElementById('jp-graph-canvas');
    if (canvas && e.target === canvas && canvas._jpNodes) {
      var rect = canvas.getBoundingClientRect();
      var x = e.clientX - rect.left;
      var y = e.clientY - rect.top;
      for (var i = 0; i < canvas._jpNodes.length; i++) {
        var n = canvas._jpNodes[i];
        var dx = n.x - x, dy = n.y - y;
        if (dx * dx + dy * dy <= 100) {
          window.location.href = resolveUrl(n.node.url);
          break;
        }
      }
    }
  });

  function initSearchModal() {
    var modal = document.getElementById('jp-search-modal');
    var input = document.getElementById('jp-search-input');
    var resultsEl = document.getElementById('jp-search-results');
    if (!modal || !input || !resultsEl) return;

    function openSearch() {
      modal.hidden = false;
      input.value = '';
      input.focus();
      renderResults('');
    }
    function closeSearch() { modal.hidden = true; }

    function renderResults(q) {
      loadSearchIndex().then(function (items) {
        var query = q.trim().toLowerCase();
        var matches = [];
        for (var i = 0; i < items.length; i++) {
          var item = items[i];
          var score = 0;
          if (!query) {
            score = 1;
          } else {
            if ((item.title || '').toLowerCase().includes(query)) score += 10;
            if ((item.headings || []).join(' ').toLowerCase().includes(query)) score += 5;
            if ((item.tags || []).join(' ').toLowerCase().includes(query)) score += 4;
            if ((item.body || '').toLowerCase().includes(query)) score += 2;
          }
          if (score > 0) matches.push({ score: score, item: item });
        }
        matches.sort(function (a, b) { return b.score - a.score; });
        resultsEl.innerHTML = matches.slice(0, 20).map(function (m) {
          return '<a class="jp-search-result" href="' + esc(resolveUrl(m.item.url)) + '">' +
            '<div class="jp-search-result-title">' + esc(m.item.title) + '</div>' +
            '<div class="jp-search-result-meta">' + esc(m.item.excerpt || m.item.path) + '</div></a>';
        }).join('') || '<div class="jp-search-result-meta" style="padding:12px;">No matching pages</div>';
      });
    }

    document.addEventListener('click', function (e) {
      if (e.target.closest('[data-jp-open-search]')) openSearch();
      if (e.target === modal) closeSearch();
    });
    document.addEventListener('keydown', function (e) {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        openSearch();
      } else if (e.key === 'Escape' && !modal.hidden) {
        closeSearch();
      }
    });
    input.addEventListener('input', function () { renderResults(input.value); });
  }

  function initHoverPreview() {
    if (!hoverEnabled) return;
    var pop = document.getElementById('jp-hover-popover');
    if (!pop) return;
    document.addEventListener('mouseover', function (e) {
      var a = e.target.closest('.jp-content a[href], .jp-backlink-item');
      if (!a || a.classList.contains('wikilink-unresolved')) return;
      var href = a.getAttribute('href') || '';
      if (/^https?:/i.test(href) || href.startsWith('#')) return;
      loadSiteData().then(function (data) {
        if (!data || !data.pages) return;
        var page = data.pages[a.getAttribute('data-jp-url') || siteRelOf(a.href)];
        if (!page) return;
        pop.innerHTML = '<div class="jp-hover-title">' + esc(page.title) + '</div>' +
          '<div class="jp-hover-excerpt">' + esc(page.excerpt || '') + '</div>';
        var rect = a.getBoundingClientRect();
        pop.style.left = Math.min(window.innerWidth - 360, Math.max(12, rect.left)) + 'px';
        pop.style.top = Math.min(window.innerHeight - 140, rect.bottom + 8) + 'px';
        pop.hidden = false;
      });
    });
    document.addEventListener('mouseout', function (e) {
      if (e.target.closest('.jp-content a[href], .jp-backlink-item')) {
        pop.hidden = true;
      }
    });
  }

  function initStackedPages() {
    if (!stackedMode) return;
    var container = document.getElementById('jp-panes-container');
    if (!container) return;
    document.addEventListener('click', function (e) {
      if (window.innerWidth < 960) return;
      var a = e.target.closest('.jp-article-pane a[href]');
      if (!a || a.classList.contains('wikilink-unresolved')) return;
      var href = a.getAttribute('href') || '';
      if (/^(https?:|mailto:|#)/i.test(href)) return;
      e.preventDefault();
      var sourcePane = a.closest('.jp-article-pane');
      fetch(a.href)
        .then(function (r) { return r.ok ? r.text() : null; })
        .then(function (html) {
          if (!html) { window.location.href = a.href; return; }
          var doc = new DOMParser().parseFromString(html, 'text/html');
          var nextPane = doc.querySelector('.jp-article-pane');
          if (!nextPane) { window.location.href = a.href; return; }
          while (sourcePane && sourcePane.nextElementSibling) {
            sourcePane.nextElementSibling.remove();
          }
          var adopted = document.importNode(nextPane, true);
          container.appendChild(adopted);
          adopted.scrollIntoView({ behavior: 'smooth', inline: 'end' });
        })
        .catch(function () { window.location.href = a.href; });
    });
  }

  initNavAndBacklinks();
  initSearchModal();
  initHoverPreview();
  initStackedPages();
})();
"#;
