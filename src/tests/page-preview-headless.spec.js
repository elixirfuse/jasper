// Sidebar ItemViews headless test. Coverage + manual residuals are listed in
// page-preview-headless.html's header comment.

const { test, expect } = require('@playwright/test');

test.describe('page preview — headless', () => {
  test('classify, open, sanitize, stack, close, gate', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });

    await page.goto('/tests/page-preview-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(failures).toBe(0);
    expect(result).toBe('PASS');
  });
});

// Real pointer and modifier state: `:hover` cannot be faked from the page.
test('a preview opened from the editor closes once the pointer leaves', async ({ page }) => {
  await page.goto('/tests/page-preview-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string');
  await page.evaluate(() => {
    state.corePluginStates = {};
    document.body.innerHTML = `<div class="workspace-leaf" data-leaf-id="l1" style="position:fixed;left:0;top:0;width:400px">
      <div class="cm-content"><div class="cm-line" style="height:30px">text <b id="lnk">[[Notes/B]]</b> more</div></div></div>`;
    window.getEditorHandle = () => ({
      wikilinkAt: (x, y) => (document.elementFromPoint(x, y)?.id === 'lnk' ? 'Notes/B' : null),
    });
  });
  const preview = page.locator('.page-preview');
  const box = await page.locator('#lnk').boundingBox();
  const link = [box.x + box.width / 2, box.y + box.height / 2];
  const open = async () => {
    await page.mouse.move(link[0] - 2, link[1]);
    await page.keyboard.down('Meta');
    await page.mouse.move(...link);
    await expect(preview).toHaveCount(1);
  };

  // Mod released on the line: the line is the anchor, so the preview stays
  // while the pointer is on it, then closes.
  await open();
  await page.keyboard.up('Meta');
  await page.mouse.move(350, link[1]);
  await page.waitForTimeout(450);
  await page.mouse.move(700, link[1], { steps: 3 }); // level with the line, clear of the preview
  await expect(preview).toHaveCount(0);

  // Mod still down, moved along the line and off it.
  await open();
  await page.mouse.move(350, link[1]);
  await page.waitForTimeout(450);
  await page.mouse.move(700, link[1], { steps: 3 }); // level with the line, clear of the preview
  await expect(preview).toHaveCount(0);
  await page.keyboard.up('Meta');

  // The pointer on the preview keeps it, and the link opens again afterwards.
  await open();
  await page.keyboard.up('Meta');
  await preview.hover();
  await page.mouse.move(...await preview.boundingBox().then(b => [b.x + 5, b.y + 5]));
  await page.waitForTimeout(700);
  await expect(preview).toHaveCount(1);
  await page.mouse.move(700, 500, { steps: 3 });
  await expect(preview).toHaveCount(0);
  await open();
  await page.keyboard.up('Meta');
});
