// The script of a published site (PUBLISH_SITE_JS), run as a browser gets it:
// taken from the Rust source and served with stubbed site data.
const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');

const source = fs.readFileSync(
  path.join(__dirname, '../../src-tauri/src/publish/site_assets.rs'), 'utf8');
const SITE_JS = source.match(/PUBLISH_SITE_JS: &str = r#"([\s\S]*?)"#;/)[1];

const page = (title, url) => ({ title, url, excerpt: '' });
const PAGES = Object.fromEntries([
  page('Root a', 'a.html'),
  page('Sub a', 'sub/a.html'),
  page('Data', 'data.html'),
  page('Spaced', 'My note.html'),
  page('Sharp', 'C# n.html'),
].map(p => [p.url, p]));
const DATA = {
  pages: PAGES,
  nav: [{ kind: 'file', url: 'C# n.html', title: 'Sharp', path: 'C# n.md' }],
  backlinks: {},
  graph: { nodes: [], edges: [] },
};
const HTML = `<!DOCTYPE html><html><body data-base-root="../" data-page-url="sub/home.html" data-hover="true">
<ul id="jp-nav-tree"></ul>
<div class="jp-content">
  <a id="spaced" href="../My%20note.html">x</a><br><a id="data" href="../data.html">x</a><br>
  <a id="sub" href="a.html">x</a><br><a id="missing" href="../nota.html">x</a>
</div>
<div id="jp-hover-popover" hidden></div>
<script src="../assets/jasper-publish.js"></script></body></html>`;

test('published site script: hover preview and encoded links', async ({ page: tab, baseURL }) => {
  // Under a folder, as on a project page of a git host.
  const site = `${baseURL}/my%20site/`;
  await tab.route(`${site}**`, route => {
    const rel = route.request().url().slice(site.length);
    if (rel === 'sub/home.html') return route.fulfill({ contentType: 'text/html', body: HTML });
    if (rel === 'assets/jasper-publish.js') return route.fulfill({ contentType: 'text/javascript', body: SITE_JS });
    if (rel === 'assets/site-data.json') return route.fulfill({ json: DATA });
    return route.fulfill({ status: 404, body: '' });
  });
  await tab.goto(`${site}sub/home.html`);
  await expect(tab.locator('.jp-nav-link')).toHaveAttribute('href', '../C%23%20n.html');
  await expect(tab.locator('.jp-nav-link')).toHaveAttribute('data-jp-url', 'C# n.html');

  const title = tab.locator('.jp-hover-title');
  for (const [id, expected] of [['spaced', 'Spaced'], ['data', 'Data'], ['sub', 'Sub a']]) {
    await tab.hover(`#${id}`);
    await expect(title).toHaveText(expected);
    await expect(tab.locator('#jp-hover-popover')).toBeVisible();
  }
  await tab.hover('#missing');
  await expect(tab.locator('#jp-hover-popover')).toBeHidden();
});
