// Mermaid (Pele) diagram sizing under the REAL app stylesheets.
//
// reading-view-headless.html renders Mermaid with no app CSS, so it never saw
// the global icon rule in base.css (`svg { width: 16px; height: 16px;
// fill: none; ... }`). That rule beats the SVG's width attribute (a
// presentational hint), and Pele's inline `height: auto` then scales the
// height to match: a 749x64 flowchart drew as a 16x1 dash in reading view and
// live preview. live-preview-headless.html loads base/themes/layout/
// live_preview CSS, so both views are measured on that page.

const { test, expect } = require('@playwright/test');

const DIAGRAM = [
  'graph LR',
  '  A[Measure plot] --> B[Order lumber]',
  '  B --> C[Build beds]',
  '  C --> D[Install drip line]',
  '  D --> E[Plant]',
].join('\n');

async function loadPele(page) {
  await page.goto('/tests/live-preview-headless.html');
  for (const url of [
    '../vendor/pele.min.js',
    '../js/postprocessors/postprocessors.js',
    '../js/postprocessors/mermaid.js',
  ]) {
    await page.addScriptTag({ url });
  }
}

// Geometry of the rendered diagram inside `hostSel` (a .mermaid-diagram).
function measure(page, hostSel) {
  return page.evaluate((sel) => {
    const host = document.querySelector(sel);
    const svg = host.querySelector('svg.pele');
    const vb = svg.getAttribute('viewBox').split(/\s+/).map(Number);
    const r = svg.getBoundingClientRect();
    const h = host.getBoundingClientRect();
    const label = svg.querySelector('text');
    const zoom = host.querySelector('.pele-zoom');
    const zr = zoom && zoom.style.display !== 'none' ? zoom.getBoundingClientRect() : null;
    return {
      vbW: vb[2], vbH: vb[3],
      attrW: Number(svg.getAttribute('width')),
      w: r.width, h: r.height, right: r.right,
      hostW: host.clientWidth, hostRight: h.right, hostBottom: h.bottom,
      labelFill: label ? getComputedStyle(label).fill : null,
      peleBg: getComputedStyle(host).getPropertyValue('--pele-bg').trim(),
      zoomBottom: zr ? zr.bottom : null,
    };
  }, hostSel);
}

function expectDiagramSized(m) {
  // Drawn at its own width, or shrunk to fit the column, never icon-sized.
  // Pele narrows the SVG by up to the zoom panel's width (about 40px) so
  // the panel does not cover the diagram, hence the 0.85 floor.
  const expectedW = Math.min(m.attrW, m.hostW);
  expect(m.w).toBeGreaterThan(expectedW * 0.85);
  expect(m.w).toBeLessThan(expectedW + 2);
  // Aspect ratio follows the viewBox.
  expect(Math.abs(m.h - m.w * (m.vbH / m.vbW))).toBeLessThan(2);
  expect(m.right).toBeLessThanOrEqual(m.hostRight + 1);
  // Labels keep a paint: the icon rule's `fill: none` must not reach them.
  expect(m.labelFill).not.toBe('none');
  // Diagram colors follow the theme (else Pele falls back to white).
  expect(m.peleBg).not.toBe('');
  // Zoom controls stay inside the diagram box.
  if (m.zoomBottom !== null) expect(m.zoomBottom).toBeLessThanOrEqual(m.hostBottom + 1);
}

// Zoomed in, the panel gains a reset button and is at its tallest.
async function expectZoomedPanelFits(page, hostSel) {
  const zoomIn = page.locator(hostSel + ' .pele-zoom-in');
  await expect(zoomIn).toBeVisible();
  await zoomIn.click();
  await expect(page.locator(hostSel + ' .pele-zoom-reset')).toBeVisible();
  const m = await measure(page, hostSel);
  expect(m.zoomBottom).not.toBeNull();
  expect(m.zoomBottom).toBeLessThanOrEqual(m.hostBottom + 1);
}

test.describe('Mermaid diagram size with app CSS', () => {
  test('reading view draws the diagram at its own size', async ({ page }) => {
    await loadPele(page);
    await page.evaluate(async (src) => {
      const body = document.createElement('div');
      body.className = 'reading-view-body';
      body.style.width = '700px';
      const pre = document.createElement('pre');
      const code = document.createElement('code');
      code.className = 'language-mermaid';
      code.textContent = src;
      pre.appendChild(code);
      body.appendChild(pre);
      document.body.prepend(body);
      await _processMermaid(body);
    }, DIAGRAM);
    expectDiagramSized(await measure(page, '.reading-view-body .mermaid-diagram'));
    await expectZoomedPanelFits(page, '.reading-view-body .mermaid-diagram');
  });

  test('live preview widget draws the diagram at its own size', async ({ page }) => {
    await loadPele(page);
    await page.evaluate((src) => {
      window.__ed = JasperEditor.create(document.getElementById('host'), {
        initialDoc: '# Build plan\n\n```mermaid\n' + src + '\n```\n\nafter\n',
        mode: 'live',
        parseLivePreview: async () => ({ doc: null, resolved_links: {}, resource_prefix: '' }),
      });
    }, DIAGRAM);
    await page.waitForSelector('.cm-lang-mermaid svg.pele', { timeout: 5000 });
    const m = await measure(page, '.cm-lang-mermaid .mermaid-diagram');
    expectDiagramSized(m);
    // The widget stays inside the editor column.
    const overflow = await page.evaluate(() => {
      const wrap = document.querySelector('.cm-lang-mermaid').getBoundingClientRect();
      const content = document.querySelector('.cm-content').getBoundingClientRect();
      return wrap.right - content.right;
    });
    expect(overflow).toBeLessThanOrEqual(1);
    // A click on the zoom panel zooms. It used to bubble to the widget's
    // click handler, which moved the cursor into the block and replaced the
    // diagram with its source, so the controls could never be used.
    await expectZoomedPanelFits(page, '.cm-lang-mermaid .mermaid-diagram');
    // While zoomed, a drag pans the diagram instead of opening the source.
    const svg = page.locator('.cm-lang-mermaid svg.pele');
    const vbBefore = await svg.getAttribute('viewBox');
    const box = await svg.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 - 80, box.y + box.height / 2, { steps: 5 });
    await page.mouse.up();
    await expect(page.locator('.cm-lang-mermaid svg.pele')).toHaveCount(1);
    expect(await svg.getAttribute('viewBox')).not.toBe(vbBefore);
    const cursor = await page.evaluate(() => window.__ed._view().state.selection.main.head);
    expect(cursor).toBe(0);
    // Once reset, a click on the diagram still opens its source for editing.
    await page.locator('.cm-lang-mermaid .pele-zoom-reset').click();
    await expect(page.locator('.cm-lang-mermaid .pele-zoom-reset')).toBeHidden();
    await page.locator('.cm-lang-mermaid svg.pele').click();
    await expect(page.locator('.cm-lang-mermaid')).toHaveCount(0);
  });
});
