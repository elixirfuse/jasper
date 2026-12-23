// Live Preview parity with Obsidian 1.15.1 (edit view). Each block pins one
// difference found against Obsidian's reference screenshots: hidden
// frontmatter, autolink brackets, dimmed unresolved links, per-type callout
// icons, language names on code blocks, content-sized tables, rendered
// footnote definitions, section embeds without a `Note#Heading` title bar,
// raw HTML rendered through the sanitizer, raw faint footnote references and
// comments, `<kbd>` as inline code, fold arrows on hover only and in step
// with their line, and the callout fold chevron beside its title.
const { test, expect } = require('@playwright/test');

const DOC = [
  '---',
  'title: T',
  'tags:',
  '  - a',
  '---',
  '',
  'Autolink <https://obsidian.md> here.',
  '',
  'Missing [[Nope]] and [[Here]].',
  '',
  '> [!warning] Warn',
  '> body',
  '',
  '> [!tip]+ Tip',
  '> body',
  '',
  '> [!whatever] Custom',
  '> body',
  '',
  '```js',
  'const x = 1;',
  '```',
  '',
  '| A | B |',
  '|---|---|',
  '| 1 | 2 |',
  '',
  'Ref[^1].',
  '',
  'Seen %%hidden%% text.',
  '',
  '[^1]: The first footnote.',
  '',
  '![[Here#Section A]]',
  '',
  '<details><summary>More</summary>Inside.</details>',
  '',
  'Line <kbd>Ctrl</kbd> + <kbd>C</kbd> and <span data-action="create-base" onclick="window.__pwned=1">x</span>.',
  '',
  '## After blocks',
  '',
  'End',
].join('\n');

async function mount(page, extra) {
  // Every line in the viewport: CM6 draws no DOM for lines off screen.
  await page.setViewportSize({ width: 1000, height: 3000 });
  await page.goto('/tests/live-preview-headless.html');
  await page.evaluate(({ initialDoc, display }) => {
    window.__links = [];
    window.__display = display;
    document.getElementById('host').style.height = '2900px';
    window.__ed = JasperEditor.create(document.getElementById('host'), {
      initialDoc,
      mode: 'live',
      onLinkClick: (t) => window.__links.push(t),
      getPropertiesDisplay: () => window.__display,
      parseLivePreview: async () => ({
        doc: null,
        resolved_links: { Nope: null, Here: 'Here.md', 'Here#Section A': 'Here.md' },
        resource_prefix: 'jasper-vault://tok/',
      }),
      // Newlines between blocks, as the Rust renderer emits them.
      renderMarkdown: async () => '<h2>Section A</h2>\n<p>From the section.</p>\n',
    });
  }, { initialDoc: DOC, display: (extra && extra.display) || 'visible' });
  await page.waitForSelector('.cm-lp-wikilink.is-unresolved');
}

const lineText = (page, needle) => page.evaluate((n) => {
  const line = [...document.querySelectorAll('.cm-line')].find((l) => l.textContent.includes(n));
  return line ? line.textContent : null;
}, needle);

