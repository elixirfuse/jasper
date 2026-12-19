// Motion & reduced-motion regression guards for Jasper's animate pass:
//   1. Default motion tokens use natural deceleration cubic-bezier(0.16, 1, 0.3, 1);
//      .modal uses fadeIn, .context-menu uses menuIn, and .callout-fold svg
//      retains zero transform transition (instant flip preserved).
//   2. Under OS prefers-reduced-motion: reduce, spatial animations swap to
//      non-vestibular fadeOpacityOnly, continuous sync spin stops, #toast drops
//      vertical slide, and transform transitions on toggle knobs / chevrons
//      stop — while background/color feedback stays non-zero (> 0s).
//   3. data-reduce-motion="off" overrides OS reduced motion; ="on" forces it.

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

function probeMotion(page) {
  return page.evaluate(() => {
    const ease = getComputedStyle(document.documentElement).getPropertyValue('--ease-standard').trim();
    const modal = document.querySelector('.settings-modal');
    const qs = document.querySelector('.quick-switcher');
    const menu = document.getElementById('context-menu');
    const toast = document.getElementById('toast');
    const settingsBtn = document.querySelector('.settings-btn');
    const track = document.createElement('div');
    track.className = 'toggle-track';
    const knob = document.createElement('div');
    knob.className = 'toggle-knob';
    const chevron = document.createElement('span');
    chevron.className = 'folder-chevron';
    const calloutWrap = document.createElement('div');
    calloutWrap.className = 'callout-fold';
    const calloutSvg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    calloutWrap.appendChild(calloutSvg);
    const syncBtn = document.createElement('button');
    syncBtn.className = 'status-btn syncing';
    const syncSvg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    syncBtn.appendChild(syncSvg);
    document.body.append(track, knob, chevron, calloutWrap, syncBtn);

    const toastBefore = getComputedStyle(toast);
    const hadShow = toast.classList.contains('show');
    const toastRestTransform = toastBefore.transform;
    const toastTransitionProp = toastBefore.transitionProperty;
    toast.classList.add('show');
    const toastShowTransform = getComputedStyle(toast).transform;
    if (!hadShow) toast.classList.remove('show');

    const res = {
      ease,
      modalAnim: modal ? getComputedStyle(modal).animationName : null,
      modalAnimDur: modal ? parseFloat(getComputedStyle(modal).animationDuration) : 0,
      qsAnim: qs ? getComputedStyle(qs).animationName : null,
      menuAnim: menu ? getComputedStyle(menu).animationName : null,
      trackDur: parseFloat(getComputedStyle(track).transitionDuration),
      btnDur: settingsBtn ? parseFloat(getComputedStyle(settingsBtn).transitionDuration) : 0,
      knobTransition: getComputedStyle(knob).transitionProperty,
      chevronTransition: getComputedStyle(chevron).transitionProperty,
      calloutTransition: getComputedStyle(calloutSvg).transitionProperty,
      syncAnim: getComputedStyle(syncSvg).animationName,
      toastTransitionProp,
      toastRestTransform,
      toastShowTransform,
    };

    track.remove();
    knob.remove();
    chevron.remove();
    calloutWrap.remove();
    syncBtn.remove();
    return res;
  });
}

test.describe('UI motion & reduced-motion regressions', () => {
  test('uses cubic-bezier deceleration, overlay entrances, and instant callout fold flip', async ({ page }) => {
    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    const m = await probeMotion(page);

    expect(m.ease).toBe('cubic-bezier(0.16, 1, 0.3, 1)');
    expect(m.modalAnim).toBe('fadeIn');
    expect(m.qsAnim).toBe('fadeIn');
    expect(m.menuAnim).toBe('menuIn');
    expect(m.syncAnim).toBe('sync-spin');
    expect(m.calloutTransition).not.toContain('transform');
  });

  test('prefers-reduced-motion keeps calm opacity/color feedback while removing spatial motion', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    const m = await probeMotion(page);

    expect(m.modalAnim).toBe('fadeOpacityOnly');
    expect(m.modalAnimDur).toBeGreaterThan(0);
    expect(m.qsAnim).toBe('fadeOpacityOnly');
    expect(m.syncAnim).toBe('none');
    expect(m.trackDur).toBeGreaterThan(0);
    expect(m.btnDur).toBeGreaterThan(0);
    expect(m.knobTransition).toBe('none');
    expect(m.chevronTransition).toBe('none');
    expect(m.toastTransitionProp).toBe('opacity');
    expect(m.toastRestTransform).toBe(m.toastShowTransform);

    // Explicit opt-out overrides OS reduced motion.
    await page.evaluate(() => document.documentElement.setAttribute('data-reduce-motion', 'off'));
    const overrideOff = await page.evaluate(() => getComputedStyle(document.querySelector('.settings-modal')).animationName);
    expect(overrideOff).toBe('fadeIn');
  });

  test('data-reduce-motion="on" forces calm opacity-only transitions even when OS allows motion', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    await page.evaluate(() => document.documentElement.setAttribute('data-reduce-motion', 'on'));
    const m = await probeMotion(page);

    expect(m.modalAnim).toBe('fadeOpacityOnly');
    expect(m.qsAnim).toBe('fadeOpacityOnly');
    expect(m.syncAnim).toBe('none');
    expect(m.toastTransitionProp).toBe('opacity');
    expect(m.toastRestTransform).toBe(m.toastShowTransform);
    expect(m.trackDur).toBeGreaterThan(0);
  });
});
