// Split panes fill the window, measured in the REAL index.html with the real
// stylesheets. The outermost split had no `flex` of its own inside the row
// that hosts it, so it was as wide as its content: 1,003 px in a 1,246 px
// window, and a different width with every tab title.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
  await page.waitForFunction(() => window.JasperEditor && document.querySelector('.workspace-tab-container'));
  await page.waitForFunction(() => !document.getElementById('vault-manager-modal').classList.contains('hidden'));
  await page.evaluate(() => {
    closeVaultManager(true);
    window.__TAURI__ = { core: { invoke: async () => null } };
    // `shape` is a leaf name, or [direction, sizes, ...shapes].
    const build = (shape) => {
      if (typeof shape === 'string') {
        const tab = createEmptyTab();
        tab.title = shape;
        return createLeaf([tab], tab.id);
      }
      const [direction, sizes, ...children] = shape;
      return createSplit(direction, children.map(build), sizes);
    };
    window.__show = (shape) => {
      state.workspace.root = build(shape);
      state.workspace.activeLeafId = getAllLeafIds(state.workspace.root)[0];
      renderWorkspaceTree();
    };
    const box = (el) => { const r = el.getBoundingClientRect(); return { w: r.width, h: r.height }; };
    window.__boxes = () => ({
      mount: box(document.getElementById('workspace-root-mount')),
      splits: [...document.querySelectorAll('.workspace-split')].map(box),
      leaves: [...document.querySelectorAll('.workspace-leaf')].map(box),
    });
  });
});

const show = (page, shape) => page.evaluate(s => { window.__show(s); return window.__boxes(); }, shape);
// The 4 px handles come off the panes, so a share is exact to a few pixels.
const near = (got, want) => expect(Math.abs(got - want), `${got} should be about ${want}`).toBeLessThanOrEqual(4);

test('side by side: the split is as wide as the window, whatever the tab titles', async ({ page }) => {
  for (const [a, b] of [['a', 'b'], ['a', 'a much longer note title that takes a lot of room in its tab']]) {
    const { mount, splits, leaves } = await show(page, ['horizontal', [50, 50], a, b]);
    expect(splits[0]).toEqual(mount);
    near(leaves[0].w, mount.w / 2);
    near(leaves[1].w, mount.w / 2);
    for (const leaf of leaves) expect(leaf.h).toBe(mount.h);
  }
});

test('stacked: the split fills the window both ways', async ({ page }) => {
  const { mount, splits, leaves } = await show(page, ['vertical', [30, 70], 'a', 'b']);
  expect(splits[0]).toEqual(mount);
  near(leaves[0].h, mount.h * 0.3);
  near(leaves[1].h, mount.h * 0.7);
  for (const leaf of leaves) expect(leaf.w).toBe(mount.w);
});

test('nested splits keep the shares they were given', async ({ page }) => {
  const { mount, splits, leaves } = await show(page,
    ['horizontal', [25, 75], 'a', ['vertical', [60, 40], 'b', ['horizontal', [50, 50], 'c', 'd']]]);
  expect(splits[0]).toEqual(mount);
  const [a, b, c, d] = leaves;
  near(a.w, mount.w * 0.25);
  near(splits[1].w, mount.w * 0.75);
  expect(splits[1].h).toBe(mount.h);
  expect(b.w).toBe(splits[1].w);
  near(b.h, mount.h * 0.6);
  near(splits[2].h, mount.h * 0.4);
  expect(splits[2].w).toBe(splits[1].w);
  near(c.w, splits[2].w / 2);
  near(d.w, splits[2].w / 2);
});

test('dragging a handle moves the border with the pointer and leaves no gap', async ({ page }) => {
  const before = await show(page, ['horizontal', [50, 50], 'a', ['vertical', [50, 50], 'b', 'c']]);
  const handle = await page.locator('.workspace-split.mod-horizontal > .workspace-split-handle').boundingBox();
  const [x, y] = [handle.x + handle.width / 2, handle.y + 200];
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x - 150, y, { steps: 5 });
  await page.mouse.up();
  const after = await page.evaluate(() => window.__boxes());
  expect(after.splits[0]).toEqual(after.mount);
  near(after.leaves[0].w, before.leaves[0].w - 150);
  near(after.splits[1].w, before.splits[1].w + 150);
  near(after.leaves[1].h, after.mount.h / 2);
});
