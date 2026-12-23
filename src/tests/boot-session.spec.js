// What a window knows after it booted, on the REAL index.html with the backend
// stubbed from the first script on: the Vim setting in restored notes and in
// pop-outs, and the vault after a page reload or a plugin toggle.
const { test, expect } = require('@playwright/test');

const leaf = { kind: 'leaf', id: 'leaf-1', activeTabId: 'tab-1', tabs: [{ id: 'tab-1', title: 'a', type: 'md', path: 'a.md' }] };

async function boot(page, { label = 'main', vaults, bootVault = null, pending = [], vim = false }) {
  await page.addInitScript((o) => {
    if (o.vim) localStorage.setItem('jasper.vim', '1');
    window.__opened = [];
    const answers = {
      list_vaults: () => o.vaults,
      take_window_boot_vault: () => o.bootVault,
      open_vault: ({ idOrPath }) => {
        window.__opened.push(idOrPath);
        return [{ kind: 'file', name: 'a.md', rel_path: 'a.md', depth: 0 }];
      },
      read_vault_tree: () => [{ kind: 'file', name: 'a.md', rel_path: 'a.md', depth: 0 }],
      get_settings: () => ({}),
      get_vault_config: () => ({}),
      get_hotkeys: () => ({}),
      get_default_hotkeys: () => ({}),
      get_workspace: () => ({ root: o.leaf, activeLeafId: 'leaf-1' }),
      take_floating_subtree: () => o.leaf,
      read_file: () => 'text',
      get_core_plugins: () => ({}),
      get_community_plugins: () => [],
      list_plugins: () => [],
      get_resource_prefix: () => 'jasper-vault://tok/',
      take_pending_cli_events: () => o.pending,
    };
    window.__TAURI__ = {
      core: { invoke: async (cmd, args) => (answers[cmd] ? answers[cmd](args) : null) },
      event: { listen: async () => () => {} },
      window: { getCurrentWindow: () => ({ label: o.label, onCloseRequested: async () => {} }) },
    };
  }, { label, vaults, bootVault, pending, vim, leaf });
  await page.goto('/index.html');
}

const one = [{ id: 'v1', path: '/v/Notes', ts: 1, open: true }];
const pluginApp = (page) => page.evaluate(() => [window.__pluginApp?._vaultRoot, window.__pluginApp?.vaultName]);

for (const [name, opts] of [['a note restored at launch', {}], ['a pop-out window', { label: 'floating-0' }]]) {
  test(`Vim mode is on in ${name}`, async ({ page }) => {
    await boot(page, { vaults: one, vim: true, ...opts });
    await page.waitForFunction(() => document.querySelector('.editor-body .cm-content'));
    await page.locator('.editor-body .cm-content').click();
    await expect(page.locator('.editor-body .cm-vimMode, .editor-body .cm-fat-cursor').first()).toBeAttached();
    expect(await page.evaluate(() => state.vimMode)).toBe(true);
  });
}

test('plugins keep the vault name and path when they are loaded again', async ({ page }) => {
  await boot(page, { vaults: one });
  await expect.poll(() => pluginApp(page)).toEqual(['/v/Notes', 'Notes']);
  await page.evaluate(() => _reconcileCommunityPlugins());
  expect(await pluginApp(page)).toEqual(['/v/Notes', 'Notes']);
});

test('a reloaded page comes back to the vault of its own window', async ({ page }) => {
  const vaults = [
    { id: 'aaaa', path: '/v/Other', ts: 9, open: true, here: false },
    { id: 'cccc', path: '/v/Mine', ts: 1, open: true, here: true },
  ];
  await boot(page, { label: 'vault-2', vaults });
  await expect.poll(() => pluginApp(page)).toEqual(['/v/Mine', 'Mine']);
  expect(await page.evaluate(() => [window.__opened, state.activeVaultId])).toEqual([['cccc'], 'cccc']);
});

test('a file that opens a vault at launch takes the vault manager away', async ({ page }) => {
  await boot(page, {
    vaults: [{ ...one[0], open: false }, { id: 'v2', path: '/v/Two', ts: 1, open: false }],
    pending: [['cli://open-vault', '"v1"'], ['cli://open-file', '{"vault_id":"v1","rel_path":"a.md"}']],
  });
  await expect.poll(() => page.evaluate(() => state.activeVaultId)).toBe('v1');
  await expect(page.locator('#vault-manager-modal')).toBeHidden();
  expect(await pluginApp(page)).toEqual(['/v/Notes', 'Notes']);
});
