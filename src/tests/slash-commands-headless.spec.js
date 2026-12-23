// Obsidian-parity Slash Commands headless acceptance tests.
// Drives real keystrokes against the real bundled CM6 editor and slash_commands.js.

const { test, expect } = require('@playwright/test');

async function loadHarness(page, enabled = true) {
  await page.goto('/tests/slash-commands-headless.html');
  await page.waitForFunction(() => window.__ready === true);
  await page.evaluate((on) => {
    localStorage.removeItem('jasper.recent-commands');
    state.corePluginStates['slash-commands'] = on;
    window.__mountSlashEditor('');
  }, enabled);
}

test.describe('slash commands — headless', () => {
  test('core plugin toggle gates opening and live-disabling closes popover', async ({ page }) => {
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await loadHarness(page, false);

    await page.keyboard.type('/');
    await page.waitForTimeout(80);
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    await page.evaluate(() => {
      state.corePluginStates['slash-commands'] = true;
      window.__mountSlashEditor('');
    });
    await page.keyboard.type('/');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(1);

    await page.evaluate(() => {
      state.corePluginStates['slash-commands'] = false;
      syncSlashCommandsUi();
    });
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
    expect(errors).toEqual([]);
  });

  test('trigger boundaries: start/whitespace, blocked mid-word, //, space, code, selection, setDoc', async ({ page }) => {
    await loadHarness(page, true);

    // Line start
    await page.keyboard.type('/');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(1);

    // Trailing space closes
    await page.keyboard.type(' ');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    // After whitespace opens
    await page.keyboard.type('hello /');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(1);

    // Second slash closes
    await page.keyboard.type('/');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    // Mid-word foo/bar does not open
    await page.evaluate(() => window.__mountSlashEditor(''));
    await page.keyboard.type('foo/bar');
    await page.waitForTimeout(80);
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    // URL https:// does not open
    await page.evaluate(() => window.__mountSlashEditor(''));
    await page.keyboard.type('https://');
    await page.waitForTimeout(80);
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    // Programmatic setDoc and cursor movement onto /bold do not open
    await page.evaluate(() => {
      const h = getEditorHandle('leaf-1');
      h.setDoc('/bold');
      const view = h._view();
      view.dispatch({ selection: { anchor: 5 } });
      h.focus();
    });
    await page.waitForTimeout(80);
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    // Inside fenced code block does not open
    await page.evaluate(() => window.__mountSlashEditor(''));
    await page.keyboard.type('```');
    await page.keyboard.press('Enter');
    await page.keyboard.type('/bold');
    await page.waitForTimeout(80);
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);

    // Non-empty selection closes open popover
    await page.evaluate(() => window.__mountSlashEditor(''));
    await page.keyboard.type('/');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(1);
    await page.keyboard.press('Shift+ArrowLeft');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
  });

  test('fuzzy filtering, highlighting, prefix split, XSS escaping, hotkeys, empty auto-close', async ({ page }) => {
    await loadHarness(page, true);

    await page.evaluate(() => {
      window._pluginCommands.set('xss-test:cmd', {
        id: 'xss-test:cmd',
        name: 'Café: Crème <img src=x onerror="window.__xss=1"> brûlée',
        callback: () => {},
      });
    });

    // Prefix split + diacritic folding + XSS escaping
    await page.keyboard.type('/creme');
    const firstItem = page.locator('.slash-command-suggest .suggestion-item').first();
    await expect(firstItem.locator('.suggestion-prefix')).toHaveText('Café');
    await expect(firstItem.locator('.suggestion-highlight').first()).toContainText('Crème');
    await expect(page.locator('.slash-command-suggest img')).toHaveCount(0);
    expect(await page.evaluate(() => window.__xss)).toBeUndefined();

    // Hotkey badge shown for bound command, omitted for explicitly unbound
    await page.evaluate(() => window.__mountSlashEditor(''));
    await page.keyboard.type('/toggle');
    const boldRow = page.locator('.slash-command-suggest .suggestion-item', { hasText: 'Toggle bold' });
    await expect(boldRow.locator('.suggestion-hotkey')).toHaveCount(1);
    const italicRow = page.locator('.slash-command-suggest .suggestion-item', { hasText: 'Toggle italic' });
    await expect(italicRow.locator('.suggestion-hotkey')).toHaveCount(0);

    // Empty match closes, Backspace re-opens
    await page.keyboard.type('zzzzzz');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
    for (let i = 0; i < 6; i++) await page.keyboard.press('Backspace');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(1);
  });

  test('keyboard navigation (Arrow wrap, Ctrl+N/P, Home/End, PageDown/Up, Escape, Enter, Tab) and mouse click', async ({ page }) => {
    await loadHarness(page, true);

    await page.keyboard.type('/');
    const items = page.locator('.slash-command-suggest .suggestion-item');
    const count = await items.count();
    expect(count).toBeGreaterThan(5);

    // Wrap up from 0 -> last
    await page.keyboard.press('ArrowUp');
    await expect(items.nth(count - 1)).toHaveClass(/is-selected/);

    // Wrap down from last -> 0
    await page.keyboard.press('ArrowDown');
    await expect(items.nth(0)).toHaveClass(/is-selected/);

    // Ctrl+n / Ctrl+p
    await page.keyboard.press('Control+n');
    await expect(items.nth(1)).toHaveClass(/is-selected/);
    await page.keyboard.press('Control+p');
    await expect(items.nth(0)).toHaveClass(/is-selected/);

    // End / Home
    await page.keyboard.press('End');
    await expect(items.nth(count - 1)).toHaveClass(/is-selected/);
    await page.keyboard.press('Home');
    await expect(items.nth(0)).toHaveClass(/is-selected/);

    // PageDown / PageUp
    await page.keyboard.press('PageDown');
    const afterPgDn = await page.evaluate(() => {
      const all = [...document.querySelectorAll('.slash-command-suggest .suggestion-item')];
      return all.findIndex(el => el.classList.contains('is-selected'));
    });
    expect(afterPgDn).toBeGreaterThan(0);
    await page.keyboard.press('PageUp');
    await expect(items.nth(0)).toHaveClass(/is-selected/);

    // Escape closes and preserves text
    await page.keyboard.press('Escape');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
    expect(await page.evaluate(() => getEditorHandle('leaf-1').getDoc())).toBe('/');

    // Tab accepts suggestion
    await page.keyboard.type('bold');
    await expect(page.locator('.slash-command-suggest .suggestion-item').first()).toContainText('Toggle bold');
    await page.keyboard.press('Tab');
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
    expect(await page.evaluate(() => getEditorHandle('leaf-1').getDoc())).toBe('****');

    // Mouse click executes and keeps editor focused
    await page.evaluate(() => window.__mountSlashEditor(''));
    await page.keyboard.type('/strike');
    await page.locator('.slash-command-suggest .suggestion-item').first().click();
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
    expect(await page.evaluate(() => getEditorHandle('leaf-1').getDoc())).toBe('~~~~');
    expect(await page.evaluate(() => getEditorHandle('leaf-1')._view().hasFocus)).toBe(true);
  });

  test('executes editor commands (heading, checkbox, callout, table, code block, footnote, date)', async ({ page }) => {
    await loadHarness(page, true);

    const runSlash = async (query) => {
      await page.evaluate(() => window.__mountSlashEditor(''));
      await page.keyboard.type('/' + query);
      await page.keyboard.press('Enter');
      return page.evaluate(() => getEditorHandle('leaf-1').getDoc());
    };

    expect(await runSlash('heading2')).toBe('## ');
    expect(await runSlash('checkbox')).toBe('- [ ] ');
    expect(await runSlash('callout')).toBe('> [!note]\n> ');
    expect(await runSlash('table')).toBe('| Column 1 | Column 2 |\n| --- | --- |\n|  |  |');
    expect(await runSlash('codeblock')).toBe('```\n\n```');
    expect(await runSlash('footnote')).toBe('[^1]\n\n[^1]: ');
    expect(await runSlash('date')).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });

  test('MRU recency ordering and plugin checkCallback gating/execution', async ({ page }) => {
    await loadHarness(page, true);

    await page.evaluate(() => {
      window.__pluginRuns = 0;
      window._pluginCommands.set('hidden:cmd', {
        id: 'hidden:cmd',
        name: 'Hidden Plugin Command',
        checkCallback: () => false,
      });
      window._pluginCommands.set('visible:cmd', {
        id: 'visible:cmd',
        name: 'Zebra Plugin Command',
        checkCallback: (checking) => {
          if (checking) return true;
          window.__pluginRuns++;
          return true;
        },
      });
    });

    await page.keyboard.type('/');
    await expect(page.locator('.slash-command-suggest .suggestion-item', { hasText: 'Hidden Plugin Command' })).toHaveCount(0);
    await page.keyboard.type('zebra');
    await page.keyboard.press('Enter');
    expect(await page.evaluate(() => window.__pluginRuns)).toBe(1);

    // Re-open empty `/` — Zebra Plugin Command should now be first via MRU
    await page.keyboard.type('/');
    await expect(page.locator('.slash-command-suggest .suggestion-item').first()).toContainText('Zebra Plugin Command');
  });

  test('viewport flip-above positioning near bottom edge and cleanup on unmountEditor', async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 320 });
    await loadHarness(page, true);

    // Fill lines to push cursor near the bottom of the 320px viewport
    await page.evaluate(() => {
      const h = window.__mountSlashEditor('\n'.repeat(10));
      const view = h._view();
      view.dispatch({ selection: { anchor: view.state.doc.length } });
      h.focus();
    });
    await page.keyboard.type('/');
    const box = await page.locator('.slash-command-suggest').boundingBox();
    expect(box).not.toBeNull();
    expect(box.y).toBeGreaterThanOrEqual(8);
    expect(box.y + box.height).toBeLessThanOrEqual(312);

    // Unmounting editor closes the popover cleanly
    await page.evaluate(() => unmountEditor('leaf-1'));
    await expect(page.locator('.slash-command-suggest')).toHaveCount(0);
  });

  test('block insert commands start and end on their own line', async ({ page }) => {
    await loadHarness(page, true);
    // `|` marks the caret (or `[...]` the selection), before and after.
    const run = (fn, marked) => page.evaluate(({ fn: name, marked: m }) => {
      const from = m.search(/[|[]/);
      const ranged = m[from] === '[';
      const to = ranged ? m.indexOf(']') - 1 : from;
      window.__mountSlashEditor(m.replace(/[|[\]]/g, ''));
      const view = getEditorHandle('leaf-1')._view();
      view.dispatch({ selection: { anchor: from, head: to } });
      window[name](view);
      const sel = view.state.selection.main;
      const doc = view.state.doc.toString();
      return { doc, at: doc.slice(0, sel.from) + '|' + (sel.empty ? '' : doc.slice(sel.from, sel.to) + '|') + doc.slice(sel.to) };
    }, { fn, marked });

    const T = '| Column 1 | Column 2 |\n| --- | --- |\n|  |  |';
    const cases = [
      // An empty line: as before.
      ['_insertCodeBlock', '|', '```\n|\n```'],
      ['_insertMathBlock', '|', '$$\n|\n$$'],
      ['_insertCallout', '|', '> [!note]\n> |'],
      ['_insertHorizontalRule', '|', '---\n|'],
      ['_insertCodeBlock', 'text\n|', 'text\n```\n|\n```'],
      // The end of a text line.
      ['_insertCodeBlock', 'text|', 'text\n```\n|\n```'],
      ['_insertMathBlock', 'text|', 'text\n$$\n|\n$$'],
      ['_insertCallout', 'text|', 'text\n> [!note]\n> |'],
      ['_insertHorizontalRule', 'text|', 'text\n\n---\n|'],
      // Right below one: `---` would still turn it into a heading.
      ['_insertHorizontalRule', 'text\n|', 'text\n\n---\n|'],
      ['_insertHorizontalRule', 'text\n\n|', 'text\n\n---\n|'],
      // The middle of a line: what follows must not join the block.
      ['_insertCodeBlock', 'te|xt', 'te\n```\n|\n```\nxt'],
      ['_insertMathBlock', 'te|xt', 'te\n$$\n|\n$$\nxt'],
      ['_insertCallout', 'te|xt', 'te\n> [!note]\n> |\n\nxt'],
      ['_insertHorizontalRule', 'te|xt', 'te\n\n---\n|xt'],
      ['_insertCodeBlock', '|text', '```\n|\n```\ntext'],
      // Text on the next line would join a quote; a fence keeps it out itself.
      ['_insertCallout', 'text|\nmore', 'text\n> [!note]\n> |\n\nmore'],
      ['_insertCallout', '|\n\nmore', '> [!note]\n> |\n\nmore'],
      ['_insertCodeBlock', 'text|\nmore', 'text\n```\n|\n```\nmore'],
      // A selection becomes the body.
      ['_insertCodeBlock', 'a [b] c', 'a \n```\nb|\n```\n c'],
      ['_insertCallout', 'a [b] c', 'a \n> [!note]\n> b|\n\n c'],
      // An indented empty line: four spaces before `---` are code, not a rule.
      ['_insertHorizontalRule', '    |', '    \n---\n|'],
      ['_insertCodeBlock', '  |', '  ```\n|\n```'],
    ];
    for (const [fn, before, after] of cases) {
      expect((await run(fn, before)).at, `${fn} at ${JSON.stringify(before)}`).toBe(after);
    }
    const tables = [
      ['|', T], ['text|', 'text\n\n' + T], ['text\n|', 'text\n\n' + T], ['te|xt', 'te\n\n' + T + '\n\nxt'],
      ['text|\nmore', 'text\n\n' + T + '\n\nmore'], ['|\n\nmore', T + '\n\nmore'],
    ];
    for (const [before, doc] of tables) {
      const got = await run('_insertTable', before);
      expect(got.doc, `table at ${JSON.stringify(before)}`).toBe(doc);
      expect(got.at).toContain('| |Column 1| |');
    }
  });
});
