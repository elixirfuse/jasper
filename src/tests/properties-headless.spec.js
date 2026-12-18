// EH-0019 properties-panel headless test — frontmatter + tags from the cache.
// Covers:
//   Acceptance 1: renderPropertiesPanel() calls api.getFileMetadata() (the cache
//     is the single source of truth for frontmatter).
//   Acceptance 2: frontmatter renders as key/value rows and tags as chips; the
//     panel is un-hidden; values are HTML-escaped.
//   Acceptance 3: an active tab with no frontmatter/tags hides the panel.
//
// RESIDUAL (manual, macOS runtime-only): the properties panel updates live as
// the active file changes in the running app.

const { test, expect } = require('@playwright/test');

test.describe('EH-0019 properties panel — headless acceptance', () => {
  test('panel reads frontmatter+tags from the cache and renders rows/chips', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/properties-headless.html');

    // Wait until the async test suite signals completion.
    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 15_000 }
    );

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }

    if (consoleErrors.length > 0) {
      console.log('  Console errors:', consoleErrors);
    }

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });

  test('the panel sits below the inline title, as in Obsidian', async ({ page }) => {
    await page.goto('/index.html');
    const order = await page.evaluate(() => {
      const content = document.querySelector('[data-role="editor-content"]');
      return [...content.children].map(el => el.dataset.role).filter(Boolean).slice(0, 3);
    });
    expect(order).toEqual(['inline-title', 'properties-panel', 'editor-body']);
  });
});
