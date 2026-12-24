// Highlight colors + callout/footnote polish (Obsidian 1.14/1.16 parity).
// Reading-view assertions run in-page (highlights-headless.html); the editor
// `==` color autocomplete is driven here with real keystrokes against the
// real cm-editor.bundle.js.
//
// RESIDUAL (manual, macOS runtime-only): real Rust render -> Tauri webview.

const { test, expect } = require('@playwright/test');

test.describe('highlights, callouts, footnotes — headless', () => {
  test('reading view: colored marks, theme tokens, callout colors, footnote pills', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
    await page.goto('/tests/highlights-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length) console.log('  Console errors:', consoleErrors);
    expect(await page.evaluate(() => window.__TEST_FAILURES__)).toBe(0);
    expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
  });

  test('editor: typing == offers the six highlight colors', async ({ page }) => {
    await page.goto('/tests/highlights-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string');
    await page.evaluate(() => {
      window.__ed = JasperEditor.create(document.getElementById('editor-host'), { initialDoc: '' });
      window.__ed.focus();
    });

    await page.keyboard.type('a ==');
    const items = page.locator('.cm-tooltip-autocomplete li');
    await expect(items).toHaveCount(6);
    await expect(items.first()).toContainText('🔴');
    await expect(items.first()).toContainText('Red');
    await expect(items.last()).toContainText('🟣');
    // CodeMirror ignores these keys for 75 ms after the list opens
    // (interactionDelay), and Enter then breaks the line instead.
    await page.waitForTimeout(150);
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    expect(await page.evaluate(() => window.__ed.getDoc())).toBe('a ==🟠 ');

    // The closing `==` must not offer colors.
    await page.keyboard.type('text==');
    await page.waitForTimeout(250);
    await expect(page.locator('.cm-tooltip-autocomplete')).toHaveCount(0);

    // Inside a code fence: no colors either. (An unclosed `x == backtick is
    // plain text in markdown, so a fence is the honest code case.)
    await page.keyboard.press('Enter');
    await page.keyboard.type('```');
    await page.keyboard.press('Enter');
    await page.keyboard.type('x ==');
    await page.waitForTimeout(250);
    await expect(page.locator('.cm-tooltip-autocomplete')).toHaveCount(0);
  });
});
