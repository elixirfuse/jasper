// Security headless test — the Obsidian shim's setIcon() SVG innerHTML sink.
// A plugin registers icons via addIcon(id, svg); setIcon(el, id) writes that
// SVG to el.innerHTML. Plugins run at full privilege, but a plugin that
// forwards untrusted vault text into an icon SVG must not create a live XSS
// sink — setIcon sanitizes with DOMPurify's SVG profile before injection
// (§8 defense-in-depth, same "sanitize at the sink" contract as reading_view).
//
// The HTML page loads vendor/purify.min.js + js/obsidian/ui.js standalone,
// drives addIcon/setIcon, and sets window.__TEST_RESULT__ = 'PASS' | 'FAIL'.

const { test, expect } = require('@playwright/test');

test.describe('Obsidian shim setIcon — SVG sanitize at innerHTML sink', () => {
  test('strips <script>/onload from plugin SVG, keeps benign icon', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
    page.on('pageerror', err => { pageErrors.push(err.message); });

    await page.goto('/tests/obsidian-ui-headless.html');

    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
    );

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }

    if (consoleErrors.length > 0 || pageErrors.length > 0) {
      console.log('  Console errors:', consoleErrors);
      console.log('  Page errors:', pageErrors);
    }

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});

// The rest runs in the real index.html, so menus go through the app's own
// context menu.
const openApp = async (page) => {
  await page.goto('/index.html');
  await page.evaluate(() => { window.__pluginApp = new window.__obsidianModule.App(); });
};

test('plugin menus show fragment titles and what is checked', async ({ page }) => {
  await openApp(page);
  const r = await page.evaluate(() => {
    const { Menu } = window.__obsidianModule;
    const frag = document.createDocumentFragment();
    frag.append('Sort by ', Object.assign(document.createElement('b'), { textContent: '<i>name</i>' }));
    let hidden = 0;
    const menu = new Menu()
      .addItem(i => i.setTitle(frag).setChecked(true))
      .addItem(i => i.setTitle('Plain').setChecked(false));
    menu.onHide(() => hidden++);
    const read = el => [...el.querySelectorAll('.context-menu-item')].map(b => ({
      text: b.textContent, role: b.getAttribute('role'), checked: b.getAttribute('aria-checked'),
      mark: (b.querySelector('.context-menu-check')?.getBoundingClientRect().width || 0) > 0,
      html: !!b.querySelector('i'),
    }));
    const host = document.getElementById('context-menu');
    menu.showAtPosition({ x: 20, y: 20 });
    const inApp = read(host);
    menu.close();
    const closed = host.classList.contains('hidden') && hidden === 1;
    // Without the app's menu element the shim draws its own.
    host.remove();
    menu.showAtPosition({ x: 20, y: 20 });
    const own = [...document.querySelectorAll('.plugin-menu .menu-item')].map(b => [b.textContent, b.classList.contains('is-checked')]);
    menu.close();
    return { inApp, closed, own, ownGone: !document.querySelector('.plugin-menu') };
  });
  expect(r).toEqual({
    inApp: [
      { text: 'Sort by <i>name</i>', role: 'menuitemcheckbox', checked: 'true', mark: true, html: false },
      { text: 'Plain', role: 'menuitem', checked: null, mark: false, html: false },
    ],
    closed: true,
    own: [['Sort by <i>name</i>', true], ['Plain', false]],
    ownGone: true,
  });
});

test('AbstractInputSuggest: getValue, setValue, onSelect, and late answers', async ({ page }) => {
  await openApp(page);
  const r = await page.evaluate(async () => {
    const { AbstractInputSuggest } = window.__obsidianModule;
    const tick = () => new Promise(res => setTimeout(res, 10));
    const asked = [];
    let answer = null;
    class Folders extends AbstractInputSuggest {
      getSuggestions(q) { asked.push(q); return answer ? new Promise(res => { answer = res; }) : ['Notes', 'Nested']; }
    }
    const run = async (el, type) => {
      document.body.appendChild(el);
      const picked = [];
      const s = new Folders(window.__pluginApp, el);
      const chained = s.onSelect((value, evt) => { picked.push([value, evt.key]); s.setValue(value + '/'); }) === s;
      type('N');
      el.dispatchEvent(new Event('input'));
      await tick();
      const open = s.isOpen;
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
      return { chained, open, picked, value: s.getValue(), closed: !s.isOpen, s };
    };
    const input = document.createElement('input');
    const a = await run(input, t => { input.value = t; });
    const div = Object.assign(document.createElement('div'), { contentEditable: 'true' });
    const b = await run(div, t => { div.textContent = t; });
    // Closed before the answer came.
    answer = true;
    input.dispatchEvent(new Event('input'));
    a.s.close();
    answer(['Late']);
    await tick();
    const late = a.s.isOpen;
    delete a.s; delete b.s;
    return { a, b, late, asked, inputText: input.value, divText: div.textContent };
  });
  const one = { chained: true, open: true, picked: [['Notes', 'Enter']], value: 'Notes/', closed: true };
  expect(r).toEqual({ a: one, b: one, late: false, asked: ['N', 'N', 'Notes/'], inputText: 'Notes/', divText: 'Notes/' });
});

