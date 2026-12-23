const { test, expect } = require('@playwright/test');

const SAMPLE_DOC = [
  '---',
  'title: Test Note',
  '---',
  '',
  '# Title Heading',
  '## ',
  '',
  'Adjacent **first**, **second** and *italic* and ~~strike~~ and `code` and ==highlight== and ==🔴 重要なテキスト==.',
  '',
  '- [ ] todo item',
  '- [x] done item',
  '- bullet item',
  '1. ordered item',
  '',
  'Link [[Target|Alias]] and [[Missing]] and [Docs](https://example.com) and #rust/live and %%secret%%.',
  '',
  '---',
  '',
  '> [!tip] Fast',
  '> Rust powered',
  '',
  '| Name | Score |',
  '| :--- | ---: |',
  '| Alice | **100** |',
  '',
  '```js',
  'const x = 1;',
  '```',
  '',
  'End line',
].join('\n');

test.describe('Obsidian-parity Live Preview — headless', () => {
  test('renders blocks & inlines, hides/reveals on focus, handles clicks & Rust reconciliation', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/live-preview-headless.html');

    await page.evaluate((initialDoc) => {
      window.__events = { links: [], tags: [], externals: [], rustCalls: 0 };
      window.__ed = JasperEditor.create(document.getElementById('host'), {
        initialDoc,
        mode: 'live',
        onLinkClick: (href) => window.__events.links.push(href),
        onTagClick: (tag) => window.__events.tags.push(tag),
        onExternalLinkClick: (url) => window.__events.externals.push(url),
        parseLivePreview: async (content) => {
          window.__events.rustCalls++;
          // Simulate Rust resolving Target -> Notes/Target.md and Missing -> null,
          // keeping the live fallback AST structure while testing async reconciliation.
          return {
            doc: null,
            resolved_links: { Target: 'Notes/Target.md', Missing: null },
            resource_prefix: 'jasper-vault://tok/',
          };
        },
      });
    }, SAMPLE_DOC);

    // Wait for async Rust reconciliation effect to apply .is-unresolved.
    await page.waitForSelector('.cm-lp-wikilink.is-unresolved', { timeout: 5000 });

    // 1. Live mode class + frontmatter fold + headings + empty heading marker preserved.
    await expect(page.locator('.cm-live-preview')).toHaveCount(1);
    await expect(page.locator('.cm-lp-frontmatter-fold')).toHaveCount(1);
    await expect(page.locator('.cm-lp-h1')).toContainText('Title Heading');
    expect(await page.locator('.cm-lp-h1').textContent()).not.toContain('# ');
    await expect(page.locator('.cm-lp-h2')).toContainText('##');

    // 2. Adjacent bold delimiters do not cross-match; red highlight + CJK alignment.
    const strongTexts = await page.locator('.cm-lp-strong').allTextContents();
    expect(strongTexts).toEqual(['first', 'second']);
    await expect(page.locator('.cm-lp-em')).toHaveText('italic');
    await expect(page.locator('.cm-lp-strike')).toHaveText('strike');
    await expect(page.locator('.cm-lp-inline-code')).toHaveText('code');
    await expect(page.locator('.cm-lp-hl-red')).toHaveText('重要なテキスト');

    // 3. Comment shown faint even when unfocused (Obsidian's live preview).
    await expect(page.locator('.cm-lp-comment')).toHaveText('%%secret%%');

    // 4. Bullet, ordered, and interactive task checkbox toggling.
    await expect(page.locator('.cm-lp-bullet')).toHaveCount(1);
    await expect(page.locator('.cm-lp-list-number')).toContainText('1.');
    const checkboxes = page.locator('input.task-list-item-checkbox');
    await expect(checkboxes).toHaveCount(2);
    expect(await checkboxes.first().isChecked()).toBe(false);
    await checkboxes.first().click();
    expect(await page.evaluate(() => window.__ed.getDoc())).toContain('- [x] todo item');

    // 5. Wikilinks, external link, and tag clicks.
    const aliasLink = page.locator('.cm-lp-wikilink', { hasText: 'Alias' });
    await expect(aliasLink).toBeVisible();
    await aliasLink.click();
    await page.locator('.cm-lp-link', { hasText: 'Docs' }).click();
    await page.locator('.cm-lp-tag', { hasText: '#rust/live' }).click();
    const ev = await page.evaluate(() => window.__events);
    expect(ev.links).toEqual(['Target']);
    expect(ev.externals).toEqual(['https://example.com']);
    expect(ev.tags).toEqual(['rust/live']);
    expect(ev.rustCalls).toBeGreaterThan(0);

    // 6. Code block flair & HR & Callout & Table widgets.
    await expect(page.locator('.code-block-flair')).toHaveText('JavaScript');
    await expect(page.locator('.cm-lp-hr hr')).toHaveCount(1);
    await expect(page.locator('.cm-callout .callout[data-callout="tip"]')).toHaveCount(1);
    await expect(page.locator('.cm-table-widget table')).toHaveCount(1);

    // 7. Click table cell '**100**' -> reveals raw table and places caret at cell start.
    await page.locator('.cm-table-widget td', { hasText: '100' }).click();
    await expect(page.locator('.cm-table-widget')).toHaveCount(0);
    const caretSlice = await page.evaluate(() => {
      const v = window.__ed._view();
      const pos = v.state.selection.main.head;
      return v.state.doc.sliceString(pos, pos + 7);
    });
    expect(caretSlice).toBe('**100**');

    // 8. Move cursor into heading 1 -> reveals '# ' marker; move into red highlight -> reveals swatch; move into comment -> reveals '.cm-lp-comment'.
    await page.evaluate(() => {
      const v = window.__ed._view();
      const doc = v.state.doc.toString();
      v.focus();
      v.dispatch({ selection: { anchor: doc.indexOf('# Title Heading') + 3 } });
    });
    await expect(page.locator('.cm-lp-h1')).toContainText('# Title Heading');

    await page.evaluate(() => {
      const v = window.__ed._view();
      const doc = v.state.doc.toString();
      v.focus();
      v.dispatch({ selection: { anchor: doc.indexOf('重要なテキスト') + 1 } });
    });
    await expect(page.locator('.cm-highlight-color-widget[data-highlight="red"]')).toHaveCount(1);

    await page.evaluate(() => {
      const v = window.__ed._view();
      const doc = v.state.doc.toString();
      v.focus();
      v.dispatch({ selection: { anchor: doc.indexOf('%%secret%%') + 3 } });
    });
    await expect(page.locator('.cm-lp-comment')).toContainText('%%secret%%');

    // 9. Mode switch: live -> source -> live preserves doc.
    const docBefore = await page.evaluate(() => window.__ed.getDoc());
    await page.evaluate(() => window.__ed.reconfigure({ mode: 'source' }));
    await expect(page.locator('.cm-live-preview')).toHaveCount(0);
    await page.evaluate(() => window.__ed.reconfigure({ mode: 'live' }));
    await expect(page.locator('.cm-live-preview')).toHaveCount(1);
    expect(await page.evaluate(() => window.__ed.getDoc())).toBe(docBefore);

    expect(consoleErrors).toEqual([]);
  });

  test('note, video, audio and PDF embeds settle instead of "Loading…" forever', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    // A vault-relative src would load against the app origin before the
    // resource prefix arrives. jasper-vault:// itself cannot load headless.
    const appOriginMedia = [];
    page.on('request', r => { if (/\/tests\/(clip|song|doc)\./.test(r.url())) appOriginMedia.push(r.url()); });
    await page.goto('/tests/live-preview-headless.html');

    const doc = ['Intro line', '', '![[Note]]', '', '![[clip.mp4]]', '', '![[song.mp3]]', '', '![[doc.pdf]]', '', 'End'].join('\n');
    await page.evaluate((initialDoc) => {
      window.__rendered = [];
      // Stand-in for pdf.js: the widget must hand it the vault URL.
      window._renderPdfPreview = async (src) => {
        window.__pdfSrc = src;
        const c = document.createElement('canvas');
        c.className = 'pdf-embed-canvas';
        return c;
      };
      window.__ed = JasperEditor.create(document.getElementById('host'), {
        initialDoc,
        mode: 'live',
        onLinkClick: () => {},
        parseLivePreview: async () => ({
          doc: null,
          resolved_links: {
            Note: 'Notes/Note.md',
            'clip.mp4': 'media/clip.mp4',
            'song.mp3': 'media/song.mp3',
            'doc.pdf': 'media/doc.pdf',
          },
          resource_prefix: 'jasper-vault://tok/',
        }),
        renderMarkdown: async (rel, subpath) => {
          window.__rendered.push([rel, subpath]);
          return '<p>embedded body</p>';
        },
      });
    }, doc);

    // Note embed: rendered through the callback, not a never-sent globalThis.api call.
    await expect(page.locator('.cm-lp-note-embed-body')).toHaveText('embedded body');
    expect(await page.evaluate(() => window.__rendered)).toEqual([['Notes/Note.md', null]]);

    // Media: real <video>/<audio> elements on the vault URL, never a note card.
    await expect(page.locator('.cm-lp-media-embed video')).toHaveAttribute('src', 'jasper-vault://tok/media/clip.mp4');
    await expect(page.locator('.cm-lp-media-embed audio')).toHaveAttribute('src', 'jasper-vault://tok/media/song.mp3');
    await expect(page.locator('.cm-lp-media-embed.is-pdf .pdf-embed-canvas')).toHaveCount(1);
    expect(await page.evaluate(() => window.__pdfSrc)).toBe('jasper-vault://tok/media/doc.pdf');
    await expect(page.locator('.cm-lp-note-embed')).toHaveCount(1);
    await expect(page.getByText('Loading…')).toHaveCount(0);

    expect(appOriginMedia).toEqual([]);
    expect(consoleErrors.filter(m => !m.includes('ERR_UNKNOWN_URL_SCHEME'))).toEqual([]);
  });

  test('nested list items indent one step per level, by nesting not by column count', async ({ page }) => {
    await page.goto('/tests/live-preview-headless.html');
    // 2-space bullets, a 3-space ordered child and a tab-indented child: each
    // is one level deeper than its parent, whatever its whitespace width.
    const doc = ['- top', '  - two', '    - three', '1. num', '   1. child', '- tab', '\t- tabbed', '', 'after'].join('\n');
    await page.evaluate((initialDoc) => {
      JasperEditor.create(document.getElementById('host'), {
        initialDoc,
        mode: 'live',
        parseLivePreview: async () => ({ doc: null, resolved_links: {}, resource_prefix: null }),
      });
    }, doc);
    await page.waitForSelector('.cm-lp-list-indent');
    const rows = await page.evaluate(() => [...document.querySelectorAll('.cm-lp-list-line')].map((line) => {
      const indent = line.querySelector('.cm-lp-list-indent');
      return {
        text: line.textContent.trim(),
        depth: line.style.getPropertyValue('--lp-list-depth'),
        width: indent ? Math.round(indent.getBoundingClientRect().width) : 0,
      };
    }));
    const step = await page.evaluate(() => parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--prose-list-indent')));
    expect(step).toBe(24);
    expect(rows.map((r) => [r.depth, r.width])).toEqual([
      ['0', 0], ['1', step], ['2', 2 * step], ['0', 0], ['1', step], ['0', 0], ['1', step],
    ]);
  });

  // Mounts `doc` with link callbacks recorded in window.__calls.
  async function mountDoc(page, doc, extra = '') {
    await page.goto('/tests/live-preview-headless.html');
    await page.evaluate(({ initialDoc, setup }) => {
      window.__calls = { link: [], external: [] };
      if (setup) (0, eval)(setup);
      window.__ed = JasperEditor.create(document.getElementById('host'), {
        initialDoc,
        mode: 'live',
        onLinkClick: (h) => window.__calls.link.push(h),
        onExternalLinkClick: (h) => window.__calls.external.push(h),
        renderMarkdownFragment: async () => window.__fragment || '',
        parseLivePreview: async () => ({ doc: null, resolved_links: {}, resource_prefix: 'jasper-vault://tok/' }),
      });
    }, { initialDoc: doc, setup: extra });
  }
  const caret = (page) => page.evaluate(() => window.__ed._view().state.selection.main.head);

  test('markers show after a mouse click, once the button is released', async ({ page }) => {
    await mountDoc(page, 'first line\n\nsome **bold** text here');
    const line = page.locator('.cm-line').nth(2);
    await expect(line).toHaveText('some bold text here');
    const box = await page.locator('.cm-lp-strong').boundingBox();
    const y = box.y + box.height / 2;
    await page.mouse.click(box.x + box.width / 2, y);
    await expect(line).toHaveText('some **bold** text here');

    // A drag keeps the text still until it ends.
    await page.locator('.cm-line').first().click();
    await expect(line).toHaveText('some bold text here');
    await page.mouse.move(box.x + 2, y);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width - 2, y, { steps: 4 });
    await page.waitForTimeout(50);
    await expect(line).toHaveText('some bold text here');
    await page.mouse.up();
    await expect(line).toHaveText('some **bold** text here');

    // The reveal must not break a double click's word selection.
    await page.locator('.cm-line').first().click();
    await expect(line).toHaveText('some bold text here');
    const again = await page.locator('.cm-lp-strong').boundingBox();
    await page.mouse.dblclick(again.x + again.width / 2, y);
    const sel = await page.evaluate(() => {
      const v = window.__ed._view();
      const m = v.state.selection.main;
      return v.state.sliceDoc(m.from, m.to);
    });
    expect(sel).toBe('bold');
  });

  test('a block click puts the caret at the block after the text above it moved', async ({ page }) => {
    // Each entry: the source of a block, and what is clicked to edit it.
    const cases = [
      ['> [!note] T\n> body', '.cm-callout .cm-lp-edit-btn'],
      ['> [!note] T\n> body', '.cm-callout .callout-content'],
      ['$$\nx\n$$', '.cm-lp-math-block .cm-lp-edit-btn'],
      ['$$\nx\n$$', '.cm-lp-math-block'],
      ['mid $y$ end', '.cm-lp-math-inline'],
      ['![[pic.png]]', '.cm-lp-image-embed.cm-embed-block .cm-lp-edit-btn'],
      ['in ![[pic.png]] line', 'span.cm-lp-image-embed .cm-lp-edit-btn'],
      ['![[Note]]', '.cm-lp-note-embed .cm-lp-edit-btn'],
      ['![[a.mp3]]', '.cm-lp-media-embed .cm-lp-edit-btn'],
      ['```plug\nq\n```', '.cm-lp-plugin-block .cm-lp-edit-btn'],
      ['| A | B |\n|---|---|\n| 1 | 2 |', '.cm-table-widget .cm-lp-edit-btn'],
    ];
    for (const [src, selector] of cases) {
      const setup = "window._pluginCodeBlockLanguages = () => new Set(['plug']); window._renderPluginCodeBlock = async () => {};";
      await mountDoc(page, 'intro\n\n' + src + '\n\nend', setup);
      await page.waitForTimeout(40); // the async parse has landed
      const got = await page.evaluate(({ sel, src: block }) => {
        const v = window.__ed._view();
        v.dispatch({ changes: { from: 0, insert: 'x'.repeat(20) } });
        document.querySelector(sel).click();
        // Inline widgets sit inside their line, blocks at its start.
        const at = v.state.doc.toString().indexOf(block) + Math.max(0, block.search(/\$y\$|!\[\[pic/));
        return { caret: v.state.selection.main.head, at };
      }, { sel: selector, src });
      expect(got.caret, selector).toBe(got.at);
    }
  });

  test('a block click after text above was deleted does not point past the end', async ({ page }) => {
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await mountDoc(page, 'a long introduction that will go away\n\n> [!note] T\n> body\n');
    await page.evaluate(() => {
      const v = window.__ed._view();
      v.dispatch({ changes: { from: 0, to: 37 } });
      document.querySelector('.cm-callout .cm-lp-edit-btn').click();
    });
    expect(errors).toEqual([]);
    expect(await caret(page)).toBe(2);
  });

  test('the edit button under an open math block still goes to its start', async ({ page }) => {
    await mountDoc(page, 'intro\n\n$$\nx\n$$\n\nend');
    await page.locator('.cm-line').first().click();
    await page.evaluate(() => {
      const v = window.__ed._view();
      v.focus();
      v.dispatch({ selection: { anchor: 10 } });
    });
    await page.locator('.cm-lp-math-block .cm-lp-edit-btn').dispatchEvent('click');
    expect(await caret(page)).toBe(7);
  });

  test('a wikilink in a table cell opens; other cell text still places the caret', async ({ page }) => {
    await mountDoc(page, 'para\n\n| A | [[Head]] |\n|---|---|\n| one | see [[Linked\\|label]] |\n\nend');
    await page.locator('.cm-line').first().click(); // an earlier click elsewhere
    await page.locator('.cm-table-widget td .cm-lp-wikilink').click();
    await page.locator('.cm-table-widget th .cm-lp-wikilink').click();
    expect(await page.evaluate(() => window.__calls.link)).toEqual(['Linked', 'Head']);
    await expect(page.locator('.cm-table-widget')).toHaveCount(1);
    await page.locator('.cm-table-widget td', { hasText: 'one' }).click();
    await expect(page.locator('.cm-table-widget')).toHaveCount(0);
    const at = await caret(page);
    expect(await page.evaluate((p) => window.__ed._view().state.sliceDoc(p, p + 3), at)).toBe('one');
  });

  test('percent-encoded note links are decoded, as the reading view does', async ({ page }) => {
    await mountDoc(page, 'para\n\n[one](My%20Note.md)\n\n[two](100%.md)\n\n[[50%20off]]');
    await page.locator('.cm-lp-link', { hasText: 'one' }).click();
    await page.locator('.cm-line').first().click();
    await page.locator('.cm-lp-link', { hasText: 'two' }).click();
    await page.locator('.cm-line').first().click();
    await page.locator('.cm-lp-wikilink').click();
    // A literal % is legal in a wikilink, so that one is left alone.
    expect(await page.evaluate(() => window.__calls.link)).toEqual(['My Note.md', '100%.md', '50%20off']);
  });

  test('links inside rendered HTML and callouts go where the same Markdown link goes', async ({ page }) => {
    await mountDoc(page, [
      'para', '',
      '<div><a href="mailto:a@b.c">mail</a> <a href="My%20Note.md">note</a> <a href="https://x.test/a%20b">web</a></div>', '',
      '> [!note] T', '> body', '', 'end',
    ].join('\n'), // The app's sanitizer keeps data-wikilink (reading_view.js).
    "window._sanitizeHtml = (h) => DOMPurify.sanitize(h, { ALLOW_DATA_ATTR: false, ADD_ATTR: ['data-wikilink'] });" +
    "window.__fragment = '<p><a href=\"mailto:c@d.e\">write</a> <a data-wikilink=\"50%20off\" href=\"50%20off\">wiki</a></p>';");
    await expect(page.locator('.cm-callout a')).toHaveCount(2);
    await page.locator('.cm-lp-html a', { hasText: 'mail' }).click();
    await page.locator('.cm-lp-html a', { hasText: 'note' }).click();
    await page.locator('.cm-lp-html a', { hasText: 'web' }).click();
    await page.locator('.cm-callout a', { hasText: 'write' }).click();
    await page.locator('.cm-callout a', { hasText: 'wiki' }).click();
    // The sanitizer drops these; plant them to show the handler holds alone.
    await page.evaluate(() => {
      for (const href of ['javascript:window.__pwned=1', 'java\tscript:window.__pwned=1', 'smb://host/share', 'file:///etc/passwd']) {
        const a = document.createElement('a');
        a.setAttribute('href', href);
        document.querySelector('.cm-lp-html-block').appendChild(a);
        a.click();
      }
    });
    const calls = await page.evaluate(() => window.__calls);
    expect(calls.external).toEqual(['mailto:a@b.c', 'mailto:c@d.e']);
    expect(calls.link.slice(0, 3)).toEqual(['My Note.md', 'https://x.test/a%20b', '50%20off']);
    expect(await page.evaluate(() => window.__pwned)).toBeUndefined();
  });
});
