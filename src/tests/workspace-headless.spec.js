// EH-0013 headless acceptance test — workspace split-tree data model.
// Covers: createInitialWorkspace seeding, splitLeaf (same/opposite direction,
// size re-equalization), closeLeaf pruning (2-leaf collapse, middle-of-3,
// last-leaf reset), and serializeWorkspace/deserializeWorkspace round-trip +
// garbage-input tolerance.
//
// The HTML page at tests/workspace-headless.html loads only workspace.js (the
// unit under test — pure data model, no DOM/Tauri coupling yet) and drives its
// exported functions directly, setting window.__TEST_RESULT__ = 'PASS' | 'FAIL'.
//
// RESIDUAL: DOM-level split-tree rendering, multi-instance CM6, resize-drag
// pixel math, and persistence-debounce coverage land with the later steps of
// EH-0013 (recursive DOM render, resize handles, workspace.json wiring).

const { test, expect } = require('@playwright/test');

test.describe('EH-0013 workspace split-tree — headless acceptance', () => {
  test('createInitialWorkspace / splitLeaf / closeLeaf / serialize round-trip', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/workspace-headless.html');

    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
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
});
