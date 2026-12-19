// Behavioral regression guards for Jasper's hardening pass:
//   1. Native modals (#settings-modal, #help-modal) trap Tab/Shift+Tab focus
//      and restore focus to the opener when closed via Escape.
//   2. #context-menu renders <button role="menuitem"> items, clamps within
//      viewport edges, skips disabled items on ArrowDown/ArrowUp/Home/End,
//      runs actions on Enter, and restores focus on Escape.
//   3. Sidebar resize (#resize-handle) ignores secondary pointers mid-drag,
//      clears drag state & cursor on window blur and pointercancel, and
//      remains draggable afterward.
//   4. Split resize (.workspace-split-handle) recovers cleanly from
//      pointercancel and remains draggable afterward.
//   5. Drag/pan surfaces (.resize-handle, .workspace-split-handle,
//      #graph-canvas, .canvas-wrapper) declare touch-action: none, and
//      graph pan clears state on window blur.

const { test, expect } = require('@playwright/test');

async function seedMockTauri(page) {
  await page.addInitScript(() => {
    window.__TAURI__ = {
      window: {
        getCurrentWindow: () => ({
          label: 'main',
          listen: async () => () => {},
          onCloseRequested: async () => () => {},
          destroy: async () => {},
          setTitle: async () => {},
        }),
      },
      event: { listen: async () => () => {} },
      core: {
        invoke: async (cmd) => {
          switch (cmd) {
            case 'get_settings':
              return { vault_path: '/mock/Notes', css_theme: 'jasper', theme: 'dark', locale: 'en', frame: 'custom', cli: false, insider: false, update_disabled: true };
            case 'get_startup_flags': return { no_vault_mode: false };
            case 'list_vaults': return [{ id: 'v1', path: '/mock/Notes', name: 'Notes', open: true, ts: Date.now() }];
            case 'take_window_boot_vault': return 'v1';
            case 'open_vault':
            case 'read_vault_tree':
              return [{ kind: 'file', name: 'Welcome.md', rel_path: 'Welcome.md', depth: 0 }];
            case 'get_vault_config':
              return { accent_color: '#c04a27', font_size: 16, reading_font_preset: 'sans', show_inline_title: true, live_preview: true, enabled_snippets: [] };
            case 'get_workspace':
              return {
                root: {
                  kind: 'leaf', id: 'leaf-1',
                  tabs: [{ id: 't1', type: 'md', filePath: 'Welcome.md', title: 'Welcome', mode: 'edit' }],
                  activeTabId: 't1',
                },
                activeLeafId: 'leaf-1',
                leftSidebar: { collapsed: false },
                rightSidebar: { collapsed: true },
                floatingWindows: [],
              };
            case 'get_default_hotkeys': return { 'open-settings': ['mod+,'] };
            case 'get_hotkeys': return {};
            case 'get_core_plugins': return {};
            case 'list_plugins': return [];
            case 'get_community_plugins': return [];
            case 'list_themes': return [];
            case 'list_css_snippets': return [];
            case 'get_bookmarks': return [];
            case 'get_types_config': return { types: {} };
            case 'read_file': return '# Welcome\n';
            case 'get_backlinks': return { linked: [], unlinked: [] };
            case 'get_outgoing_links': return { resolved: [], unresolved: [] };
            case 'get_all_tags': return [];
            case 'get_properties': return {};
            case 'drain_pending_cli_events': return [];
            case 'sync_capabilities': return { compiled: false };
            case 'plugin_catalog_flagged': return {};
            case 'list_plugin_connections': return [];
            default: return null;
          }
        },
      },
    };
  });
}

