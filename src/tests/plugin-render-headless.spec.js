// Plugin rendering, views and workspace bridge (editor-render area).
// Regressions from the 2026-12-18 top-25 plugin run: plugin code-block
// processors in Live Preview, WorkspaceLeaf.detach() closing its tab, and
// the MarkdownView DOM shape Editing Toolbar mounts into. The page loads the
// real shim, workspace and editor modules; see the fixture header.
const { test, expect } = require('@playwright/test');

test.describe('Plugin rendering + workspace bridge — headless', () => {
  test('code-block widgets in Live Preview, detach closes tabs, Obsidian leaf DOM', async ({ page }) => {
    const errors = [];
    page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    page.on('pageerror', err => errors.push('PAGEERROR: ' + err.message));

    await page.goto('/tests/plugin-render-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 15_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    expect(errors, JSON.stringify(errors)).toEqual([]);
    expect(result, details.filter(d => !d.pass).map(d => d.label).join('; ')).toBe('PASS');
  });
});
