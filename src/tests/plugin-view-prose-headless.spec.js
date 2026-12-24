// A plugin page built from Obsidian's note classes (`markdown-preview-view`,
// `markdown-rendered`) reads like a note in the reading view. Smart
// Connections' release notes had no side margins, no paragraph gaps and
// bullets outside the text. Real index.html, computed layout.
const { test, expect } = require('@playwright/test');

const HTML = '<h1>Title</h1><p>one\ntwo <a href="Note.md">link</a> <code>x</code></p><p>' + 'long text '.repeat(80) + '</p>'
  + '<ul><li>item</li><li>item</li></ul><h2>Next</h2><blockquote><p>quote</p></blockquote>';

// The same content in a plugin tab, then in the reading view of the same pane.
async function measure(page, { width = 1400, off = false } = {}) {
  await page.setViewportSize({ width, height: 900 });
  await page.goto('/index.html');
  return page.evaluate(async ({ html, off }) => {
    if (off) document.documentElement.setAttribute('data-readable-lines', 'off');
    window._installObsidianDomHelpers();
    state.vaultOpen = true;
    const app = window.__pluginApp = new window.__obsidianModule.App();
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    const { ItemView } = window.__obsidianModule;
    class Notes extends ItemView {
      getViewType() { return 'notes'; }
      getDisplayText() { return 'Release Notes'; }
      async onOpen() {
        const main = this.containerEl.querySelector('.view-content').createDiv('cm-scroller is-readable-line-width');
        main.createDiv('markdown-preview-view markdown-rendered').innerHTML = html;
        const card = this.contentEl.createDiv('card');
        card.createDiv('markdown-rendered').innerHTML = '<p>card</p>';
      }
    }
    app.viewRegistry.registerView('notes', leaf => new Notes(leaf));
    await app.workspace.getLeaf('tab').setViewState({ type: 'notes', active: true });
    await new Promise(r => setTimeout(r, 200));
    const read = body => {
      const pane = body.closest('.view-plugin-pane') || body.closest('.editor-content');
      const box = pane.getBoundingClientRect();
      const css = (sel, ...props) => props.map(p => getComputedStyle(body.querySelector(sel))[p]);
      const p = body.querySelectorAll('p')[1].getBoundingClientRect();
      return {
        left: Math.round(p.left - box.left), top: Math.round(body.querySelector('h1').getBoundingClientRect().top - box.top),
        width: Math.round(p.width),
        body: ['fontSize', 'lineHeight', 'fontFamily', 'color'].map(k => getComputedStyle(body)[k]),
        h1: css('h1', 'fontSize', 'marginTop', 'marginBottom'), h2: css('h2', 'fontSize', 'marginTop', 'marginBottom'),
        p: css('p', 'marginBottom', 'whiteSpace'), ul: css('ul', 'paddingLeft', 'marginBottom'), li: css('li + li', 'marginTop'),
        a: css('a', 'color', 'textDecorationLine'), code: css('code', 'backgroundColor', 'fontSize'),
        quote: css('blockquote', 'borderLeftWidth', 'paddingLeft'),
      };
    };
    const plugin = read(document.querySelector('.view-content .markdown-preview-view'));
    const cardPad = getComputedStyle(document.querySelector('.card .markdown-rendered')).paddingLeft;
    // The same pane as the note's: hide the plugin view, show the note column.
    const paneEl = document.querySelector('.view-plugin-pane').parentElement;
    const col = document.createElement('div');
    col.className = 'editor-content';
    col.style.cssText = 'height:100%;box-sizing:border-box';
    const body = col.appendChild(document.createElement('div'));
    body.className = 'reading-view-body';
    body.innerHTML = html;
    document.querySelector('.view-plugin-pane').style.display = 'none';
    paneEl.appendChild(col);
    return { plugin, note: read(body), cardPad };
  }, { html: HTML, off });
}

for (const [name, opts] of Object.entries({
  'wide window': {}, 'narrow window': { width: 760 }, 'readable line length off': { off: true },
})) {
  test(`a plugin page of Markdown has the column and text style of a note (${name})`, async ({ page }) => {
    const { plugin, note, cardPad } = await measure(page, opts);
    expect(note.left).toBeGreaterThan(15); // the note column itself was measured
    // The reading view has 4px more above its first line, to line up with the editor.
    expect(Math.abs(plugin.top - note.top)).toBeLessThanOrEqual(4);
    expect(Math.abs(plugin.left - note.left)).toBeLessThanOrEqual(1);
    expect(Math.abs(plugin.width - note.width)).toBeLessThanOrEqual(2);
    expect({ ...plugin, top: 0, left: 0, width: 0 }).toEqual({ ...note, top: 0, left: 0, width: 0 });
    expect(cardPad).toBe('0px'); // a card in a view is not a page
  });
}

test('a plugin that sets --file-margins keeps its own margins', async ({ page }) => {
  await page.goto('/index.html');
  const pad = await page.evaluate(() => {
    document.head.appendChild(document.createElement('style')).textContent = '.wrap .markdown-preview-view{--file-margins: 0}';
    document.body.insertAdjacentHTML('beforeend', '<div class="view-content"><div class="wrap"><div class="markdown-preview-view" id="k">x</div></div></div>');
    return getComputedStyle(document.getElementById('k')).padding;
  });
  expect(pad).toBe('0px');
});
