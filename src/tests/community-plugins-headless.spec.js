// Community Plugins panel headless acceptance test (EH-0003 follow-on).
// Verifies the panel renders real plugins from api.listPlugins() with the
// author read from each manifest (fallback to "Jasper Developer"), reflects
// the enabled-ids list, and shows an empty state when none are installed.
//
// The HTML page at tests/community-plugins-headless.html stubs
// window.__TAURI__.core.invoke and drives _initCommunityPluginsPanel()
// directly, setting window.__TEST_RESULT__ = 'PASS' | 'FAIL'.

const { test, expect } = require('@playwright/test');

test.describe('Community Plugins panel — headless acceptance', () => {
  test('renders real plugins, author from manifest, empty state', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => {
      pageErrors.push(err.message);
    });

    await page.goto('/tests/community-plugins-headless.html');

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

test('only the local mode controls the panel and declining keeps it restricted', async ({ page }) => {
  await page.goto('/tests/community-plugins-headless.html');
  await page.waitForFunction(() => window.__TEST_RESULT__ === 'PASS');
  await page.evaluate(async () => {
    state.vaultConfig = { restricted_mode: false, unrestricted_vaults: ['vault-1'] };
    window.__policyCalls = [];
    window.__TAURI__.core.invoke = async (cmd, args) => {
      window.__policyCalls.push([cmd, args]);
      if (cmd === 'get_restricted_mode') return true;
      if (cmd === 'set_restricted_mode') return false;
      throw Error(cmd);
    };
    await _initCommunityPluginsPanel();
  });
  const button = page.locator('#setting-community-restricted-btn');
  await expect(button).toHaveText('Turn off and reload');
  await expect(page.locator('#setting-community-install-btn')).toBeHidden();
  await expect(page.locator('#community-plugins-list')).toBeHidden();
  await button.click();
  await expect(button).toBeEnabled();
  expect(await page.evaluate(() => window.__policyCalls)).toEqual([
    ['get_restricted_mode', undefined],
    ['set_restricted_mode', { vaultId: 'vault-1', restricted: false }],
  ]);
  await expect(page.locator('#community-unrestricted')).toBeHidden();
  await page.evaluate(async () => {
    window.__TAURI__.core.invoke = async () => null;
    await _initCommunityPluginsPanel();
  });
  await expect(button).toBeDisabled();
  await expect(page.locator('#community-unrestricted')).toBeHidden();
});

test('disabling locally revokes approval before saving the shared list', async ({ page }) => {
  await page.goto('/tests/community-plugins-headless.html');
  await page.waitForFunction(() => window.__TEST_RESULT__ === 'PASS');
  const calls = await page.evaluate(async () => {
    const calls = [];
    const invoke = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = async (cmd, args) => {
      if (cmd === 'revoke_plugin_trust') calls.push([cmd, args]);
      if (cmd === 'set_community_plugins') calls.push([cmd, args.ids]);
      return invoke(cmd, args);
    };
    await _initCommunityPluginsPanel();
    const list = $('community-plugins-list');
    const cb = list.querySelector('input[data-plugin-id="my-plugin"]');
    cb.checked = false;
    await _handleCommunityToggle(cb, list);
    return calls;
  });
  expect(calls).toEqual([
    ['revoke_plugin_trust', { vaultId: 'vault-1', pluginId: 'my-plugin' }],
    ['set_community_plugins', []],
  ]);
});
