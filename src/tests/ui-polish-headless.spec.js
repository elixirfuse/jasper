// Regression guards for Jasper's UI polish pass:
//   1. Zero undefined CSS variables across src/styles/*.css (excluding dynamic
//      runtime properties set from JS/inline styles).
//   2. No unconditional @media (prefers-reduced-motion: reduce) rule in
//      base.css blocking the user's Settings -> Reduce motion = Off override.
//   3. Right-panel tab strip scrolls instead of clipping/crushing icons at
//      narrow sidebar widths.
//   4. Panel tool buttons meet WCAG 2.2 SC 2.5.8 (>= 24x24px).
//   5. Active tab connects flush into the editor surface (margin-bottom: -1px,
//      .tab-bar aligned to flex-end).
//   6. Left and right sidebar dock active buttons share identical active colors.
//   7. Range slider uses custom appearance: none; color input is circular.
//   8. Command palette shortcut chip renders a non-transparent pill background
//      and valid font-family on .cp-item-unimplemented .cp-item-shortcut::after.

const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..', '..');
const STYLES = path.join(ROOT, 'src', 'styles');

const DYNAMIC_PREFIXES = [
  '--cm-', '--lp-', '--swatch', '--depth', '--outline-depth',
  '--pele-', '--calendar-', '--kanban-',
];

test.describe('UI polish static guards', () => {
  test('zero undefined CSS variables across src/styles/*.css', () => {
    const files = fs.readdirSync(STYLES).filter(f => f.endsWith('.css'));
    const defined = new Set();
    const refs = [];

    for (const file of files) {
      const css = fs.readFileSync(path.join(STYLES, file), 'utf8')
        .replace(/\/\*[\s\S]*?\*\//g, '');
      for (const m of css.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)) {
        defined.add(m[1]);
      }
      const lines = css.split('\n');
      lines.forEach((line, idx) => {
        for (const m of line.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)\s*(,|\))/g)) {
          refs.push({ file, line: idx + 1, name: m[1] });
        }
      });
    }

    const undefinedRefs = refs.filter(
      r => !defined.has(r.name) && !DYNAMIC_PREFIXES.some(p => r.name.startsWith(p)),
    );
    expect(undefinedRefs, 'undefined CSS variable references').toEqual([]);
  });

  test('base.css has no unconditional prefers-reduced-motion rule blocking override', () => {
    const css = fs.readFileSync(path.join(STYLES, 'base.css'), 'utf8')
      .replace(/\/\*[\s\S]*?\*\//g, '');
    const blocks = [...css.matchAll(/@media\s*\(\s*prefers-reduced-motion\s*:\s*reduce\s*\)\s*\{([\s\S]*?)\n\}/g)];
    expect(blocks.length, 'expected one reduced-motion media block').toBe(1);
    expect(blocks[0][1], 'must allow data-reduce-motion="off" override')
      .toContain(':root:not([data-reduce-motion="off"])');
  });

  test('canvas link button and highlight swatches use semantic theme tokens', () => {
    const canvasCss = fs.readFileSync(path.join(STYLES, 'canvas.css'), 'utf8');
    const linkOpen = canvasCss.match(/\.canvas-link-open\s*\{([^}]*)\}/);
    expect(linkOpen, '.canvas-link-open rule exists').toBeTruthy();
    expect(linkOpen[1]).toContain('color: var(--accent-foreground');
    expect(linkOpen[1]).not.toMatch(/color:\s*#fff\b/i);

    const lpCss = fs.readFileSync(path.join(STYLES, 'live_preview.css'), 'utf8');
    for (const color of ['red', 'orange', 'yellow', 'green', 'blue', 'purple']) {
      const m = lpCss.match(new RegExp(`\\.cm-highlight-color-widget\\[data-highlight="${color}"\\]\\s*\\{([^}]*)\\}`));
      expect(m, `highlight swatch rule for ${color}`).toBeTruthy();
      expect(m[1]).toContain(`var(--color-${color})`);
    }
  });
});