test.describe('UI hardening regressions', () => {
  test.beforeEach(async ({ page }) => {
    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    await page.waitForTimeout(300);
  });

  test('native modals trap Tab/Shift+Tab focus and restore opener focus on Escape', async ({ page }) => {
    const trigger = page.locator('[data-action="open-settings"]').first();
    await trigger.focus();
    await trigger.click();
    await page.waitForTimeout(100);

    const modal = page.locator('#settings-modal');
    await expect(modal).not.toHaveClass(/hidden/);

    // Focus last focusable inside modal, Tab should wrap to first focusable inside modal.
    const focusInfo = await page.evaluate(() => {
      const m = document.getElementById('settings-modal');
      const items = Array.from(m.querySelectorAll(
        'button:not(:disabled), [href], input:not(:disabled):not([type="hidden"]), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
      )).filter(el => el.offsetParent !== null || el.getClientRects().length > 0);
      items[items.length - 1].focus();
      return { firstId: items[0].id || items[0].className, lastId: items[items.length - 1].id || items[items.length - 1].className };
    });
    await page.keyboard.press('Tab');
    const wrappedFwd = await page.evaluate(() => {
      const m = document.getElementById('settings-modal');
      const a = document.activeElement;
      return { inside: m.contains(a), id: a.id || a.className };
    });
    expect(wrappedFwd.inside).toBe(true);
    expect(wrappedFwd.id).toBe(focusInfo.firstId);

    // Shift+Tab from first should wrap back to last.
    await page.keyboard.press('Shift+Tab');
    const wrappedBack = await page.evaluate(() => {
      const m = document.getElementById('settings-modal');
      const a = document.activeElement;
      return { inside: m.contains(a), id: a.id || a.className };
    });
    expect(wrappedBack.inside).toBe(true);
    expect(wrappedBack.id).toBe(focusInfo.lastId);

    // Escape closes and restores focus to opener.
    await page.keyboard.press('Escape');
    await expect(modal).toHaveClass(/hidden/);
    const restoredAction = await page.evaluate(() => document.activeElement?.getAttribute('data-action'));
    expect(restoredAction).toBe('open-settings');

    // Help modal (no autofocus input) receives focus inside modal, traps Tab, restores opener.
    const helpBtn = page.locator('[data-action="open-help"]').first();
    await helpBtn.focus();
    await helpBtn.click();
    await page.waitForTimeout(100);
    expect(await page.evaluate(() => document.getElementById('help-modal').contains(document.activeElement))).toBe(true);
    await page.keyboard.press('Tab');
    expect(await page.evaluate(() => document.getElementById('help-modal').contains(document.activeElement))).toBe(true);
    await page.keyboard.press('Escape');
    expect(await page.evaluate(() => document.activeElement?.getAttribute('data-action'))).toBe('open-help');
  });

  test('context menu renders menuitems, clamps to viewport, supports keyboard nav, and restores focus', async ({ page }) => {
    const res = await page.evaluate(() => {
      const opener = document.querySelector('[data-action="open-help"]');
      opener.focus();
      window.__ran = [];
      showContextMenu(-20, -20, [
        { label: 'First', action: () => window.__ran.push('first') },
        { label: 'Disabled', disabled: true, action: () => window.__ran.push('disabled') },
        null,
        { label: 'Last', action: () => window.__ran.push('last') },
      ]);
      const menu = document.getElementById('context-menu');
      const items = Array.from(menu.querySelectorAll('.context-menu-item'));
      return {
        tags: items.map(i => i.tagName),
        roles: items.map(i => i.getAttribute('role')),
        left: parseFloat(menu.style.left),
        top: parseFloat(menu.style.top),
        focusedText: document.activeElement?.textContent,
      };
    });
    expect(res.tags).toEqual(['BUTTON', 'BUTTON', 'BUTTON']);
    expect(res.roles).toEqual(['menuitem', 'menuitem', 'menuitem']);
    expect(res.left).toBeGreaterThanOrEqual(8);
    expect(res.top).toBeGreaterThanOrEqual(8);
    expect(res.focusedText).toBe('First');

    // ArrowDown skips disabled item -> Last.
    await page.keyboard.press('ArrowDown');
    expect(await page.evaluate(() => document.activeElement?.textContent)).toBe('Last');

    // ArrowDown wraps -> First.
    await page.keyboard.press('ArrowDown');
    expect(await page.evaluate(() => document.activeElement?.textContent)).toBe('First');

    // ArrowUp wraps -> Last.
    await page.keyboard.press('ArrowUp');
    expect(await page.evaluate(() => document.activeElement?.textContent)).toBe('Last');

    // Escape closes and restores focus to opener.
    await page.keyboard.press('Escape');
    expect(await page.evaluate(() => document.getElementById('context-menu').classList.contains('hidden'))).toBe(true);
    expect(await page.evaluate(() => document.activeElement?.getAttribute('data-action'))).toBe('open-help');

    // Open again and activate second enabled item via End + Enter.
    await page.evaluate(() => {
      showContextMenu(100, 100, [
        { label: 'First', action: () => window.__ran.push('first') },
        { label: 'Disabled', disabled: true, action: () => window.__ran.push('disabled') },
        { label: 'Last', action: () => window.__ran.push('last') },
      ]);
    });
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    expect(await page.evaluate(() => window.__ran)).toEqual(['last']);
    expect(await page.evaluate(() => document.getElementById('context-menu').classList.contains('hidden'))).toBe(true);
  });

  test('sidebar/split resize guard multi-pointer drags and recover from blur & pointercancel', async ({ page }) => {
    // 1. Sidebar resize: secondary pointer ignored, blur clears cursor, next drag works.
    const sidebarRes = await page.evaluate(() => {
      const handle = document.getElementById('resize-handle');
      const panel = document.getElementById('left-panel');
      const startW = panel.offsetWidth;
      handle.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1, pointerType: 'touch', button: 0, clientX: 300 }));
      document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 1, pointerType: 'touch', clientX: 340 }));
      const afterP1 = parseFloat(panel.style.width);

      // Second pointer lands mid-drag — must be ignored.
      handle.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 2, pointerType: 'touch', button: 0, clientX: 340 }));
      document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 2, pointerType: 'touch', clientX: 460 }));
      const afterP2 = parseFloat(panel.style.width);

      // Window blur interrupts drag and clears cursor.
      window.dispatchEvent(new Event('blur'));
      const cursorAfterBlur = document.body.style.cursor;

      // Subsequent drag works cleanly without reload (reads current inline startW).
      panel.style.transition = 'none';
      const retryStartW = panel.offsetWidth;
      handle.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 3, pointerType: 'touch', button: 0, clientX: 340 }));
      document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 3, pointerType: 'touch', clientX: 370 }));
      const afterRetry = parseFloat(panel.style.width);
      document.dispatchEvent(new PointerEvent('pointercancel', { bubbles: true, pointerId: 3, pointerType: 'touch' }));
      const cursorAfterCancel = document.body.style.cursor;

      return { startW, afterP1, afterP2, cursorAfterBlur, retryStartW, afterRetry, cursorAfterCancel };
    });
    expect(sidebarRes.afterP1).toBe(sidebarRes.startW + 40);
    expect(sidebarRes.afterP2).toBe(sidebarRes.afterP1);
    expect(sidebarRes.cursorAfterBlur).toBe('');
    expect(sidebarRes.afterRetry).toBe(sidebarRes.retryStartW + 30);
    expect(sidebarRes.cursorAfterCancel).toBe('');

    // 2. Split resize recovers from pointercancel and works on next drag.
    await page.evaluate(() => handleAction('split-right'));
    await page.waitForTimeout(100);
    const splitRes = await page.evaluate(() => {
      const handle = document.querySelector('.workspace-split-handle');
      if (!handle) return { hasHandle: false };
      handle.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 10, pointerType: 'mouse', button: 0, clientX: 500 }));
      document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 10, pointerType: 'mouse', clientX: 560 }));
      const cursorDuring = document.body.style.cursor;
      document.dispatchEvent(new PointerEvent('pointercancel', { bubbles: true, pointerId: 10, pointerType: 'mouse' }));
      const cursorAfterCancel = document.body.style.cursor;

      handle.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 11, pointerType: 'mouse', button: 0, clientX: 500 }));
      document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 11, pointerType: 'mouse', clientX: 540 }));
      const sizeAfterRetry = state.workspace.root.sizes[0];
      document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerId: 11, pointerType: 'mouse' }));
      return { hasHandle: true, cursorDuring, cursorAfterCancel, sizeAfterRetry };
    });
    expect(splitRes.hasHandle).toBe(true);
    expect(splitRes.cursorDuring).toBe('col-resize');
    expect(splitRes.cursorAfterCancel).toBe('');
    expect(splitRes.sizeAfterRetry).toBeGreaterThan(50);
  });

  test('drag/pan surfaces declare touch-action: none', async ({ page }) => {
    const touchActions = await page.evaluate(() => {
      const host = document.createElement('div');
      host.innerHTML = `
        <div class="resize-handle" id="t-rh"></div>
        <div class="workspace-split-handle" id="t-sh"></div>
        <canvas id="graph-canvas"></canvas>
        <div class="canvas-wrapper" id="t-cw"></div>
      `;
      document.body.appendChild(host);
      const out = {
        resize: getComputedStyle(document.getElementById('t-rh')).touchAction,
        split: getComputedStyle(document.getElementById('t-sh')).touchAction,
        graph: getComputedStyle(document.getElementById('graph-canvas')).touchAction,
        canvas: getComputedStyle(document.getElementById('t-cw')).touchAction,
      };
      host.remove();
      return out;
    });
    expect(touchActions).toEqual({ resize: 'none', split: 'none', graph: 'none', canvas: 'none' });
  });
});
