// Obsidian settings-shim compatibility, checked against the real index.html.
// Each case is a gap found in the 2026-12-18 top-25 plugin run (see the
// plugin corpus report): plugin CSS and DOM queries use Obsidian's class
// names, plugins build components on a container, Smart Connections assigns
// its tab's id/name, Homepage and Notebook Navigator call 1.13 APIs, and a
// throwing display() used to leave a blank page.
const { test, expect } = require('@playwright/test');

test('Setting rows carry Obsidian class names and control markup', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const host = document.body.appendChild(document.createElement('div'));
    let toggle;
    const s = new O.Setting(host).setName('Name').setDesc('Desc')
      .addToggle(t => { toggle = t; })
      .addDropdown(d => d.addOption('a', 'A'))
      .addSlider(() => {})
      .addButton(b => b.setButtonText('Go').setCta())
      .addButton(b => b.setButtonText('Del').setWarning());
    const q = sel => !!host.querySelector(sel);
    toggle.toggleEl.click();
    return {
      obsidian: ['.setting-item', '.setting-item > .setting-item-info > .setting-item-name',
        '.setting-item-info > .setting-item-description', '.setting-item > .setting-item-control',
        '.setting-item.mod-toggle', '.setting-item-control > .checkbox-container > input[type="checkbox"]',
        'select.dropdown', 'input.slider[type="range"]', 'button.mod-cta', 'button.mod-warning'].filter(x => !q(x)),
      // Jasper's own settings styling still applies.
      jasper: ['.settings-item', '.settings-item-label', '.settings-item-desc', '.settings-item-control'].filter(x => !q(x)),
      enabled: toggle.toggleEl.classList.contains('is-enabled') && toggle.getValue() === true,
      nameText: s.nameEl.textContent,
      warningInline: host.querySelector('button.mod-warning').getAttribute('style'),
    };
  });
  expect(r).toEqual({ obsidian: [], jasper: [], enabled: true, nameText: 'Name', warningInline: null });
});

test('components take a container, as in Obsidian', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const box = document.createElement('div');
    box.appendChild(document.createElement('p')).textContent = 'keep me';
    const changes = [];
    new O.ButtonComponent(box).setButtonText('Go');
    new O.ToggleComponent(box).onChange(v => changes.push(v)).toggleEl.click();
    new O.DropdownComponent(box).addOption('x', 'X');
    new O.TextComponent(box).setValue('t');
    new O.TextAreaComponent(box).setValue('ta');
    new O.SliderComponent(box).setLimits(0, 10, 1);
    new O.ColorComponent(box);
    new O.MomentFormatComponent(box);
    return {
      kept: box.querySelector('p')?.textContent,
      tags: [...box.children].map(e => e.tagName.toLowerCase() + (e.type ? ':' + e.type : '') + (e.className ? '.' + e.className.split(' ')[0] : '')),
      button: box.querySelector('button')?.textContent,
      changes,
    };
  });
  expect(r).toEqual({
    kept: 'keep me',
    tags: ['p', 'button:submit', 'div.checkbox-container', 'select:select-one.dropdown', 'input:text',
      'textarea:textarea', 'input:range.slider', 'input:color', 'input:text'],
    button: 'Go',
    changes: [true],
  });
});

test('SettingTab id and name default from the manifest and can be assigned', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const app = new O.App();
    const plugin = new O.Plugin(app, { id: 'smart-connections', name: 'Smart Connections' });
    // Smart Connections' SmartEnvSettingTab constructor, reduced.
    class EnvTab extends O.PluginSettingTab {
      constructor(a, p) { super(a, p); this.name = '  Smart Environment'; this.id = 'smart-environment'; }
    }
    class RenameTab extends O.PluginSettingTab {
      constructor(a, p) { super(a, p); this.name = this.name.replace('Smart ', ' '); }
    }
    let error = null;
    let env, renamed;
    try { env = new EnvTab(app, plugin); renamed = new RenameTab(app, plugin); } catch (e) { error = String(e); }
    const plain = new O.PluginSettingTab(app, plugin);
    return { error, env: env && [env.id, env.name], renamed: renamed && [renamed.id, renamed.name], plain: [plain.id, plain.name],
      container: plain.containerEl.className };
  });
  expect(r).toEqual({
    error: null,
    env: ['smart-environment', '  Smart Environment'],
    renamed: ['smart-connections', ' Connections'],
    plain: ['smart-connections', 'Smart Connections'],
    container: 'vertical-tab-content plugin-setting-tab',
  });
});

