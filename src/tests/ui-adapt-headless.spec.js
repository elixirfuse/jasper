// Behavioral and layout regression guards for Jasper's adaptive pass:
//   1. Narrow viewport (640x700 & 480x700): sidebars float as overlay drawers,
//      leaving >= 550px for #workspace-root-mount at 640px; RTL flips drawer
//      anchor edge; opening one drawer collapses the other; clicking the
//      workspace or pressing Escape dismisses an open drawer; zero horizontal
//      overflow on document, header bar, and status bar.
//   2. Narrow Settings modal (520x700): .settings-modal stacks vertically,
//      .settings-sidebar spans full modal width, .settings-tablist switches to
//      horizontal row scrolling, with zero horizontal overflow.
//   3. Desktop (1280x800): sidebars stay in-flow (position: static), both can
//      remain open simultaneously, and .settings-modal stays row-oriented.
//   4. Coarse-pointer and no-hover media queries are present in base.css,
//      layout.css, and components.css.

const fs = require('node:fs');
const path = require('node:path');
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

test.describe('UI adaptive regressions', () => {
  test.beforeEach(async ({ page }) => {
    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    await page.waitForTimeout(300);
  });

  test('narrow viewports use overlay sidebar drawers with mutual exclusion, RTL alignment, dismiss, and no overflow', async ({ page }) => {
    await page.setViewportSize({ width: 640, height: 700 });
    await page.evaluate(() => setLeftPanel(true));
    await page.waitForTimeout(100);

    const ltrState = await page.evaluate(() => {
      const mount = document.getElementById('workspace-root-mount');
      const left = document.getElementById('left-panel');
      const bodyArea = document.querySelector('.body-area');
      const header = document.querySelector('.header-bar');
      const status = document.querySelector('.status-bar');
      const leftRect = left.getBoundingClientRect();
      const bodyRect = bodyArea.getBoundingClientRect();
      return {
        mountWidth: mount.getBoundingClientRect().width,
        leftPos: getComputedStyle(left).position,
        leftEdgeDelta: Math.abs(leftRect.left - bodyRect.left),
        docOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
        headerOverflow: header ? header.scrollWidth - header.clientWidth : 0,
        statusOverflow: status ? status.scrollWidth - status.clientWidth : 0,
      };
    });
    expect(ltrState.leftPos).toBe('absolute');
    expect(ltrState.mountWidth).toBeGreaterThanOrEqual(550);
    expect(ltrState.leftEdgeDelta).toBeLessThanOrEqual(2);
    expect(ltrState.docOverflow).toBeLessThanOrEqual(1);
    expect(ltrState.headerOverflow).toBeLessThanOrEqual(1);
    expect(ltrState.statusOverflow).toBeLessThanOrEqual(1);

    // RTL anchors left-panel drawer to the right edge of .body-area.
    await page.evaluate(() => document.documentElement.setAttribute('dir', 'rtl'));
    const rtlDelta = await page.evaluate(() => {
      const leftRect = document.getElementById('left-panel').getBoundingClientRect();
      const bodyRect = document.querySelector('.body-area').getBoundingClientRect();
      return Math.abs(leftRect.right - bodyRect.right);
    });
    expect(rtlDelta).toBeLessThanOrEqual(2);
    await page.evaluate(() => document.documentElement.removeAttribute('dir'));

    // Opening right drawer auto-collapses left drawer.
    await page.evaluate(() => setRightPanel(true));
    const afterSwap = await page.evaluate(() => ({
      leftCollapsed: document.getElementById('left-panel').classList.contains('collapsed'),
      rightCollapsed: document.getElementById('right-panel').classList.contains('collapsed'),
      rightPos: getComputedStyle(document.getElementById('right-panel')).position,
    }));
    expect(afterSwap.leftCollapsed).toBe(true);
    expect(afterSwap.rightCollapsed).toBe(false);
    expect(afterSwap.rightPos).toBe('absolute');

    // Escape dismisses open drawer when no modal/menu is open.
    await page.keyboard.press('Escape');
    const afterEscape = await page.evaluate(() => ({
      leftCollapsed: document.getElementById('left-panel').classList.contains('collapsed'),
      rightCollapsed: document.getElementById('right-panel').classList.contains('collapsed'),
    }));
    expect(afterEscape.leftCollapsed).toBe(true);
    expect(afterEscape.rightCollapsed).toBe(true);

    // Clicking inside #workspace-root-mount dismisses open drawer.
    await page.evaluate(() => setLeftPanel(true));
    await page.locator('#workspace-root-mount').click({ position: { x: 400, y: 200 } });
    const afterClick = await page.evaluate(() => ({
      leftCollapsed: document.getElementById('left-panel').classList.contains('collapsed'),
      rightCollapsed: document.getElementById('right-panel').classList.contains('collapsed'),
    }));
    expect(afterClick.leftCollapsed).toBe(true);
    expect(afterClick.rightCollapsed).toBe(true);

    // Check 480x700 viewport for zero horizontal overflow.
    await page.setViewportSize({ width: 480, height: 700 });
    await page.waitForTimeout(100);
    const narrow480 = await page.evaluate(() => {
      const header = document.querySelector('.header-bar');
      const status = document.querySelector('.status-bar');
      return {
        docOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
        headerOverflow: header ? header.scrollWidth - header.clientWidth : 0,
        statusOverflow: status ? status.scrollWidth - status.clientWidth : 0,
        charDisplay: getComputedStyle(document.getElementById('char-count')).display,
      };
    });
    expect(narrow480.docOverflow).toBeLessThanOrEqual(1);
    expect(narrow480.headerOverflow).toBeLessThanOrEqual(1);
    expect(narrow480.statusOverflow).toBeLessThanOrEqual(1);
    expect(narrow480.charDisplay).toBe('none');
  });

  test('narrow Settings modal (520x700) stacks vertically with horizontal tablist and no overflow', async ({ page }) => {
    await page.setViewportSize({ width: 520, height: 700 });
    await page.locator('[data-action="open-settings"]').first().click();
    await page.waitForTimeout(150);

    const metrics = await page.evaluate(() => {
      const modal = document.querySelector('.settings-modal');
      const sidebar = document.querySelector('.settings-sidebar');
      const tablist = document.querySelector('.settings-tablist');
      const mRect = modal.getBoundingClientRect();
      const sRect = sidebar.getBoundingClientRect();
      return {
        modalDir: getComputedStyle(modal).flexDirection,
        modalWidth: mRect.width,
        sidebarWidth: sRect.width,
        tablistDir: getComputedStyle(tablist).flexDirection,
        modalOverflow: modal.scrollWidth - modal.clientWidth,
        docOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      };
    });
    expect(metrics.modalDir).toBe('column');
    expect(Math.abs(metrics.modalWidth - metrics.sidebarWidth)).toBeLessThanOrEqual(4);
    expect(metrics.tablistDir).toBe('row');
    expect(metrics.modalOverflow).toBeLessThanOrEqual(1);
    expect(metrics.docOverflow).toBeLessThanOrEqual(1);
  });

  test('desktop viewport (1280x800) keeps in-flow sidebars simultaneously open and row-oriented Settings modal', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.evaluate(() => {
      setLeftPanel(true);
      setRightPanel(true);
    });
    await page.waitForTimeout(100);

    const sidebars = await page.evaluate(() => {
      const left = document.getElementById('left-panel');
      const right = document.getElementById('right-panel');
      return {
        leftPos: getComputedStyle(left).position,
        rightPos: getComputedStyle(right).position,
        leftCollapsed: left.classList.contains('collapsed'),
        rightCollapsed: right.classList.contains('collapsed'),
      };
    });
    expect(sidebars.leftPos).toBe('static');
    expect(sidebars.rightPos).toBe('static');
    expect(sidebars.leftCollapsed).toBe(false);
    expect(sidebars.rightCollapsed).toBe(false);

    await page.locator('[data-action="open-settings"]').first().click();
    await page.waitForTimeout(100);
    const modalDir = await page.evaluate(() => getComputedStyle(document.querySelector('.settings-modal')).flexDirection);
    expect(modalDir).toBe('row');
  });

  test('coarse-pointer and no-hover media queries are defined across base, layout, and components CSS', async () => {
    const stylesDir = path.join(__dirname, '..', 'styles');
    const base = fs.readFileSync(path.join(stylesDir, 'base.css'), 'utf8');
    const layout = fs.readFileSync(path.join(stylesDir, 'layout.css'), 'utf8');
    const components = fs.readFileSync(path.join(stylesDir, 'components.css'), 'utf8');

    expect(base).toMatch(/@media\s*\(pointer:\s*coarse\)/);
    expect(layout).toMatch(/@media\s*\(hover:\s*none\)/);
    expect(layout).toMatch(/@media\s*\(pointer:\s*coarse\)/);
    expect(components).toMatch(/@media\s*\(hover:\s*none\)/);
    expect(components).toMatch(/@media\s*\(pointer:\s*coarse\)/);
  });
});