test.describe('UI polish computed styles', () => {
  test('chrome, tabs, docks, controls, and command palette meet polish invariants', async ({ page }) => {
    await page.goto('/index.html');
    const checks = await page.evaluate(() => {
      const ribbonEl = document.querySelector('nav#ribbon.workspace-ribbon');
      const host = document.createElement('div');
      host.style.cssText = 'position:absolute;left:-9999px;top:0;width:212px;';
      host.innerHTML = `
        <header class="header-bar">
          <div class="header-left"><button class="header-icon active" id="p-hdr-active"></button></div>
          <div class="header-tabs">
            <div class="tab-bar" id="p-tab-bar">
              <div class="tab tab-active" id="p-tab-active"><span>Note</span><button class="tab-close">×</button></div>
            </div>
          </div>
        </header>
        <div class="right-panel-tabs" id="p-rp-tabs">
          ${Array.from({ length: 10 }, (_, i) =>
            `<button class="right-panel-tab${i === 0 ? ' active' : ''}" data-i="${i}"></button>`
          ).join('')}
        </div>
        <div class="panel-header"><button class="panel-tool" id="p-panel-tool"></button></div>
        <footer class="status-bar"><button class="status-btn" id="p-status-btn"></button></footer>
        <input type="range" class="settings-range" id="p-range" min="10" max="72" value="16" />
        <input type="color" class="settings-color-input" id="p-color" value="#c04a27" />
        <div class="cp-item" id="p-cp"><span class="cp-item-shortcut" id="p-cp-sc">⌘P</span></div>
        <div class="cp-item cp-item-unimplemented" id="p-cp-u"><span class="cp-item-shortcut" id="p-cp-u-sc"></span></div>
      `;
      document.body.appendChild(host);

      const rpTabs = document.getElementById('p-rp-tabs');
      const rpFirst = rpTabs.querySelector('.right-panel-tab');
      const hdrActive = getComputedStyle(document.getElementById('p-hdr-active'));
      const rpActive = getComputedStyle(rpFirst);
      const tabBar = getComputedStyle(document.getElementById('p-tab-bar'));
      const tabActive = getComputedStyle(document.getElementById('p-tab-active'));
      const panelTool = document.getElementById('p-panel-tool').getBoundingClientRect();
      const tabClose = document.querySelector('#p-tab-active .tab-close').getBoundingClientRect();
      const statusBtn = document.getElementById('p-status-btn').getBoundingClientRect();
      const range = getComputedStyle(document.getElementById('p-range'));
      const color = getComputedStyle(document.getElementById('p-color'));
      const cpSc = getComputedStyle(document.getElementById('p-cp-sc'));
      const cpUAfter = getComputedStyle(document.getElementById('p-cp-u-sc'), '::after');

      const out = {
        hasRibbonNav: !!ribbonEl && !!ribbonEl.getAttribute('aria-label'),
        rpOverflowX: getComputedStyle(rpTabs).overflowX,
        rpTabFlexShrink: rpActive.flexShrink,
        rpTabWidth: rpFirst.getBoundingClientRect().width,
        panelToolW: panelTool.width,
        panelToolH: panelTool.height,
        tabCloseW: tabClose.width,
        tabCloseH: tabClose.height,
        statusBtnW: statusBtn.width,
        statusBtnH: statusBtn.height,
        tabBarAlignItems: tabBar.alignItems,
        tabActiveMarginBottom: tabActive.marginBottom,
        hdrActiveBg: hdrActive.backgroundColor,
        rpActiveBg: rpActive.backgroundColor,
        hdrActiveColor: hdrActive.color,
        rpActiveColor: rpActive.color,
        rangeAppearance: range.appearance,
        colorRadius: parseFloat(color.borderRadius),
        colorWidth: parseFloat(color.width),
        cpScBg: cpSc.backgroundColor,
        cpUAfterFont: cpUAfter.fontFamily,
      };
      host.remove();
      return out;
    });

    expect(checks.hasRibbonNav).toBe(true);
    expect(checks.rpOverflowX).toBe('auto');
    expect(checks.rpTabFlexShrink).toBe('0');
    expect(checks.rpTabWidth).toBe(28);
    expect(checks.panelToolW).toBeGreaterThanOrEqual(24);
    expect(checks.panelToolH).toBeGreaterThanOrEqual(24);
    expect(checks.tabCloseW).toBeGreaterThanOrEqual(24);
    expect(checks.tabCloseH).toBeGreaterThanOrEqual(24);
    expect(checks.statusBtnW).toBeGreaterThanOrEqual(24);
    expect(checks.statusBtnH).toBeGreaterThanOrEqual(24);
    expect(['flex-end', 'flow-end', 'end']).toContain(checks.tabBarAlignItems);
    expect(checks.tabActiveMarginBottom).toBe('-1px');
    expect(checks.hdrActiveBg).toBe(checks.rpActiveBg);
    expect(checks.hdrActiveColor).toBe(checks.rpActiveColor);
    expect(checks.rangeAppearance).toBe('none');
    expect(checks.colorRadius).toBeGreaterThanOrEqual(checks.colorWidth / 2);
    expect(checks.cpScBg).not.toBe('rgba(0, 0, 0, 0)');
    expect(checks.cpUAfterFont).toBeTruthy();
    expect(checks.cpUAfterFont).not.toContain('--font-sans');
  });
});
