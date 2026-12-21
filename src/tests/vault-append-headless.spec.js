// Vault.append / Vault.process (obsidian/files.js) are read-edit-write over a
// file the user may be typing in and other plugin calls may be writing.
const { test, expect } = require('@playwright/test');

test('append and process keep typing and each other', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const disk = { 'a.md': 'start' };
    const pause = () => new Promise(res => setTimeout(res, 5));
    api.readFile = async (p) => { await pause(); return disk[p]; };
    api.writeFile = async (p, c) => { await pause(); disk[p] = c; };
    let typed = 'start+typed';
    window._saveOpenTabsForPath = async (p) => { if (typed != null) { disk[p] = typed; typed = null; } };
    window._refreshOpenTabsForPath = async () => {};
    const app = new window.__obsidianModule.App();
    const f = { path: 'a.md' };

    await app.vault.append(f, '|appended');
    const afterAppend = disk['a.md'];

    let threw = false;
    await Promise.all([
      app.vault.process(f, t => t + '|1'),
      app.vault.process(f, () => { throw new Error('plugin bug'); }).catch(() => { threw = true; }),
      app.vault.append(f, '|2'),
      app.vault.process(f, t => t + '|3'),
    ]);
    return { afterAppend, threw, end: disk['a.md'] };
  });
  expect(r.afterAppend).toBe('start+typed|appended');
  expect(r.threw).toBe(true);
  expect(r.end).toBe('start+typed|appended|1|2|3');
});
