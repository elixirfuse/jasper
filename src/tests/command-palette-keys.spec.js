// The command palette driven with real key presses in the REAL index.html, so
// the wiring in core/events.js and the document-level key handlers are part of
// what is tested. Only handleAction is replaced, to record what would run.
const { test, expect } = require('@playwright/test');

const input = page => page.locator('#cp-input');
const selected = page => page.locator('#cp-results .cp-item.selected');
const ran = page => page.evaluate(() => window.__ran);

async function openPalette(page) {
  await page.evaluate(() => openCommandPalette());
  await expect(input(page)).toBeFocused();
}

// Exactly one row is highlighted, it is the one aria-selected names, and it is
// inside the visible part of the list.
async function expectSelected(page, cmdId) {
  await expect(selected(page)).toHaveCount(1);
  await expect(selected(page)).toHaveAttribute('data-cmd-id', cmdId);
  const { aria, visible } = await page.evaluate(() => {
    const list = document.getElementById('cp-results');
    const box = list.getBoundingClientRect();
    const row = list.querySelector('.cp-item.selected').getBoundingClientRect();
    return {
      aria: [...list.querySelectorAll('[aria-selected="true"]')].map(el => el.dataset.cmdId),
      visible: row.top >= box.top - 1 && row.bottom <= box.bottom + 1,
    };
  });
  expect(aria).toEqual([cmdId]);
  expect(visible).toBe(true);
}

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  // No vault is open in the stub, so boot raises the vault manager over the page.
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(() => {
    closeVaultManager(true);
    window.__ran = [];
    window.__realHandleAction = handleAction;
    window.handleAction = action => { window.__ran.push(action); };
  });
});

test('Enter runs the highlighted command once and closes the palette', async ({ page }) => {
  await openPalette(page);
  await page.keyboard.type('open file recovery');
  await expectSelected(page, 'open-file-recovery');
  await page.keyboard.press('Enter');

  expect(await ran(page)).toEqual(['open-file-recovery']);
  await expect(page.locator('#command-palette-modal')).toBeHidden();
  expect(await page.evaluate(() => getRecentCommandIds()[0])).toBe('open-file-recovery');
});

test('arrows move the highlight, wrap, skip unavailable rows and scroll', async ({ page }) => {
  await openPalette(page);
  // Unavailable commands have no id; some available ones are listed after them.
  const ids = await page.evaluate(() =>
    [...document.querySelectorAll('#cp-results .cp-item')].map(el => el.dataset.cmdId));
  expect(ids.indexOf('')).toBeGreaterThan(0);
  expect(ids[ids.length - 1]).not.toBe('');
  const available = ids.filter(Boolean);

  await expectSelected(page, available[0]);
  for (const id of available.slice(1)) {
    await page.keyboard.press('ArrowDown');
    await expectSelected(page, id);
  }
  await page.keyboard.press('ArrowDown');
  await expectSelected(page, available[0]);
  await page.keyboard.press('ArrowUp');
  await expectSelected(page, available[available.length - 1]);
  await page.keyboard.press('ArrowUp');
  await expectSelected(page, available[available.length - 2]);

  // A new query starts again at its first result, in view.
  await page.keyboard.type('o');
  await expectSelected(page, await page.locator('#cp-results .cp-item').first().getAttribute('data-cmd-id'));

  await input(page).fill('');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  expect(await ran(page)).toEqual([available[2]]);
});

test('Enter does nothing on an empty list or an unavailable result', async ({ page }) => {
  await openPalette(page);
  await page.keyboard.type('zzqqxx');
  await expect(page.locator('#cp-results .cp-empty')).toBeVisible();
  for (const key of ['ArrowDown', 'ArrowUp', 'Enter']) await page.keyboard.press(key);
  await expect(selected(page)).toHaveCount(0);

  await input(page).fill('unfold all headings');
  await expect(page.locator('#cp-results .cp-item').first()).toHaveClass(/cp-item-unimplemented/);
  await expect(selected(page)).toHaveCount(0);
  await page.keyboard.press('Enter');

  expect(await ran(page)).toEqual([]);
  await expect(page.locator('#command-palette-modal')).toBeVisible();
});

test('keys that belong to an IME composition are ignored', async ({ page }) => {
  await openPalette(page);
  await page.evaluate(() => {
    window.__composing = [];
    document.addEventListener('keydown', e => window.__composing.push(e.isComposing), true);
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Input.imeSetComposition', { text: 'open', selectionStart: 4, selectionEnd: 4 });
  const first = await selected(page).getAttribute('data-cmd-id');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  expect(await page.evaluate(() => window.__composing)).toEqual([true, true]);
  await expectSelected(page, first);

  // WebKit ends the composition before the Enter that commits it: only the
  // legacy key code still tells.
  await cdp.send('Input.insertText', { text: 'open' });
  await page.evaluate(() => document.getElementById('cp-input').dispatchEvent(
    new KeyboardEvent('keydown', { key: 'Enter', keyCode: 229, bubbles: true, cancelable: true })));
  expect(await ran(page)).toEqual([]);

  await page.keyboard.press('Enter');
  expect(await ran(page)).toHaveLength(1);
});

test('Enter does not also click the element that had the focus before', async ({ page }) => {
  await page.evaluate(() => {
    const row = document.createElement('div');
    row.className = 'file-item';
    row.id = 'focused-row';
    row.tabIndex = 0;
    row.textContent = 'row';
    row.addEventListener('click', () => window.__ran.push('row clicked'));
    document.body.appendChild(row);
    row.focus();
  });
  await openPalette(page);
  await page.keyboard.type('open settings');
  await page.keyboard.press('Enter');
  await expect(page.locator('#focused-row')).toBeFocused();
  expect(await ran(page)).toEqual(['open-settings']);
});

test('Enter runs a plugin command through the real dispatcher', async ({ page }) => {
  await page.evaluate(() => {
    window.handleAction = window.__realHandleAction;
    window.__pluginApp = new window.__obsidianModule.App();
    window.__pluginApp.commands.addCommand({
      id: 'demo:hello', name: 'Demo: say hello', callback: () => window.__ran.push('demo:hello'),
    });
  });
  await openPalette(page);
  await page.keyboard.type('demo: say hello');
  await expectSelected(page, 'demo:hello');
  await page.keyboard.press('Enter');
  expect(await ran(page)).toEqual(['demo:hello']);
});
