// The app CSP's font-src, applied as the response header to a probe page.
// Excalidraw ships its fonts as data:font/woff2 URLs, which the CSP refused
// while font-src fell back to default-src 'self' (2026-12-18 corpus run).
// `data:` is the only addition: a remote font origin would let theme or
// plugin CSS exfiltrate through font requests (docs/SECURITY.md section 7).
const fs = require('fs');
const path = require('path');
const { test, expect } = require('@playwright/test');

const CONF = path.join(__dirname, '..', '..', 'src-tauri', 'tauri.conf.json');
const csp = JSON.parse(fs.readFileSync(CONF, 'utf8')).app.security.csp;

function directive(name) {
  const d = csp.split(';').map(s => s.trim().split(/\s+/)).find(parts => parts[0] === name);
  return d ? d.slice(1) : null;
}

test('font-src is exactly self plus data:', () => {
  expect(directive('font-src')).toEqual(["'self'", 'data:']);
});

test('the CSP admits data: fonts and still refuses remote fonts', async ({ page }) => {
  await page.route('**/__csp-font-probe.html', route => route.fulfill({
    status: 200,
    headers: { 'content-type': 'text/html', 'content-security-policy': csp },
    body: '<!doctype html><html><body>probe</body></html>',
  }));
  await page.goto('/__csp-font-probe.html');
  const violations = await page.evaluate(async () => {
    const seen = [];
    document.addEventListener('securitypolicyviolation', e => seen.push([e.effectiveDirective, e.blockedURI.split(':')[0]]));
    // Not a valid font: only whether the CSP lets the load start matters.
    for (const src of ['url(data:font/woff2;base64,d09GMgABAAAAAA==)', 'url(https://fonts.example.invalid/x.woff2)']) {
      await new FontFace('probe', src).load().catch(() => {});
    }
    await new Promise(r => setTimeout(r, 200));
    return seen;
  });
  expect(violations).toEqual([['font-src', 'https']]);
});
