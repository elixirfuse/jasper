/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/settings_declarative.js
   Obsidian 1.13 declarative settings: getSettingDefinitions() and friends.
   Loaded after settings_extra.js. Guide: docs.obsidian.md/plugins/ui/settings
   ═══════════════════════════════════════════════════════ */

'use strict';

class SettingPage {
  constructor() {
    // Obsidian draws a page in its own frame; QuickAdd styles `rootEl` and
    // puts controls into `titlebarEl`.
    this.rootEl = document.createElement('div');
    this.rootEl.className = 'setting-page';
    this.titlebarEl = this.rootEl.appendChild(document.createElement('div'));
    this.titlebarEl.className = 'setting-page-titlebar';
    this.titleEl = this.titlebarEl.appendChild(document.createElement('div'));
    this.titleEl.className = 'setting-page-title';
    this.containerEl = this.rootEl.appendChild(document.createElement('div'));
    this.containerEl.className = 'setting-page-content';
    this.title = '';
  }
  display() {}
  hide() {}
}

const _flag = (v, fallback) => {
  if (v === undefined) return fallback;
  return !!(typeof v === 'function' ? v() : v);
};

const _t = (key) => (typeof I18n !== 'undefined' ? I18n.t(key) : key);

// Descriptors, so that settingItems stays a getter.
Object.defineProperties(SettingTab.prototype, Object.getOwnPropertyDescriptors({
  getSettingDefinitions() { return []; },

  getControlValue(key) { return this.plugin?.settings?.[key]; },

  async setControlValue(key, value) {
    if (!this.plugin?.settings) return;
    this.plugin.settings[key] = value;
    await this.plugin.saveData(this.plugin.settings);
  },

  // Host entry point. A tab with definitions never has display() called
  // (Obsidian 1.13+); everything else keeps the imperative path. A page that
  // throws (or whose async display() rejects) keeps what it drew and gets a
  // visible error row, instead of a blank page and a console-only error.
  _show() {
    this._teardown();
    this._shown = true;
    const gen = this._renderGen = (this._renderGen || 0) + 1;
    const failed = (err) => this._displayFailed(err, gen);
    if (this._pageObject) {
      this.containerEl.replaceChildren();
      try { this._renderPageObject(this._pageObject); } catch (err) { failed(err); }
      return;
    }
    let defs;
    try { defs = this.getSettingDefinitions() || []; } catch (err) { return failed(err); }
    if (!defs.length) {
      let result;
      try { result = this.display(); } catch (err) { return failed(err); }
      if (result && typeof result.then === 'function') result.then(null, failed);
      return result;
    }
    this.containerEl.replaceChildren();
    try { this._renderStack(defs); } catch (err) { failed(err); }
  },

  _displayFailed(err, gen) {
    console.error(`[settings] plugin settings page "${this.id}" threw:`, err);
    // A rejection that lands after the page was hidden or redrawn is stale.
    if (!this._shown || gen !== this._renderGen) return;
    const row = new Setting(this.containerEl)
      .setClass('mod-warning plugin-setting-tab-error')
      .setName(_t('settings.community_plugins.tab_render_failed'))
      .setDesc(String(err?.message || err));
    this.containerEl.prepend(row.settingEl);
  },

  _hide() {
    if (!this._shown) return;
    this._teardown();
    this._shown = false;
    this._pageObject = null;
    this.hide();
  },

  // Re-read the definitions and redraw, staying on the open sub-page.
  update() {
    if (this._shown) this._show();
  },

  refreshDomState() {
    for (const run of this._predicates || []) run();
  },

  _teardown() {
    for (const cleanup of this._cleanups || []) {
      try { cleanup(); } catch (err) { console.error('[settings] render cleanup threw:', err); }
    }
    this._cleanups = [];
    this._predicates = [];
    this._rowByDef = new Map();
  },

  // The definitions as they are now, and the row one of them was drawn as
  // (TaskNotes scrolls to a setting and focuses its button).
  get settingItems() { return this.getSettingDefinitions() || []; },
  getElementForDefinition(def) {
    if (!def) return null;
    const rows = this._rowByDef || new Map();
    if (rows.has(def)) return rows.get(def);
    // A definition from an earlier or later call is another object.
    for (const [known, el] of rows) if (known.name === def.name && known.type === def.type) return el;
    return null;
  },

  _openPages(pages) {
    this._pages = pages;
    this._pageObject = null;
    this._show();
  },

  _findPage(items, name) {
    const flat = (items || []).flatMap(d => (d?.type === 'group' || d?.type === 'list' ? d.items || [] : [d]));
    return flat.find(d => d?.type === 'page' && d.name === name) || null;
  },

  _hasPages(names) {
    let items = this.settingItems;
    for (const name of Array.isArray(names) ? names : []) {
      const page = this._findPage(items, name);
      if (!page) return false;
      items = page.items || [];
    }
    return true;
  },

  // A SettingPage the plugin made itself, shown in place of the tab.
  _openPageObject(page) {
    if (!this._shown || !(page instanceof SettingPage)) return false;
    this._pageObject = page;
    this._show();
    return true;
  },
  _closePage() {
    if (!this._shown) return;
    if (this._pageObject) this._openPages(this._pages || []);
    else if (this._pages?.length) this._openPages(this._pages.slice(0, -1));
  },
  _renderPageObject(page) {
    const back = new Setting(this.containerEl).setName(page.title || '').setHeading();
    back.addButton(b => b.setButtonText(_t('publish.back')).onClick(() => this._closePage()));
    page.titleEl.textContent = page.title || '';
    this.containerEl.appendChild(page.rootEl);
    page.display();
    this._cleanups.push(() => page.hide());
  },

  // Pages are tracked by name, so update() can find them again in the fresh
  // definitions. A name that disappeared falls back to the tab itself.
  _renderStack(defs) {
    const names = this._pages || [];
    let items = defs;
    let page = null;
    for (const name of names) {
      page = this._findPage(items, name);
      if (!page) { this._pages = []; page = null; items = defs; break; }
      items = page.items || [];
    }
    if (!page) return this._renderItems(this.containerEl, defs);

    const back = new Setting(this.containerEl).setName(page.name).setHeading();
    back.addButton(b => b.setButtonText(_t('publish.back'))
      .onClick(() => this._openPages(this._pages.slice(0, -1))));
    if (typeof page.page !== 'function') return this._renderItems(this.containerEl, items);
    const sub = page.page();
    this.containerEl.appendChild(sub.rootEl || sub.containerEl);
    sub.display();
    this._cleanups.push(() => sub.hide());
  },

  // render(setting, group) gets the row's SettingGroup (Notebook Navigator
  // calls group.addClass), so rows outside any group share an implicit,
  // headless one per run of consecutive rows.
  _renderItems(parent, items, group = null) {
    let rowGroup = group;
    for (const def of items || []) {
      if (def?.type === 'group' || def?.type === 'list') {
        if (def.type === 'group') this._renderGroup(parent, def);
        else this._renderList(parent, def);
        if (!group) rowGroup = null;
      } else if (def) {
        if (!rowGroup) rowGroup = new SettingGroup(parent);
        this._renderRow(rowGroup.listEl, def, rowGroup);
      }
    }
  },

  _watchVisible(el, def) {
    if (def.visible === undefined) return;
    const run = () => el.classList.toggle('hidden', !_flag(def.visible, true));
    this._predicates.push(run);
    run();
  },

  _makeGroup(parent, def) {
    const group = new SettingGroup(parent);
    if (def.cls) group.addClass(...String(def.cls).split(/\s+/).filter(Boolean));
    for (const make of def.extraButtons || []) {
      const button = new ExtraButtonComponent(group.controlEl);
      if (typeof make === 'function') make(button);
    }
    group.setHeading(def.heading || '');
    if (typeof def.search === 'function') group.addSearch(def.search);
    this._watchVisible(group.groupEl, def);
    return group;
  },

  _renderGroup(parent, def) {
    const group = this._makeGroup(parent, def);
    this._renderItems(group.listEl, def.items, group);
  },

  _renderList(parent, def) {
    const group = this._makeGroup(parent, def);
    const list = group.listEl;
    if (def.addItem) {
      const add = new ExtraButtonComponent(group.controlEl);
      add.setIcon('plus').setTooltip(def.addItem.name).onClick(() => def.addItem.action());
      group.setHeading(def.heading || ' ');
    }
    if (!def.items?.length) {
      const empty = document.createElement('div');
      empty.className = 'empty-state';
      if (def.emptyState instanceof Node) empty.appendChild(def.emptyState.cloneNode(true));
      else empty.textContent = def.emptyState || '';
      list.appendChild(empty);
      return;
    }
    for (const item of def.items) this._renderListRow(list, def, item, group);
  },

  _renderListRow(list, def, item, group) {
    const setting = this._renderRow(list, item, group);
    const row = setting.settingEl;
    const index = () => Array.prototype.indexOf.call(list.children, row);
    const button = (icon, label, run) => setting.addExtraButton(b => b.setIcon(icon).setTooltip(label)
      .onClick(run));
    if (def.onReorder) {
      // Move the row first: Obsidian hands onReorder an already-reordered DOM.
      const move = (step) => {
        const from = index();
        const to = from + step;
        if (to < 0 || to >= list.children.length) return;
        list.insertBefore(row, list.children[step > 0 ? to + 1 : to] || null);
        def.onReorder(from, to);
      };
      button('arrow-up', _t('ribbon.move_up'), () => move(-1));
      button('arrow-down', _t('ribbon.move_down'), () => move(1));
    }
    if (def.onDelete) {
      button('trash-2', _t('generic.delete'), () => def.onDelete(index()));
      row.tabIndex = 0;
      row.addEventListener('keydown', (e) => {
        if (e.target !== row || (e.key !== 'Delete' && e.key !== 'Backspace')) return;
        e.preventDefault();
        def.onDelete(index());
      });
    }
  },

  _renderRow(parent, def, group) {
    const setting = new Setting(parent);
    this._rowByDef.set(def, setting.settingEl);
    if (def.name !== undefined) setting.setName(def.name);
    if (def.desc !== undefined) setting.setDesc(def.desc);
    this._watchVisible(setting.settingEl, def);
    if (def.type === 'page') {
      this._makeClickable(setting, def, () => this._openPages([...(this._pages || []), def.name]));
      setting.settingEl.classList.add('setting-item-page');
      this._renderPageEntry(setting, def);
    } else if (def.control) {
      this._renderControl(setting, def.control);
    } else if (typeof def.render === 'function') {
      const cleanup = def.render(setting, group);
      if (typeof cleanup === 'function') this._cleanups.push(cleanup);
    } else if (typeof def.action === 'function') {
      // Index is read at click time: a reorderable list moves rows.
      const row = setting.settingEl;
      this._makeClickable(setting, def, () => def.action(Array.prototype.indexOf.call(row.parentNode.children, row)));
    }
    return setting;
  },

  // 1.13 "navigable entry": the page's current value and status, then a
  // chevron so the row reads as a link to a sub-page, not a plain label.
  _renderPageEntry(setting, def) {
    const value = typeof def.displayValue === 'function' ? def.displayValue() : def.displayValue;
    const status = typeof def.status === 'function' ? def.status() : def.status;
    if ((value != null && value !== '') || status) {
      setting.addDisplayValue(d => d.setValue(value).setStatus(status));
    }
    const chevron = document.createElement('span');
    chevron.className = 'setting-item-chevron';
    chevron.setAttribute('aria-hidden', 'true');
    if (typeof setIcon === 'function') setIcon(chevron, 'chevron-right');
    setting.controlEl.appendChild(chevron);
  },

  _makeClickable(setting, def, run) {
    const row = setting.settingEl;
    row.classList.add('is-clickable');
    row.tabIndex = 0;
    row.setAttribute('role', 'button');
    const fire = (e) => {
      // Buttons inside the row keep their own click.
      if (e.target.closest('button, input, select, textarea') || _flag(def.disabled, false)) return;
      run();
    };
    row.addEventListener('click', fire);
    row.addEventListener('keydown', (e) => {
      if (e.target !== row || e.key !== 'Enter') return;
      fire(e);
    });
    if (def.disabled !== undefined) {
      const sync = () => row.classList.toggle('is-disabled', _flag(def.disabled, false));
      this._predicates.push(sync);
      sync();
    }
  },

  _renderControl(setting, control) {
    const stored = this.getControlValue(control.key);
    const value = stored === undefined || stored === null ? control.defaultValue : stored;
    const showError = (msg) => setting.setErrorMessage(msg || null);
    let seq = 0;
    const check = async (next) => {
      const mine = ++seq;
      const message = await control.validate?.(next);
      if (mine !== seq) return false; // a newer keystroke owns the field
      showError(message);
      return !message;
    };
    const commit = async (next) => {
      try {
        if (!(await check(next))) return;
        await this.setControlValue(control.key, next);
        this.refreshDomState();
      } catch (err) {
        console.error('[settings] saving plugin setting failed:', err);
        showError(String(err?.message || err));
      }
    };
    const component = this._buildControl(setting, control, value, commit, showError);
    if (value !== undefined && control.validate) check(value);
    if (component && control.disabled !== undefined) {
      const sync = () => component.setDisabled(_flag(control.disabled, false));
      this._predicates.push(sync);
      sync();
    }
  },

  _buildControl(setting, control, value, commit, showError) {
    let component = null;
    const keep = (c) => { component = c; if (value !== undefined) c.setValue(value); };
    const text = (c) => {
      keep(c);
      if (control.placeholder) c.setPlaceholder(control.placeholder);
      c.onChange(commit);
    };
    switch (control.type) {
      case 'toggle':
        setting.addToggle(c => { keep(c); c.onChange(commit); });
        break;
      case 'text':
        setting.addText(text);
        break;
      case 'textarea':
        setting.addTextArea(c => { text(c); if (control.rows) c.inputEl.rows = control.rows; });
        break;
      case 'color':
        setting.addColorPicker(c => { keep(c); c.onChange(commit); });
        break;
      case 'dropdown':
        setting.addDropdown(c => { c.addOptions(control.options || {}); keep(c); c.onChange(commit); });
        break;
      case 'slider':
        setting.addSlider(c => { c.setLimits(control.min, control.max, control.step); keep(c); c.onChange(commit); });
        break;
      case 'number':
        setting.addText(c => {
          const input = c.inputEl;
          Object.assign(input, { type: 'number', required: true, step: control.step ?? 'any' });
          if (control.min !== undefined) input.min = control.min;
          if (control.max !== undefined) input.max = control.max;
          keep(c);
          if (control.placeholder) c.setPlaceholder(control.placeholder);
          // Commits on blur or Enter, never mid-typing.
          input.addEventListener('change', () => {
            if (!input.checkValidity()) showError(input.validationMessage);
            else commit(Number(input.value));
          });
        });
        break;
      case 'file':
      case 'folder':
        setting.addText(c => { text(c); this._suggestPaths(c.inputEl, control); });
        break;
      default:
        console.warn(`[settings] unknown control type: ${control.type}`);
    }
    return component;
  },

  _suggestPaths(input, control) {
    const vault = this.app?.vault;
    const folders = control.type === 'folder';
    const all = folders
      ? (vault?.getAllLoadedFiles?.() || []).filter(f => f instanceof TFolder && f.path && f.path !== '/')
      : (vault?.getFiles?.() || []);
    const paths = all.filter(f => !control.filter || control.filter(f)).map(f => f.path);
    if (folders && control.includeRoot) paths.unshift('/');
    const list = document.createElement('datalist');
    list.id = `setting-paths-${++SettingTab._listSeq}`;
    for (const path of paths) list.appendChild(new Option(path));
    input.setAttribute('list', list.id);
    input.after(list);
  },
}));

SettingTab._listSeq = 0;