test('keys that belong to an input method choose nothing in a suggestion list', async ({ page }) => {
  await openApp(page);
  const r = await page.evaluate(async () => {
    const { SuggestModal, AbstractInputSuggest } = window.__obsidianModule;
    const chosen = [];
    class Pick extends SuggestModal {
      getSuggestions(q) { return q === 'none' ? [] : ['one', 'two']; }
      onChooseSuggestion(v, evt) { chosen.push([v, evt.type]); }
    }
    const key = (el, init, keyCode) => {
      const e = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init });
      if (keyCode) Object.defineProperty(e, 'keyCode', { value: keyCode });
      el.dispatchEvent(e);
      return e.defaultPrevented;
    };
    const out = {};
    const modal = new Pick(window.__pluginApp);
    modal.open();
    await new Promise(res => setTimeout(res, 20));
    out.composing = key(modal.inputEl, { key: 'Enter', isComposing: true });
    out.arrow = key(modal.inputEl, { key: 'ArrowDown', isComposing: true });
    out.code229 = key(modal.inputEl, { key: 'Enter' }, 229);
    out.untouched = chosen.length === 0;
    modal.selectActiveSuggestion(new MouseEvent('click'));
    out.active = [...chosen];

    const empty = new Pick(window.__pluginApp);
    empty.emptyStateText = 'Nothing';
    empty.open();
    empty.inputEl.value = 'none';
    empty.inputEl.dispatchEvent(new Event('input'));
    await new Promise(res => setTimeout(res, 20));
    out.empty = empty.resultContainerEl.textContent;
    let told = 0;
    empty.onNoSuggestion = () => { told++; };
    empty.inputEl.dispatchEvent(new Event('input'));
    await new Promise(res => setTimeout(res, 20));
    out.told = told;
    empty.close();

    const input = document.body.appendChild(document.createElement('input'));
    const picked = [];
    class S extends AbstractInputSuggest {
      getSuggestions() { return ['x']; }
      selectSuggestion(v) { picked.push(v); this.close(); }
    }
    new S(window.__pluginApp, input);
    input.dispatchEvent(new Event('input'));
    await new Promise(res => setTimeout(res, 20));
    out.popover = [key(input, { key: 'Enter', isComposing: true }), key(input, { key: 'Enter' }, 229), picked.length];
    key(input, { key: 'Enter' });
    out.picked = picked;
    return out;
  });
  expect(r).toEqual({
    composing: false, arrow: false, code229: false, untouched: true, active: [['one', 'click']],
    empty: 'Nothing', told: 1, popover: [false, false, 0], picked: ['x'],
  });
});

test('Keymap.isModEvent names the pane to open, and getLeaf takes every answer', async ({ page }) => {
  await openApp(page);
  const r = await page.evaluate(() => {
    const { Keymap, ColorComponent } = window.__obsidianModule;
    const click = init => new MouseEvent('click', init);
    state.workspace = createEmptyWorkspace();
    renderWorkspaceTree();
    const leaf = state.workspace.root;
    const tabs = leaf.tabs.length;
    window.__pluginApp.workspace.getLeaf('window');
    const color = new ColorComponent(document.createElement('div')).setValue('#0a80ff');
    return {
      none: [Keymap.isModEvent(undefined), Keymap.isModEvent(null), Keymap.isModEvent(click({})), Keymap.isModEvent(click({ altKey: true }))],
      tab: [Keymap.isModEvent(click({ ctrlKey: true })), Keymap.isModEvent(click({ metaKey: true })), Keymap.isModEvent(click({ button: 1 }))],
      split: Keymap.isModEvent(click({ metaKey: true, altKey: true })),
      window: Keymap.isModEvent(click({ metaKey: true, altKey: true, shiftKey: true })),
      modifier: [Keymap.isModifier(click({ metaKey: true }), 'Mod'), Keymap.isModifier(click({ button: 1 }), 'Mod')],
      newTab: leaf.tabs.length - tabs,
      rgb: color.getValueRgb(),
    };
  });
  expect(r).toEqual({
    none: [false, false, false, false], tab: ['tab', 'tab', 'tab'], split: 'split', window: 'window',
    modifier: [true, false], newTab: 1, rgb: { r: 10, g: 128, b: 255 },
  });
});
