/* ═══════════════════════════════════════════════════════
   JASPER UI — export_pdf.js
   Print / Export active (or targeted) Markdown note to PDF
   via a clean print-only DOM container (#jasper-print-root).
   ═══════════════════════════════════════════════════════ */

'use strict';

let _pdfPrintingCleanup = null;

function _activePdfTargetPath() {
  const tab = typeof _activeTab === 'function' ? _activeTab() : null;
  if (!tab || tab.type !== 'md' || !tab.path) return null;
  return tab.path;
}

function _pdfDisplayTitle(relPath) {
  const leaf = String(relPath || '').split('/').pop() || relPath;
  return leaf.replace(/\.md$/i, '');
}

function _cleanupPrintRoot() {
  document.body.classList.remove('jasper-printing');
  const root = document.getElementById('jasper-print-root');
  if (root) root.innerHTML = '';
  if (_pdfPrintingCleanup) {
    window.removeEventListener('afterprint', _pdfPrintingCleanup);
    _pdfPrintingCleanup = null;
  }
}

async function _waitForImages(container, timeoutMs) {
  const imgs = Array.from(container.querySelectorAll('img'));
  const pending = imgs.filter(img => !img.complete);
  if (!pending.length) return;
  await Promise.race([
    Promise.all(pending.map(img => new Promise(resolve => {
      img.addEventListener('load', resolve, { once: true });
      img.addEventListener('error', resolve, { once: true });
    }))),
    new Promise(resolve => setTimeout(resolve, timeoutMs)),
  ]);
}

async function exportNoteToPdf(relPath) {
  const targetPath = relPath || _activePdfTargetPath();
  if (!targetPath) {
    showToast(I18n.t('pdf.no_active_note'));
    return false;
  }

  let html;
  try {
    html = await api.renderMarkdown(targetPath);
  } catch (err) {
    showToast(`${I18n.t('pdf.render_failed')}: ${(err && (err.message || err.code)) || err}`);
    return false;
  }

  _cleanupPrintRoot();
  let root = document.getElementById('jasper-print-root');
  if (!root) {
    root = document.createElement('div');
    root.id = 'jasper-print-root';
    root.setAttribute('aria-hidden', 'true');
    document.body.appendChild(root);
  }

  const title = _pdfDisplayTitle(targetPath);
  const safeBody = typeof _sanitizeHtml === 'function'
    ? _sanitizeHtml(html)
    : _escapeHtml(html);

  root.innerHTML = `
    <article class="jasper-print-article">
      <h1 class="jasper-print-title">${_escapeHtml(title)}</h1>
      <div class="jasper-print-body reading-view-body">${safeBody}</div>
    </article>`;

  const bodyEl = root.querySelector('.jasper-print-body');
  if (bodyEl && typeof _rewriteMediaSrcs === 'function') {
    await _rewriteMediaSrcs(bodyEl);
  }
  if (bodyEl && typeof runPostProcessors === 'function') {
    try {
      await runPostProcessors(bodyEl, targetPath);
    } catch (_) {}
  }
  if (bodyEl) {
    await _waitForImages(bodyEl, 1500);
  }

  _pdfPrintingCleanup = () => _cleanupPrintRoot();
  window.addEventListener('afterprint', _pdfPrintingCleanup, { once: true });
  document.body.classList.add('jasper-printing');

  try {
    // Tauri replaces window.print with an IPC call on macOS: a refusal is a
    // rejected promise, which only an await turns into the error below.
    await window.print();
  } catch (err) {
    _cleanupPrintRoot();
    showToast(`${I18n.t('pdf.print_failed')}: ${(err && err.message) || err}`);
    return false;
  }

  // No cleanup on a timer: the print sheet does not block the page, so that
  // emptied the document while the sheet was still open. `afterprint` cleans up,
  // or else the next export does. Until then the class and the root only have
  // an effect in print media.
  return true;
}