test('Setting 1.13 APIs: setErrorMessage, clear, addDisplayValue, group.addExtraButton', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const host = document.createElement('div');
    const s = new O.Setting(host).setName('Kind').addText(() => {});
    s.setErrorMessage('Plugin unavailable');
    const shown = [s.settingEl.classList.contains('is-invalid'), s.errorEl?.textContent];
    s.setErrorMessage(null);
    const cleared = [s.settingEl.classList.contains('is-invalid'), s.errorEl.classList.contains('hidden')];
    s.clear();
    const afterClear = [s.controlEl.childElementCount, s.components.length, s.nameEl.textContent];
    s.addDisplayValue(d => d.setValue('sk-***').setStatus('warning'));
    const dv = s.controlEl.querySelector('.setting-item-display-value');
    const g = new O.SettingGroup(host).addExtraButton(b => b.setIcon('plus'));
    return { shown, cleared, afterClear, dv: [dv?.textContent, dv?.classList.contains('mod-warning')],
      groupButton: !!g.groupEl.querySelector('.setting-item-heading .extra-setting-button'),
      exported: typeof O.DisplayValueComponent };
  });
  expect(r).toEqual({
    shown: [true, 'Plugin unavailable'], cleared: [false, true], afterClear: [0, 0, 'Kind'],
    dv: ['sk-***', true], groupButton: true, exported: 'function',
  });
});

test('declarative render() gets the row and its SettingGroup', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const app = new O.App();
    const plugin = new O.Plugin(app, { id: 'nn', name: 'NN' });
    const seen = [];
    class Tab extends O.PluginSettingTab {
      getSettingDefinitions() {
        // Notebook Navigator's lifecycle row: render(a, s) => s.addClass(...).
        const render = (row, group) => { group.addClass('nn-settings-lifecycle-group'); seen.push(group.listEl.contains(row.settingEl)); };
        return [
          { name: '', visible: false, render },
          { type: 'group', heading: 'G', items: [{ name: 'In group', render }] },
        ];
      }
    }
    const tab = new Tab(app, plugin);
    tab._show();
    return { seen, groups: tab.containerEl.querySelectorAll('.setting-group.nn-settings-lifecycle-group').length,
      errorRow: !!tab.containerEl.querySelector('.plugin-setting-tab-error') };
  });
  expect(r).toEqual({ seen: [true, true], groups: 2, errorRow: false });
});

test('a throwing or rejecting display() keeps its rows and shows an error row', async ({ page }) => {
  await page.goto('/index.html');
  await page.evaluate(() => {
    window._installObsidianDomHelpers(); // a real plugin load installs them
    const O = window.__obsidianModule;
    const app = window.__pluginApp = new O.App();
    const sync = new O.Plugin(app, { id: 'throws', name: 'Throws' });
    class SyncTab extends O.PluginSettingTab {
      display() {
        this.containerEl.empty();
        new O.Setting(this.containerEl).setName('Row before the throw');
        undefined.enabled; // Kanban's constructUI failure, reduced
      }
    }
    sync.addSettingTab(new SyncTab(app, sync));
    const async = new O.Plugin(app, { id: 'rejects', name: 'Rejects' });
    class AsyncTab extends O.PluginSettingTab {
      async display() {
        this.containerEl.empty();
        new O.Setting(this.containerEl).setName('Async row');
        await null;
        throw new Error('async boom');
      }
    }
    async.addSettingTab(new AsyncTab(app, async));
  });
  await page.getByRole('button', { name: 'Browse without a vault' }).click();
  const content = page.locator('#settings-content');
  const error = content.locator('.plugin-setting-tab-error');

  await page.evaluate(() => window.__pluginApp.setting.openTabById('throws'));
  await expect(content.getByText('Row before the throw')).toBeVisible();
  await expect(error).toHaveCount(1);
  await expect(error.locator('.setting-item-name')).toHaveText("This plugin's settings page hit an error. Some settings may be missing.");
  await expect(error.locator('.setting-item-description')).toContainText('enabled');

  await page.evaluate(() => window.__pluginApp.setting.openTabById('rejects'));
  await expect(content.getByText('Async row')).toBeVisible();
  await expect(error).toHaveCount(1);
  await expect(error.locator('.setting-item-description')).toHaveText('async boom');
});

test('plugin modal buttons and checkboxes get the Obsidian control look, scoped to plugin DOM', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    window._installObsidianDomHelpers(); // a real plugin load installs them
    const O = window.__obsidianModule;
    const modal = new O.Modal(new O.App());
    modal.open();
    const c = modal.contentEl;
    // Remotely Save's first-run modal, reduced.
    const check = c.createEl('input', { type: 'checkbox' });
    const agree = c.createEl('button', { cls: 'mod-cta', text: 'Agree' });
    const disagree = c.createEl('button', { text: 'Do Not Agree' });
    const icon = c.createEl('button', { cls: 'clickable-icon' });
    const bare = c.createDiv({ cls: 'checkbox-container is-enabled' });
    const outside = document.body.appendChild(document.createElement('button'));
    const cs = el => getComputedStyle(el);
    const accent = getComputedStyle(document.documentElement).getPropertyValue('--accent').trim();
    const probe = document.body.appendChild(document.createElement('div'));
    probe.style.background = accent;
    const accentRgb = cs(probe).backgroundColor;
    // The panel follows the theme (it hardcoded #1e1e1e: dark text on a dark
    // panel in the light scheme).
    probe.style.background = 'var(--modal-bg)';
    const modalBgRgb = cs(probe).backgroundColor;
    const out = {
      plainBorder: cs(disagree).borderTopWidth,
      plainBg: cs(disagree).backgroundColor !== 'rgba(0, 0, 0, 0)',
      ctaBg: cs(agree).backgroundColor === accentRgb,
      iconBg: cs(icon).backgroundColor,
      checkbox: [cs(check).appearance || cs(check).webkitAppearance, cs(check).width],
      bareToggle: [cs(bare).width, cs(bare).backgroundColor !== 'rgba(0, 0, 0, 0)'],
      outsideBg: cs(outside).backgroundColor,
      outsideBorder: cs(outside).borderTopWidth,
      themedPanel: cs(modal.modalEl).backgroundColor === modalBgRgb,
    };
    modal.close();
    return out;
  });
  expect(r).toEqual({
    plainBorder: '1px', plainBg: true, ctaBg: true, iconBg: 'rgba(0, 0, 0, 0)',
    checkbox: ['none', '15px'], bareToggle: ['34px', true],
    outsideBg: 'rgba(0, 0, 0, 0)', outsideBorder: '0px', themedPanel: true,
  });
});

