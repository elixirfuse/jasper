// A plugin-created Electron <webview> becomes a placeholder whose "Open in
// browser" button goes through the policy-checked webviewer_open_external
// command. The page never loads the remote address; see the fixture header.
const { test, expect } = require('@playwright/test');

test.describe('Plugin <webview> placeholder — headless', () => {
  test('no remote page loads in-app; the button routes through the navigation policy', async ({ page }) => {
    const errors = [];
    const remoteRequests = [];
    page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    page.on('pageerror', err => errors.push('PAGEERROR: ' + err.message));
    page.on('request', req => { if (req.url().includes('example.invalid')) remoteRequests.push(req.url()); });

    await page.goto('/tests/plugin-webview-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 15_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    expect(errors, JSON.stringify(errors)).toEqual([]);
    expect(remoteRequests, 'the page requested the remote address').toEqual([]);
    expect(result, details.filter(d => !d.pass).map(d => d.label).join('; ')).toBe('PASS');
  });
});
