// Headless acceptance for accent/transliteration folding (switcher, palette,
// vault-search highlight, file-tree filter with -exclusions), search
// relevance/sort, and the CM6 in-note find panel.
//
// RESIDUAL (manual, macOS runtime-only): in `cargo tauri dev`, Cmd+F in a
// real note, type `cafe`, and confirm `Café` is highlighted and Enter steps
// through matches; vault search on a real vault ranks a note NAMED after the
// query first.

const { test, expect } = require('@playwright/test');

test.describe('search folding / relevance / tree filter — headless', () => {
  test('switcher, palette, search sort and tree filter', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
    page.on('pageerror', err => consoleErrors.push(String(err)));
    await page.goto('/tests/search-fold-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    if (consoleErrors.length) console.log('  Console errors:', consoleErrors);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);
    expect(await page.evaluate(() => window.__TEST_RESULT__), `${failures} assertion(s) failed`).toBe('PASS');
    expect(consoleErrors).toEqual([]);
  });

  test('Cmd/Ctrl+F find is accent-insensitive and ranges map to original text', async ({ page }) => {
    await page.goto('/tests/search-fold-headless.html');
    await page.waitForFunction(() => !!window.__editor, { timeout: 10_000 });
    await page.click('#ed .cm-content');
    await page.keyboard.press('ControlOrMeta+f');
    const input = page.locator('.jasper-find-panel input');
    await expect(input).toBeFocused();
    await input.fill('cafe');

    // Café, café (NFD: e + U+0301), CAFE: three matches, highlighted over the
    // ORIGINAL characters (the NFD mark included in its match).
    await expect(page.locator('.jasper-find-count')).toHaveText('3');
    const marks = await page.locator('#ed .cm-searchMatch').allTextContents();
    expect(marks).toEqual(['Café', 'café', 'CAFE']);

    // Enter selects the next match; the selection is the original range.
    await input.press('Enter');
    const sel = await page.evaluate(() => {
      const s = window.getSelection();
      return document.querySelector('#ed .cm-searchMatch-selected')?.textContent || s.toString();
    });
    expect(sel).toBe('Café');

    // Transliteration: ss ~ ß, lodz ~ Łódź.
    await input.fill('strasse');
    await expect(page.locator('#ed .cm-searchMatch')).toHaveText(['Straße']);
    await input.fill('LODZ');
    await expect(page.locator('#ed .cm-searchMatch')).toHaveText(['Łódź']);

    // Match case disables folding: exact, case-sensitive literal.
    await input.fill('Café');
    await page.locator('.jasper-find-panel button[aria-pressed]').click();
    await expect(page.locator('.jasper-find-count')).toHaveText('1');

    // Escape closes the panel.
    await input.press('Escape');
    await expect(page.locator('.jasper-find-panel')).toHaveCount(0);
  });
});
