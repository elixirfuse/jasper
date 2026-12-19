// Performance & lazy-loading regression guards for Jasper's optimize pass:
//   1. Booting /index.html with no enabled plugins skips vendor/moment.min.js,
//      vendor/js-yaml.bundle.js, the full vendor/lucide-icons.bundle.js, and
//      every non-English translation file (loading lucide-icons-core.bundle.js).
//   2. I18n.ensureLocale('de') loads de.js on demand, switches currentLocale,
//      and resolves German strings.
//   3. window._ensurePluginVendorBundles() loads moment + js-yaml + full Lucide
//      on demand and keeps window.__obsidianModule.moment, parseYaml,
//      stringifyYaml, and full icon set working.
//   4. Compositor/containment CSS rules hold: no width transition on sidebars,
//      transform transition on .transfer-progress-fill, scoped will-change on
//      .image-lightbox-img, and contain/content-visibility on the file tree.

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
                rightSidebar: { collapsed: false },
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

test.describe('UI optimization regressions', () => {
  test('boot skips unused locales and plugin-only vendor bundles, then lazy-loads both on demand', async ({ page }) => {
    const requested = [];
    page.on('request', req => requested.push(new URL(req.url()).pathname));

    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    await page.waitForTimeout(200);

    // 1. Not loaded on boot with English locale & zero enabled plugins.
    expect(requested.some(p => p.endsWith('/vendor/moment.min.js'))).toBe(false);
    expect(requested.some(p => p.endsWith('/vendor/js-yaml.bundle.js'))).toBe(false);
    expect(requested.some(p => p.endsWith('/vendor/lucide-icons-core.bundle.js'))).toBe(true);
    expect(requested.some(p => p.endsWith('/vendor/lucide-icons.bundle.js'))).toBe(false);
    const localeFiles = requested.filter(p => /\/js\/translations\/(?!translations\.js)[^/]+\.js$/.test(p));
    expect(localeFiles).toEqual(['/js/translations/en.js']);

    // 2. I18n.ensureLocale('de') lazy-loads de.js and switches locale.
    const l10nResult = await page.evaluate(async () => {
      const enVal = I18n.t('settings.tab_general');
      const loaded = await I18n.ensureLocale('de');
      const deVal = I18n.t('settings.tab_general');
      return { loaded, currentLocale: I18n.currentLocale, enVal, deVal, hasDeDict: !!TRANSLATIONS.de };
    });
    expect(l10nResult.loaded).toBe('de');
    expect(l10nResult.currentLocale).toBe('de');
    expect(l10nResult.hasDeDict).toBe(true);
    expect(l10nResult.deVal).not.toBe('');
    expect(l10nResult.deVal).not.toBe(l10nResult.enVal);
    expect(requested.some(p => p.endsWith('/js/translations/de.js'))).toBe(true);

    // 3. _ensurePluginVendorBundles() lazy-loads moment + js-yaml + full Lucide.
    const vendorResult = await page.evaluate(async () => {
      const beforeMoment = typeof window.moment;
      const beforeYaml = typeof window.JasperYaml;
      const beforeLucideFull = window.__jasperLucideFull;
      await window._ensurePluginVendorBundles();
      const dateStr = window.__obsidianModule.moment('2026-12-18').format('YYYY/MM/DD');
      const parsed = parseYaml('due: 2026-12-31\ntags: [a, b]');
      const dumped = stringifyYaml({ a: 1, b: 'ok' });
      return {
        beforeMoment,
        beforeYaml,
        beforeLucideFull,
        afterLucideFull: window.__jasperLucideFull,
        lucideCount: Object.keys(window.__jasperLucideIcons || {}).length,
        hasObsidianMoment: typeof window.__obsidianModule.moment === 'function',
        dateStr,
        dueType: typeof parsed.due,
        dueVal: parsed.due,
        tagsLen: Array.isArray(parsed.tags) ? parsed.tags.length : -1,
        dumped,
      };
    });
    expect(vendorResult.beforeMoment).toBe('undefined');
    expect(vendorResult.beforeYaml).toBe('undefined');
    expect(vendorResult.beforeLucideFull).toBe(false);
    expect(vendorResult.afterLucideFull).toBe(true);
    expect(vendorResult.lucideCount).toBeGreaterThan(1000);
    expect(vendorResult.hasObsidianMoment).toBe(true);
    expect(vendorResult.dateStr).toBe('2026/12/18');
    expect(vendorResult.dueType).toBe('string');
    expect(vendorResult.dueVal).toBe('2026-12-31');
    expect(vendorResult.tagsLen).toBe(2);
    expect(vendorResult.dumped).toContain('a: 1');
    expect(requested.some(p => p.endsWith('/vendor/moment.min.js'))).toBe(true);
    expect(requested.some(p => p.endsWith('/vendor/js-yaml.bundle.js'))).toBe(true);
    expect(requested.some(p => p.endsWith('/vendor/lucide-icons.bundle.js'))).toBe(true);
  });

  test('compositor transitions, scoped will-change, and file-tree containment apply', async ({ page }) => {
    await seedMockTauri(page);
    await page.goto('/index.html', { waitUntil: 'networkidle' });
    await page.waitForTimeout(200);

    const styles = await page.evaluate(() => {
      const left = getComputedStyle(document.getElementById('left-panel'));
      const right = getComputedStyle(document.getElementById('right-panel'));
      const tree = getComputedStyle(document.querySelector('.file-tree'));
      const fileItem = document.querySelector('.file-item');
      const fileItemStyle = fileItem ? getComputedStyle(fileItem) : null;

      // Probe .transfer-progress-fill without opening export modal.
      const fill = document.createElement('div');
      fill.className = 'transfer-progress-fill';
      document.body.appendChild(fill);
      const fillTransition = getComputedStyle(fill).transitionProperty;
      const fillOrigin = getComputedStyle(fill).transformOrigin;
      fill.remove();

      // Probe .image-lightbox-img at rest vs .is-panning.
      const lb = document.createElement('div');
      lb.className = 'image-lightbox';
      const img = document.createElement('img');
      img.className = 'image-lightbox-img';
      lb.appendChild(img);
      document.body.appendChild(lb);
      const restWillChange = getComputedStyle(img).willChange;
      lb.classList.add('is-panning');
      const panningWillChange = getComputedStyle(img).willChange;
      lb.remove();

      return {
        leftTransition: left.transitionProperty,
        rightTransition: right.transitionProperty,
        treeContain: tree.contain,
        itemContentVis: fileItemStyle ? fileItemStyle.contentVisibility : null,
        fillTransition,
        fillOrigin,
        restWillChange,
        panningWillChange,
      };
    });

    expect(styles.leftTransition).not.toContain('width');
    expect(styles.rightTransition).not.toContain('width');
    expect(styles.treeContain).toContain('layout');
    expect(styles.treeContain).toContain('style');
    expect(styles.itemContentVis).toBe('auto');
    expect(styles.fillTransition).toBe('transform');
    expect(styles.restWillChange).toBe('auto');
    expect(styles.panningWillChange).toBe('transform');
  });
});