test.describe('Live Preview parity with Obsidian', () => {
  test('frontmatter is hidden with no YAML chip; source mode keeps it', async ({ page }) => {
    await mount(page);
    await expect(page.locator('.cm-lp-frontmatter-fold')).toHaveCount(1);
    await expect(page.locator('.cm-lp-frontmatter-chip')).toHaveCount(0);
    const box = await page.locator('.cm-lp-frontmatter-fold').boundingBox();
    expect(box.height).toBe(0);
    await expect(page.locator('.cm-content')).not.toContainText('YAML');
    await expect(page.locator('.cm-content')).not.toContainText('title: T');

    await mount(page, { display: 'source' });
    await expect(page.locator('.cm-lp-frontmatter-fold')).toHaveCount(0);
    await expect(page.locator('.cm-content')).toContainText('title: T');

    // A settings change re-decorates open editors (a prefs reconfigure), with
    // no doc or selection change needed.
    await page.evaluate(() => { window.__display = 'visible'; window.__ed.reconfigure({ prefs: {} }); });
    await expect(page.locator('.cm-content')).not.toContainText('title: T');
  });

  test('autolink hides its angle brackets until the caret is in it', async ({ page }) => {
    await mount(page);
    expect(await lineText(page, 'Autolink')).toBe('Autolink https://obsidian.md here.');
    await page.evaluate(() => {
      const v = window.__ed._view();
      v.focus();
      v.dispatch({ selection: { anchor: v.state.doc.toString().indexOf('obsidian.md') } });
    });
    await expect.poll(() => lineText(page, 'Autolink')).toBe('Autolink <https://obsidian.md> here.');
  });

  test('unresolved links keep the link color, dimmed', async ({ page }) => {
    await mount(page);
    const style = (sel) => page.locator(sel).first().evaluate((el) => {
      const cs = getComputedStyle(el);
      return { color: cs.color, opacity: parseFloat(cs.opacity) };
    });
    const missing = await style('.cm-lp-wikilink.is-unresolved');
    const found = await style('.cm-lp-wikilink:not(.is-unresolved)');
    expect(missing.color).toBe(found.color);
    expect(found.opacity).toBe(1);
    expect(missing.opacity).toBeLessThan(1);
  });

  test('callouts use per-type Lucide icons, note icon for unknown types', async ({ page }) => {
    await mount(page);
    const icon = (type) => page.locator(`.callout[data-callout="${type}"] .callout-icon svg`).getAttribute('class');
    expect(await icon('warning')).toContain('lucide-triangle-alert');
    expect(await icon('tip')).toContain('lucide-flame');
    expect(await icon('whatever')).toContain('lucide-pencil');
  });

  test('code blocks show the language name as a plain label', async ({ page }) => {
    await mount(page);
    const flair = page.locator('.code-block-flair');
    await expect(flair).toHaveText('JavaScript');
    const border = await flair.evaluate((el) => getComputedStyle(el).borderTopColor);
    expect(border).toBe('rgba(0, 0, 0, 0)');
  });

  test('tables are sized to their content', async ({ page }) => {
    await mount(page);
    const table = await page.locator('.cm-table-widget .table-wrapper').boundingBox();
    const line = await page.locator('.cm-content').boundingBox();
    expect(table.width).toBeLessThan(line.width / 2);
  });

  test('footnote definitions read as a superscript label then the text', async ({ page }) => {
    await mount(page);
    await expect(page.locator('.cm-lp-footnote-def-label.is-rendered')).toHaveText('1');
    expect(await lineText(page, 'first footnote')).toBe('1The first footnote.');
    const align = await page.locator('.cm-lp-footnote-def-label.is-rendered').evaluate((el) => getComputedStyle(el).verticalAlign);
    expect(align).toBe('super');
  });

  test('section embeds drop the Note#Heading title and keep an open-link button', async ({ page }) => {
    await mount(page);
    const embed = page.locator('.cm-lp-note-embed.is-section');
    await expect(embed).toHaveCount(1);
    await expect(embed.locator('.cm-lp-note-embed-title')).toHaveCount(0);
    await expect(embed).not.toContainText('Here#Section A');
    await expect(embed.locator('.cm-lp-note-embed-body h2')).toHaveText('Section A');
    await embed.hover();
    await embed.locator('.cm-lp-embed-open-btn').click();
    expect(await page.evaluate(() => window.__links)).toEqual(['Here#Section A']);
  });

  test('raw HTML renders through the sanitizer, block and inline', async ({ page }) => {
    await mount(page);
    await expect(page.locator('.cm-lp-html-block details summary')).toHaveText('More');
    await expect(page.locator('.cm-content')).not.toContainText('<details>');
    await expect(page.locator('.cm-lp-html-inline kbd')).toHaveText(['Ctrl', 'C']);
    expect(await lineText(page, 'Ctrl')).toBe('Line Ctrl + C and x.');
    // The planted attributes are gone: no data-* (the [data-action] dispatch
    // turns one into an app command) and no event handler.
    const planted = page.locator('.cm-lp-html-inline span');
    await expect(planted).toHaveText('x');
    expect(await planted.evaluate((el) => el.getAttributeNames())).toEqual([]);
    await planted.click();
    expect(await page.evaluate(() => window.__pwned)).toBeUndefined();

    // Summary toggles its details without dropping into the source.
    await page.locator('.cm-lp-html-block summary').click();
    await expect(page.locator('.cm-lp-html-block details')).toHaveAttribute('open', '');

    // Caret on the HTML line shows its source.
    await page.evaluate(() => {
      const v = window.__ed._view();
      v.focus();
      v.dispatch({ selection: { anchor: v.state.doc.toString().indexOf('<kbd>') + 2 } });
    });
    await expect.poll(() => lineText(page, 'Ctrl')).toContain('<kbd>Ctrl</kbd>');
  });

  test('footnote references and comments stay as faint source text', async ({ page }) => {
    await mount(page);
    expect(await lineText(page, 'Ref')).toBe('Ref[^1].');
    const ref = await page.locator('.cm-lp-footnote-ref').evaluate((el) => {
      const cs = getComputedStyle(el);
      return { align: cs.verticalAlign, bg: cs.backgroundColor };
    });
    expect(ref).toEqual({ align: 'super', bg: 'rgba(0, 0, 0, 0)' });
    // Not link-styled: the highlighter's inner link span inherits the faint color.
    const inner = await page.locator('.cm-lp-footnote-ref').evaluate((el) => [...el.querySelectorAll('*')].map((c) => {
      const cs = getComputedStyle(c);
      return cs.color === getComputedStyle(el).color && cs.textDecorationLine === 'none';
    }));
    expect(inner.length).toBeGreaterThan(0);
    // Faint like a comment, not the link color.
    const colors = await page.evaluate(() => [
      getComputedStyle(document.querySelector('.cm-lp-footnote-ref')).color,
      getComputedStyle(document.querySelector('.cm-lp-comment')).color,
    ]);
    expect(colors[0]).toBe(colors[1]);
    expect(inner.every(Boolean)).toBe(true);
    expect(await lineText(page, 'Seen')).toBe('Seen %%hidden%% text.');
    await expect(page.locator('.cm-lp-comment')).toHaveText('%%hidden%%');
  });

  test('kbd reads as inline code, not a hotkey chip', async ({ page }) => {
    await mount(page);
    const kbd = await page.locator('.cm-lp-html-inline kbd').first().evaluate((el) => {
      const cs = getComputedStyle(el);
      return { border: cs.borderTopWidth, mono: /mono/i.test(cs.fontFamily) };
    });
    expect(kbd).toEqual({ border: '0px', mono: true });
  });

  test('section embed is as tall as its content', async ({ page }) => {
    await mount(page);
    // .cm-content is pre-wrap: the newlines between rendered blocks used to
    // draw empty lines, doubling the embed's height.
    const body = page.locator('.cm-lp-note-embed.is-section .cm-lp-note-embed-body');
    await expect(body.locator('p')).toHaveText('From the section.');
    const fit = await body.evaluate((el) => {
      const kids = [...el.children].reduce((sum, c) => {
        const cs = getComputedStyle(c);
        return sum + c.getBoundingClientRect().height + parseFloat(cs.marginTop) + parseFloat(cs.marginBottom);
      }, 0);
      return el.getBoundingClientRect().height - kids;
    });
    expect(fit).toBeLessThan(2);
  });

  test('line positions stay in step with the DOM after block widgets', async ({ page }) => {
    await mount(page);
    // CM6 ignores block widget margins; a margin put the height map (gutter,
    // clicks) 16px per widget away from the drawn line.
    const drift = await page.evaluate(() => {
      const v = window.__ed._view();
      const pos = v.state.doc.toString().indexOf('End');
      const line = [...document.querySelectorAll('.cm-line')].find((l) => l.textContent === 'End');
      return Math.abs(v.lineBlockAt(pos).top + v.documentTop - line.getBoundingClientRect().top);
    });
    expect(drift).toBeLessThan(1);
  });

  test('fold arrows show on the hovered line, level with it', async ({ page }) => {
    await mount(page);
    const visible = () => page.evaluate(() => [...document.querySelectorAll('.cm-foldGutter .cm-fold-marker')]
      // Skip the gutter's hidden width spacer, which copies a marker.
      .filter((m) => m.closest('.cm-gutterElement').style.visibility !== 'hidden' && getComputedStyle(m).opacity === '1').length);
    expect(await visible()).toBe(0);
    const heading = page.locator('.cm-line', { hasText: 'After blocks' });
    await heading.hover();
    await expect.poll(visible).toBe(1);
    const tops = await page.evaluate(() => {
      const el = document.querySelector('.cm-foldGutter .cm-hover-line');
      const line = [...document.querySelectorAll('.cm-line')].find((l) => l.textContent === 'After blocks');
      return [el.getBoundingClientRect().top, line.getBoundingClientRect().top];
    });
    expect(Math.abs(tops[0] - tops[1])).toBeLessThan(1);
    await page.mouse.move(1, 1);
    await expect.poll(visible).toBe(0);
  });

  test('callout fold chevron sits right after the title', async ({ page }) => {
    await mount(page);
    const gap = await page.locator('.callout[data-callout="tip"] .callout-title').evaluate((t) => {
      const inner = t.querySelector('.callout-title-inner').getBoundingClientRect();
      const fold = t.querySelector('.callout-fold').getBoundingClientRect();
      return fold.left - inner.right;
    });
    expect(gap).toBeGreaterThanOrEqual(0);
    expect(gap).toBeLessThan(12);
  });

  test('a note opens with the caret after its frontmatter', async ({ page }) => {
    await mount(page);
    // Left at 0 (inside the hidden YAML) the first click revealed the YAML and
    // the caret landed lines above the pointer.
    const caret = await page.evaluate(() => {
      const v = window.__ed._view();
      return v.state.selection.main.head === v.state.doc.toString().indexOf('---\n\n') + 4;
    });
    expect(caret).toBe(true);
    await page.locator('.cm-line', { hasText: 'End' }).click();
    const line = await page.evaluate(() => {
      const v = window.__ed._view();
      return v.state.doc.lineAt(v.state.selection.main.head).text;
    });
    expect(line).toBe('End');
  });

  // The parser that bridges the time until the Rust one answers keeps its rules.
  test('tags and aliased links are read as the scanner reads them', async ({ page }) => {
    await mount(page);
    await page.evaluate(() => {
      const v = window.__ed._view();
      const insert = 'x\n\nA #हिन्दी “#quoted” é#no [s](#setup) &#39; end [[Here\\|shown]]\n';
      v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert }, selection: { anchor: 0 } });
    });
    await expect(page.locator('.cm-line', { hasText: 'shown' })).toHaveCount(1);
    expect(await page.locator('.cm-lp-tag').allTextContents()).toEqual(['#हिन्दी', '#quoted']);
    expect(await page.locator('.cm-lp-wikilink').allTextContents()).toEqual(['shown']);
  });
});
