// Graph view framing, first paint and real wheel input (graph-framing-headless.html).
//
// RESIDUAL (manual, macOS): WKWebView suspends requestAnimationFrame in a
// background window. The blockRaf case stands in for that; the real window
// behaviour is only checkable in a release build.

const { test, expect } = require('@playwright/test');

async function open(page) {
  await page.setViewportSize({ width: 1000, height: 800 });
  await page.goto('/tests/graph-framing-headless.html');
  await page.waitForFunction(() => window.__READY__ === true);
}

test.describe('graph framing', () => {
  test('a 10-note graph is fitted to the pane with readable spacing', async ({ page }) => {
    await open(page);
    await page.evaluate(() => setupGraph('fit', 10));
    await page.evaluate(() => waitSettled('fit', 15000));
    const m = await page.evaluate(() => graphMetrics('fit'));
    console.log('10 notes:', JSON.stringify(m));
    // Fills a reasonable share of the pane on at least one axis...
    expect(Math.max(m.bw / m.W, m.bh / m.H)).toBeGreaterThan(0.5);
    // ...without spilling out of it.
    expect(m.x1).toBeGreaterThanOrEqual(0);
    expect(m.y1).toBeGreaterThanOrEqual(0);
    expect(m.x2).toBeLessThanOrEqual(m.W);
    expect(m.y2).toBeLessThanOrEqual(m.H);
    // Neighbours sit far enough apart for their labels.
    expect(m.meanNN).toBeGreaterThan(60);
  });

  test('a 3-note graph is not blown up past the fit zoom cap', async ({ page }) => {
    await open(page);
    await page.evaluate(() => setupGraph('tiny', 3));
    await page.evaluate(() => waitSettled('tiny', 15000));
    const m = await page.evaluate(() => graphMetrics('tiny'));
    console.log('3 notes:', JSON.stringify(m));
    expect(m.scale).toBeLessThanOrEqual(1.5 + 1e-9);
    expect(m.maxR).toBeLessThanOrEqual(14 * 1.5 + 1e-9);
    expect(m.x1).toBeGreaterThanOrEqual(0);
    expect(m.x2).toBeLessThanOrEqual(m.W);
  });

  test('a large graph is zoomed out to fit instead of piling on the pane edges', async ({ page }) => {
    await open(page);
    await page.evaluate(() => setupGraph('big', 120));
    await page.evaluate(() => waitSettled('big', 25000));
    const m = await page.evaluate(() => graphMetrics('big'));
    console.log('120 notes:', JSON.stringify(m));
    expect(m.scale).toBeLessThan(1);
    expect(m.x1).toBeGreaterThanOrEqual(0);
    expect(m.y1).toBeGreaterThanOrEqual(0);
    expect(m.x2).toBeLessThanOrEqual(m.W);
    expect(m.y2).toBeLessThanOrEqual(m.H);
  });
});

test.describe('graph first paint', () => {
  test('the graph is drawn without waiting for requestAnimationFrame', async ({ page }) => {
    await open(page);
    // rAF never fires: a background WKWebView window.
    await page.evaluate(() => setupGraph('bg', 10, { blockRaf: true }));
    const m = await page.evaluate(() => graphMetrics('bg'));
    console.log('no rAF:', JSON.stringify(m));
    expect(m.painted).toBeGreaterThan(0);
    // And what was drawn is already the fitted layout.
    expect(Math.max(m.bw / m.W, m.bh / m.H)).toBeGreaterThan(0.5);
  });
});

test.describe('graph wheel input', () => {
  test('real wheel and ctrl-wheel (pinch) zoom, and auto-fit then leaves the camera alone', async ({ page }) => {
    await open(page);
    await page.evaluate(() => setupGraph('wheel', 10));
    await page.evaluate(() => waitSettled('wheel', 15000));
    const box = await page.locator('canvas').boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);

    const s0 = await page.evaluate(() => _graphStateFor('wheel').view.scale);
    await page.mouse.wheel(0, -100);
    await page.waitForTimeout(50);
    const s1 = await page.evaluate(() => _graphStateFor('wheel').view.scale);
    expect(s1).toBeGreaterThan(s0);

    await page.keyboard.down('Control');
    await page.mouse.wheel(0, 5);
    await page.keyboard.up('Control');
    await page.waitForTimeout(50);
    const s2 = await page.evaluate(() => _graphStateFor('wheel').view.scale);
    expect(s2).toBeLessThan(s1);

    // Re-heat the layout (as a filter toggle does): the camera must keep the
    // user's zoom instead of snapping back to the fit.
    await page.evaluate(() => { const s = _graphStateFor('wheel'); s.alpha = 0.5; _kickGraph(s); });
    await page.waitForTimeout(300);
    const s3 = await page.evaluate(() => _graphStateFor('wheel').view.scale);
    expect(s3).toBe(s2);
  });

  test('a background pan also stops auto-fit', async ({ page }) => {
    await open(page);
    await page.evaluate(() => setupGraph('pan', 10));
    await page.evaluate(() => waitSettled('pan', 15000));
    const box = await page.locator('canvas').boundingBox();
    // A corner is empty background after a fit with padding.
    await page.mouse.move(box.x + 5, box.y + 5);
    await page.mouse.down();
    await page.mouse.move(box.x + 60, box.y + 45, { steps: 4 });
    await page.mouse.up();
    const v1 = await page.evaluate(() => ({ ..._graphStateFor('pan').view }));
    await page.evaluate(() => { const s = _graphStateFor('pan'); s.alpha = 0.5; _kickGraph(s); });
    await page.waitForTimeout(300);
    const v2 = await page.evaluate(() => ({ ..._graphStateFor('pan').view }));
    expect(v2).toEqual(v1);
  });
});
