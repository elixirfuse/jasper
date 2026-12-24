/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/math.js
   Part of the Obsidian API shim: loadMathJax, renderMath, finishRenderMath,
   over the reading view's MathJax (postprocessors/mathjax.js, which holds the
   macro lockdown and the output check). Loads after obsidian.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _pendingMath = new Set();

async function _loadMathJaxForPlugin() {
  await _ensureMathJaxLoaded();
  await window.MathJax?.startup?.promise;
  return window.MathJax;
}

function _typesetMath(el, source, display) {
  el.replaceChildren(window.MathJax.tex2chtml(source, { display }));
  // The output is never sanitized again (see _processMathJax).
  _neutralizeMathJaxOutput(el);
}

// Obsidian answers at once, with MathJax loaded by loadMathJax(). Called
// earlier, the element shows the source until MathJax is there.
function renderMath(source, display) {
  const tex = String(source ?? '');
  const el = document.createElement('span');
  el.className = `math ${display ? 'math-display' : 'math-inline'}`;
  if (typeof window.MathJax?.tex2chtml === 'function') {
    _typesetMath(el, tex, !!display);
    return el;
  }
  el.textContent = tex;
  const done = _loadMathJaxForPlugin()
    .then(() => _typesetMath(el, tex, !!display))
    .catch(err => console.warn('[plugins] renderMath:', err))
    .finally(() => _pendingMath.delete(done));
  _pendingMath.add(done);
  return el;
}

// Adds the styles the new formulas need, once they are all drawn.
async function finishRenderMath() {
  await Promise.all(_pendingMath);
  const doc = window.MathJax?.startup?.document;
  doc?.clear();
  doc?.updateDocument();
}

Object.assign(window.__obsidianModule, { loadMathJax: _loadMathJaxForPlugin, renderMath, finishRenderMath });