test('Setting.then chains (Style Settings, Kanban) and app.setting has pluginTabs / close', async ({ page }) => {
  await page.goto('/index.html');
  await page.getByRole('button', { name: 'Browse without a vault' }).click();
  const r = await page.evaluate(() => {
    const O = window.__obsidianModule;
    const app = window.__pluginApp = new O.App();
    const host = document.createElement('div');
    let seen = null;
    const s = new O.Setting(host).then(x => { seen = x; });
    const plugin = new O.Plugin(app, { id: 'smart-connections', name: 'Smart Connections' });
    class EnvTab extends O.PluginSettingTab {
      constructor(a, p) { super(a, p); this.id = 'smart-environment'; }
    }
    plugin.addSettingTab(new EnvTab(app, plugin));
    // Smart Connections' get_env_settings_tab, reduced.
    const found = app.setting.pluginTabs.find(t => t.id === 'smart-environment');
    app.setting.openTabById('smart-environment');
    const opened = state.settingsOpen;
    app.setting.close();
    return { chained: seen === s, found: found?.id, opened, closed: state.settingsOpen };
  });
  expect(r).toEqual({ chained: true, found: 'smart-environment', opened: true, closed: false });
});

// Visual gaps from the same run: description links were browser-default blue
// (Excalidraw, Omnisearch), extra buttons had Jasper's bordered chip, 1.13 page
// rows had no chevron or display value (Notebook Navigator), and a plugin's
// <ul> and <p> in a modal lost their bullets and spacing to Jasper's `*`
// reset (Remotely Save).
test('plugin links, extra buttons, page rows and lists look like Obsidian', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    window._installObsidianDomHelpers();
    const O = window.__obsidianModule;
    const app = new O.App();
    const plugin = new O.Plugin(app, { id: 'nn', name: 'NN' });
    class Tab extends O.PluginSettingTab {
      getSettingDefinitions() {
        return [
          { type: 'page', name: 'Folders', displayValue: () => '3 rules', status: 'warning', items: [] },
          { name: 'Linked', render: row => { row.descEl.createEl('a', { href: '#', text: 'docs' }); row.addExtraButton(() => {}); } },
        ];
      }
    }
    const tab = new Tab(app, plugin);
    document.body.appendChild(tab.containerEl);
    tab._show();
    const modal = new O.Modal(app);
    modal.open();
    const ul = modal.contentEl.createEl('ul');
    ul.createEl('li', { text: 'one' });
    const para = modal.contentEl.createEl('p', { text: 'First line.' });
    modal.contentEl.createEl('p', { text: 'Agree below.' });
    const plainUl = document.body.appendChild(document.createElement('ul'));
    const plainP = document.body.appendChild(document.createElement('p'));
    const cs = el => getComputedStyle(el);
    const probe = document.body.appendChild(document.createElement('div'));
    probe.style.color = 'var(--accent)';
    const pageRow = tab.containerEl.querySelector('.setting-item-page');
    const value = pageRow.querySelector('.setting-item-display-value');
    const extra = tab.containerEl.querySelector('.extra-setting-button');
    const out = {
      linkAccent: cs(tab.containerEl.querySelector('.setting-item-description a')).color === cs(probe).color,
      extra: [cs(extra).borderTopColor, cs(extra).backgroundColor],
      chevron: !!pageRow.querySelector('.setting-item-control > .setting-item-chevron > svg'),
      displayValue: [value?.textContent, value?.classList.contains('mod-warning')],
      list: [parseFloat(cs(ul).paddingInlineStart) >= 18, cs(ul).listStyleType],
      // Plugin modal paragraphs keep bottom spacing between blocks.
      para: parseFloat(cs(para).marginBottom) >= 8,
      // Jasper's own lists keep the reset.
      outsideList: cs(plainUl).paddingInlineStart,
      outsidePara: cs(plainP).marginTop,
    };
    modal.close();
    return out;
  });
  expect(r).toEqual({
    linkAccent: true, extra: ['rgba(0, 0, 0, 0)', 'rgba(0, 0, 0, 0)'], chevron: true,
    displayValue: ['3 rules', true], list: [true, 'disc'], para: true,
    outsideList: '0px', outsidePara: '0px',
  });
});
