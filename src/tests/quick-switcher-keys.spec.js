// The quick switcher driven with real key presses in the REAL index.html, so
// the document-level key handlers in core/events.js are part of what is tested.
// Companion of command-palette-keys.spec.js.
const { test, expect } = require('@playwright/test');

const input = page => page.locator('#qs-input');
const selected = page => page.locator('#qs-results .qs-item.selected');
const ran = page => page.evaluate(() => window.__ran);

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  // No vault is open in the stub, so boot raises the vault manager over the page.
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(() => {
    closeVaultManager(true);
    window.__ran = [];
    window.openFileInEditor = (name, path) => { window.__ran.push(path); };
    VAULT.length = 0;
    for (let i = 0; i < 60; i++) VAULT.push({ type: 'file', name: `note${i}.md`, rel_path: `dir/note${i}.md` });

    // What had the focus before the switcher opened: a file-tree row.
    const row = document.createElement('div');
    row.className = 'file-item';
    row.id = 'focused-row';
    row.tabIndex = 0;
    row.textContent = 'row';
    row.addEventListener('click', () => window.__ran.push('row clicked'));
    document.body.appendChild(row);
    row.focus();
  });
});

async function openSwitcher(page) {
  await page.evaluate(() => openQuickSwitcher());
  await expect(input(page)).toBeFocused();
}

test('Enter opens the highlighted note and does not click the row that had the focus', async ({ page }) => {
  await openSwitcher(page);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(page.locator('#quick-switcher-modal')).toBeHidden();
  await expect(page.locator('#focused-row')).toBeFocused();
  expect(await ran(page)).toEqual(['dir/note2.md']);
});

test('Enter in pick mode picks once and does not click the row either', async ({ page }) => {
  await page.evaluate(() => openQuickSwitcher({
    onPick: (file, opts) => window.__ran.push(`${file.rel_path} mod=${opts.modKey}`),
  }));
  await expect(input(page)).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(page.locator('#focused-row')).toBeFocused();
  expect(await ran(page)).toEqual(['dir/note1.md mod=false']);
});

test('keys that belong to an IME composition are ignored', async ({ page }) => {
  await openSwitcher(page);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Input.imeSetComposition', { text: 'note', selectionStart: 4, selectionEnd: 4 });
  const first = await selected(page).getAttribute('data-path');
  await page.keyboard.press('ArrowDown');
  expect(await selected(page).getAttribute('data-path')).toBe(first);
  await page.keyboard.press('Enter');
  expect(await ran(page)).toEqual([]);

  // WebKit ends the composition before the Enter that commits it: only the
  // legacy key code still tells.
  await cdp.send('Input.insertText', { text: 'note' });
  await page.evaluate(() => document.getElementById('qs-input').dispatchEvent(
    new KeyboardEvent('keydown', { key: 'Enter', keyCode: 229, bubbles: true, cancelable: true })));
  expect(await ran(page)).toEqual([]);

  await page.keyboard.press('Enter');
  expect(await ran(page)).toEqual([first]);
});

test('a new query shows its first result after the list was scrolled', async ({ page }) => {
  await openSwitcher(page);
  await page.keyboard.press('ArrowUp'); // wraps to the last row
  await expect(selected(page)).toHaveAttribute('data-path', 'dir/note59.md');
  expect(await page.evaluate(() => document.getElementById('qs-results').scrollTop)).toBeGreaterThan(0);

  await page.keyboard.type('n');
  await expect(selected(page)).toHaveAttribute('data-path', 'dir/note0.md');
  expect(await page.evaluate(() => document.getElementById('qs-results').scrollTop)).toBe(0);
});
