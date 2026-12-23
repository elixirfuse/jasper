// Untrusted-CSS pass (core/css_guard.js), run on the cases it shares with the
// Rust side, and checked against what the browser makes of the result: valid
// styles must parse to the same rules, and no blocked address may survive.

const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');

const MARKER = '/* @import removed by plugin CSS sanitizer */';
const expand = (s) => s.replaceAll('<LF>', '\n').replaceAll('<M>', MARKER);
const cases = fs.readFileSync(path.join(__dirname, 'css-guard-cases.txt'), 'utf8')
  .split('\n')
  .filter((l) => l && !l.startsWith('#'))
  .map((line) => {
    const [, kind, rest] = /^(keep|drop) (.*)$/.exec(line);
    const [input, output] = kind === 'keep' ? [rest, rest] : rest.split(' => ');
    return { kind, input: expand(input), output: expand(output) };
  });

test('css guard: shared cases, as the browser reads them', async ({ page }) => {
  const requests = [];
  await page.route('**/*', (route) => {
    const url = route.request().url();
    if (/evil/.test(url)) { requests.push(url); return route.abort(); }
    return route.continue();
  });
  await page.goto('/tests/themes-headless.html');
  const results = await page.evaluate((list) => {
    const rules = (css) => {
      const style = document.createElement('style');
      style.textContent = css;
      document.head.appendChild(style);
      const text = [...style.sheet.cssRules].map((r) => r.cssText).join('\n');
      style.remove();
      return text;
    };
    return list.map(({ kind, input }) => {
      const out = _neutralizeCss(input, ['data', 'jasper-vault']);
      return {
        out,
        again: _neutralizeCss(out, ['data', 'jasper-vault']),
        flagged: _containsRemoteRef(input),
        // Never parse a hostile input itself: that would send the request.
        rules: rules(out),
        before: kind === 'keep' ? rules(input) : null,
      };
    });
  }, cases);

  expect(cases.length).toBeGreaterThan(40);
  cases.forEach(({ kind, input, output }, i) => {
    const r = results[i];
    expect(r.out, input).toBe(output);
    expect(r.again, `second pass over: ${output}`).toBe(output);
    if (kind === 'keep') {
      expect(r.rules, input).toBe(r.before);
    } else {
      expect(r.rules, input).not.toContain('evil');
      expect(r.flagged, `theme guard: ${input}`).toBe(true);
    }
  });
  expect(requests).toEqual([]);
});
