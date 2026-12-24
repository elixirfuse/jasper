// Bases views that plugins register (TaskNotes), drawn in a .base tab.
const { test, expect } = require('@playwright/test');
const { openVault } = require('./plugin-api-vault.js');

const BASE = `formulas:
  twice: rank * 2
properties:
  note.due:
    displayName: Due date
views:
  - type: myBoard
    name: Board
    filters: file.ext == "md"
    order: [file.name, status, formula.twice]
    groupBy: {property: status, direction: DESC}
    sort:
      - {property: rank, direction: DESC}
  - type: table
    name: Plain
`;

test.beforeEach(async ({ page }) => {
  await openVault(page, {
    'T.base': BASE,
    'A.md': '---\nstatus: open\nrank: 2\ndue: 2026-01-02\nproject: "[[B]]"\ndone: true\nlist: [a, b]\n---\n',
    'B.md': '---\nstatus: open\nrank: 10\n---\n',
    'Home.md': '---\nstatus: zeta\nrank: 1\n---\n',
  });
  await page.evaluate(() => {
    const app = window.__pluginApp;
    for (const p of ['A.md', 'B.md', 'Home.md', 'Dir/C.md']) {
      app.metadataCache._indexLocal(p, window.__disk[p]);
    }
    window.__queries = [];
    // Jasper's own table: its rows come from Rust.
    api.queryBase = async (rel, view) => {
      window.__queries.push(view);
      return {
        view_name: view || 'Board', view_type: 'table', columns: ['file.name'], total_rows: 1,
        rows: [{ path: 'A.md', frontmatter: { 'file.name': 'A.md' } }], groups: [],
      };
    };
    app.vault.adapter.read = p => api.readFile(p);
    const m = window.__obsidianModule;
    window.__log = [];
    window.__Board = class extends m.BasesView {
      constructor(controller, el) { super(controller); this.type = 'myBoard'; this.root = el.createDiv('board'); }
      onload() { window.__log.push('load'); }
      onunload() { window.__log.push('unload'); }
      onDataUpdated() { window.__log.push('data'); this.root.setText(this.data.data.map(e => e.file.basename).join(' ')); }
    };
    window.__register = () => app.viewRegistry.registerBasesView('myBoard', {
      name: 'Board', icon: 'x', factory: (c, el) => (window.__view = new window.__Board(c, el)),
    });
    window.__openBase = () => openFileInEditor('T', 'T.base');
    window.__board = () => document.querySelector('.bases-view .board')?.textContent;
  });
});

test('a registered view draws the sorted rows, with groups, config and names', async ({ page }) => {
  const r = await page.evaluate(async () => {
    window.__register();
    await window.__openBase();
    await window.__until(() => window.__board());
    const v = window.__view;
    return {
      board: window.__board(), log: window.__log.slice(),
      groups: v.data.groupedData.map(g => [g.hasKey() ? String(g.key) : null, g.entries.map(e => e.file.basename)]),
      order: v.config.getOrder(), sort: v.config.getSort(), name: v.config.name,
      label: [v.config.getDisplayName('note.due'), v.config.getDisplayName('note.status')],
      views: v.queryController.query.views.map(x => x.name),
      all: v.allProperties.includes('note.project') && v.allProperties.includes('file.name'),
      formula: v.data.data.map(e => e.getValue('formula.twice')?.data ?? null), rust: window.__queries.length,
    };
  });
  expect(r).toEqual({
    board: 'B A Home C', log: ['load', 'data'],
    groups: [['zeta', ['Home']], ['open', ['B', 'A']], [null, ['C']]],
    order: ['file.name', 'note.status', 'formula.twice'], sort: [{ property: 'note.rank', direction: 'DESC' }], name: 'Board',
    label: ['Due date', 'status'], views: ['Board', 'Plain'], all: true,
    formula: [20, 4, 2, null], rust: 0,
  });
});

test('entry values have the classes and fields plugins look at', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const m = window.__obsidianModule;
    const app = window.__pluginApp;
    const e = new m.BasesEntry({ app }, app.vault.getFileByPath('A.md'));
    const of = id => e.getValue(id);
    const el = document.createElement('div');
    of('note.project').renderTo(el, app.renderContext);
    new m.StringValue('<img src=x onerror=alert(1)>').renderTo(el, app.renderContext);
    new m.UrlValue('javascript:alert(1)').renderTo(el, app.renderContext);
    new m.HTMLValue('<b onclick="x">t</b>').renderTo(el, app.renderContext);
    return {
      types: ['note.status', 'rank', 'note.due', 'note.project', 'note.done', 'note.list', 'file.file'].map(p => of(p).constructor.name),
      due: String(of('note.due')), rank: of('rank').data, list: of('note.list').data, file: of('file.file').file.path,
      link: [of('note.project').data, String(of('note.project'))], missing: of('note.nope'),
      nullName: m.NullValue.value.constructor.name,
      html: el.querySelectorAll('img, [onclick], a[href]').length, anchors: el.querySelectorAll('a').length,
      ids: [m.parsePropertyId('formula.a.b'), m.parsePropertyId('x')],
      duration: m.DurationValue.parseFromString('PT1H').getMilliseconds(),
    };
  });
  expect(r).toEqual({
    types: ['StringValue', 'NumberValue', 'DateValue', 'LinkValue', 'BooleanValue', 'ListValue', 'FileValue'],
    due: '2026-01-02', rank: 2, list: ['a', 'b'], file: 'A.md', link: ['B', '[[B]]'], missing: null, nullName: 'NullValue',
    html: 0, anchors: 1, ids: [{ type: 'formula', name: 'a.b' }, { type: 'note', name: 'x' }], duration: 3600000,
  });
});

test('the open view follows the vault, and is unloaded with its tab', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const app = window.__pluginApp;
    window.__register();
    await window.__openBase();
    await window.__until(() => window.__board());
    const first = window.__view;
    app.metadataCache._indexLocal('B.md', '---\nrank: 1.5\n---\n');
    app.metadataCache.trigger('changed', app.vault.getFileByPath('B.md'), '', {});
    await window.__until(() => window.__board() === 'A B Home C');
    const same = window.__view === first;
    const board = window.__board();
    await openFileInEditor('Home', 'Home.md');
    await window.__until(() => window.__log.includes('unload'));
    app.metadataCache.trigger('changed', app.vault.getFileByPath('A.md'), '', {});
    await window.__wait(400);
    return { same, board, log: window.__log };
  });
  expect(r).toEqual({ same: true, board: 'A B Home C', log: ['load', 'data', 'data', 'unload'] });
});

test('a view setting is written to the file, over what is there by then', async ({ page }) => {
  const r = await page.evaluate(async () => {
    window.__register();
    await window.__openBase();
    await window.__until(() => window.__board());
    window.__disk['T.base'] = window.__disk['T.base'].replace('name: Plain', 'name: Plain\n    limit: 5');
    window.__view.config.set('collapsed', '["x"]');
    await window.__until(() => window.__writes.length);
    await window.__until(() => window.__log.filter(x => x === 'data').length > 1);
    const doc = window.__obsidianModule.parseYaml(window.__disk['T.base']);
    return { views: doc.views, writes: window.__writes.length, now: window.__view.config.get('collapsed'), log: window.__log };
  });
  expect(r.views[0].collapsed).toBe('["x"]');
  expect(r.views[0].groupBy).toEqual({ property: 'status', direction: 'DESC' });
  expect(r.views[1].limit).toBe(5);
  expect(r.writes).toBe(1);
  expect(r.now).toBe('["x"]');
  expect(r.log).toEqual(['load', 'data', 'data']);
});

test('a base opened before its plugin is drawn once the plugin registers, and goes back after', async ({ page }) => {
  const r = await page.evaluate(async () => {
    await window.__openBase();
    await window.__until(() => document.querySelector('.base-table'));
    const table = !!document.querySelector('.base-table');
    window.__register();
    const drawn = !!(await window.__until(() => window.__board()));
    window.__view.queryController.selectView('Plain');
    await window.__until(() => document.querySelector('.base-table'));
    const picked = [window.__queries.at(-1), !!document.querySelector('.bases-view')];
    _activeTab()._baseView = null;
    _loadBaseTab(_activeLeaf().id, _activeTab());
    await window.__until(() => window.__board());
    window.__pluginApp.viewRegistry.unregisterBasesView('myBoard');
    await window.__until(() => document.querySelector('.base-table'));
    return { table, drawn, picked, back: !document.querySelector('.bases-view') && !!document.querySelector('.base-table') };
  });
  expect(r).toEqual({ table: true, drawn: true, picked: ['Plain', false], back: true });
});

test('a view that throws shows the reason instead of a blank pane', async ({ page }) => {
  const text = await page.evaluate(async () => {
    window.__pluginApp.viewRegistry.registerBasesView('myBoard', { name: 'B', icon: 'x', factory: () => { throw new Error('boom'); } });
    await window.__openBase();
    await window.__until(() => document.querySelector('[data-role="base-table-container"]').textContent.includes('boom'));
    return document.querySelector('[data-role="base-table-container"]').textContent;
  });
  expect(text).toContain('boom');
});

// The start of the "All Tasks" base TaskNotes writes, its filters as they are.
const TASKS = (filters) => `# All Tasks

filters:
  and:
    - file.hasTag("task")
    - file.hasTag("archived") != true

formulas:
  daysUntilDue: 'if(due, ((number(date(due)) - number(today())) / 86400000).floor(), null)'
  loop: formula.loop + 1

views:
  - type: myBoard
    name: Tasks
    filters:
      and:
${filters}
    sort:
      - column: file.name
        direction: ASC
`;
const NOT_DONE = `        # Incomplete tasks
        - or:
          - and:
            - recurrence.isEmpty()
            - status != "done"
          - and:
            - recurrence.isEmpty() == false
            - complete_instances.map(date(value).format("YYYY-MM-DD")).contains(today().format("YYYY-MM-DD")) != true`;

test("the filters TaskNotes writes pick the right notes", async ({ page }) => {
  const VIEWS = {
    open: TASKS(NOT_DONE),
    today: TASKS(`${NOT_DONE}
        - or:
          - and:
            - due.isEmpty() == false
            - date(due).format("YYYY-MM-DD") == today().format("YYYY-MM-DD")`),
    overdue: TASKS(`        - due.isEmpty() == false
        - date(due) < today()`),
    week: TASKS(`        - date(due).format("YYYY-MM-DD") >= today().format("YYYY-MM-DD")
        - date(due).format("YYYY-MM-DD") <= (today() + "7 days").format("YYYY-MM-DD")`),
    unscheduled: TASKS('        - date(due).isEmpty()'),
    unblocked: TASKS(`        - or:
          - blockedBy.isEmpty()
          - "list(blockedBy).filter(file(if(value.isType(\\"object\\"), value.uid, value)).properties.status != \\"done\\").isEmpty()"`),
    project: TASKS('        - list(projects).map(file(value.replace(/^\\[[^\\]]+\\]\\((.*)\\)$/, "$1").replace(/%20/g, " ")).asLink()).contains(file("Home").asLink())'),
  };
  const r = await page.evaluate(async (views) => {
    const app = window.__pluginApp;
    const day = n => window.moment().add(n, 'days').format('YYYY-MM-DD');
    const notes = {
      'late.md': `tags: [task]\nstatus: open\ndue: ${day(-3)}\nblockedBy:\n  - uid: "[[now]]"`,
      'now.md': `tags: [task]\nstatus: open\ndue: ${day(0)}\nprojects: ["[[Home]]"]`,
      'soon.md': `tags: [task/sub]\nstatus: done\ndue: ${day(5)}`,
      'free.md': 'tags: [Task]\nstatus: open\nblockedBy:\n  - uid: "[[soon]]"',
      'again.md': `tags: [task]\nstatus: done\nrecurrence: daily\ncomplete_instances: [${day(-1)}]`,
      'again-done.md': `tags: [task]\nstatus: open\nrecurrence: daily\ncomplete_instances: [${day(0)}]`,
      'old.md': 'tags: [task, archived]\nstatus: open',
      'other.md': 'status: open',
    };
    for (const [p, fm] of Object.entries(notes)) {
      window.__disk[p] = `---\n${fm}\n---\n`;
      app._fileList.push(p);
      app.metadataCache._indexLocal(p, window.__disk[p]);
    }
    app._syncFromJasper('v', [...app._fileList], '', '/v');
    window.__register();
    const out = {};
    for (const [name, text] of Object.entries(views)) {
      window.__disk['T.base'] = text;
      window.__log.length = 0;
      _disposeBasesHost(_activeLeaf().id);
      if (_activeTab()?.type === 'base') _loadBaseTab(_activeLeaf().id, _activeTab()); else await window.__openBase();
      await window.__until(() => window.__log.includes('data'));
      out[name] = window.__board();
    }
    const value = (p, f) => window.__view.data.data.concat().map(e => e).find(e => e.file.path === p)?.getValue(`formula.${f}`);
    return { out, days: value('now.md', 'daysUntilDue')?.data, loop: value('now.md', 'loop')?.data ?? null };
  }, VIEWS);
  expect(r.out).toEqual({
    open: 'again free late now', today: 'now', overdue: 'late', week: 'now soon', unscheduled: 'again-done again free',
    unblocked: 'again-done again free now soon', project: 'now',
  });
  expect(r.days).toBe(0);
  expect(r.loop).toBeNull();
});

test('formulas follow the language, and a hostile one is stopped', async ({ page }) => {
  const r = await page.evaluate(() => {
    const m = window.__obsidianModule;
    const app = window.__pluginApp;
    const entry = new m.BasesEntry({ app }, app.vault.getFileByPath('A.md'));
    const run = f => new _FormulaRun(app, f, app.vault.getFileByPath('Home.md'));
    const value = (text) => { try { return String(run().evaluate(text, entry)); } catch (e) { return `! ${e.message.slice(0, 40)}`; } };
    const timed = (fn) => { const t = performance.now(); let got; try { got = String(fn()); } catch (e) { got = e.message; } return [got, performance.now() - t < 6000]; };
    const doubling = Object.fromEntries(Array.from({ length: 60 }, (_, i) => [`f${i}`, i ? `formula.f${i - 1} + formula.f${i - 1}` : '"xx"']));
    const nested = Array.from({ length: 12 }).reduce(e => `[1,2,3,4,5,6,7,8].map(${e})`, 'value');
    return {
      values: Object.fromEntries([
        '1 + 2 * 3 - 4 / 2', '(1 + 2) * 3', '-rank + 1', '!done', 'status + "-" + rank', 'list.join("/")', 'list[1]', 'list.length',
        'note["status"].upper()', 'file.name', 'file.basename.length', 'project.asFile().name', 'date("2026-03-01") - "1 day"',
        'date("2026-01-31").month', 'nope.contains("x")', 'nope == null', '"a,b".split(",").reverse().join("")', 'this.status', 'this.file.name',
        'list.reduce(acc + value, "")', '/^o/.matches(status)', '[3, 10, 2].sort().join(",")', "'it\\'s'", '2.5.round()',
        'constructor', 'list.constructor', 'file.constructor', 'foo()', '1 +', '"open',
      ].map(t => [t, value(t)])),
      regex: ['/(a+)+$/', '/(a|a)*b/', '/.*.*.*.*x/'].map(p => value(`${p}.matches("aaaa")`)),
      // Passes the check of the pattern alone; one match took over 20 s.
      slow: [['a{0,99}'.repeat(6) + 'x', 100], ['a?'.repeat(60) + 'a'.repeat(60), 60], ['(a|a)'.repeat(40) + 'x', 40], ['a*a*a*x', 500]]
        .map(([p, n]) => timed(() => run().evaluate(`/${p}/.matches("${'a'.repeat(n)}")`, entry))),
      usual: [['^(todo|in progress|done)$', 'done'], ['https?://[^/]+/.*', `see https://example.com/${'a'.repeat(470)}`], ['(\\d{4})-(\\d{1,2})-(\\d{1,2})', '2026-12-23'], ['.*draft.*', `${'word '.repeat(90)}draft`]]
        .map(([p, t]) => value(`/${p.replaceAll('/', '\\/')}/.matches("${t}")`)),
      doubling: timed(() => run(doubling).evaluate('formula.f59.length', entry)),
      nested: timed(() => run().evaluate(nested, entry)),
      deep: timed(() => run().evaluate('('.repeat(3000) + '1' + ')'.repeat(3000), entry)),
      long: timed(() => run().evaluate(Array(3000).fill('1').join('+'), entry)),
    };
  });
  expect(r.values).toEqual({
    '1 + 2 * 3 - 4 / 2': '5', '(1 + 2) * 3': '9', '-rank + 1': '-1', '!done': 'false', 'status + "-" + rank': 'open-2',
    'list.join("/")': 'a/b', 'list[1]': 'b', 'list.length': '2', 'note["status"].upper()': 'OPEN', 'file.name': 'A.md',
    'file.basename.length': '1', 'project.asFile().name': 'B.md', 'date("2026-03-01") - "1 day"': '2026-02-28',
    'date("2026-01-31").month': '1', 'nope.contains("x")': '', 'nope == null': 'true', '"a,b".split(",").reverse().join("")': 'ba',
    'this.status': 'zeta', 'this.file.name': 'Home.md', 'list.reduce(acc + value, "")': 'ab', '/^o/.matches(status)': 'true',
    '[3, 10, 2].sort().join(",")': '2,3,10', "'it\\'s'": "it's", '2.5.round()': '3',
    constructor: '', 'list.constructor': '', 'file.constructor': '',
    'foo()': '! unknown function "foo"', '1 +': expect.stringMatching(/^! unexpected/), '"open': expect.stringMatching(/^! unexpected/),
  });
  for (const p of r.regex) expect(p).toContain('pattern not supported');
  expect(r.slow).toEqual(Array(4).fill(['text too long for a pattern', true]));
  expect(r.usual).toEqual(['true', 'true', 'true', 'true']);
  expect(r.doubling).toEqual(['formula result too big', true]);
  expect(r.nested).toEqual(['the filters or formulas take too long', true]);
  expect(r.deep).toEqual(['formula nested too deeply', true]);
  expect(r.long).toEqual(['formula too long', true]);
});

test("setViewState takes Obsidian's name for a base, and the view to show", async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { workspace, vault } = window.__pluginApp;
    window.__register();
    const leaf = workspace.getLeaf('tab');
    await leaf.openFile(vault.getFileByPath('T.base'));
    await window.__until(() => window.__board());
    const before = [leaf.view.getViewType(), leaf.getViewState().type];
    // TaskNotes, after it opened one of its bases.
    const pick = viewName => leaf.setViewState({ type: 'bases', state: { ...leaf.view.getState(), file: 'T.base', viewName } });
    await pick('Board');
    await window.__wait(100);
    const height = document.querySelector('.bases-view')?.offsetHeight > 100;
    const board = window.__board();
    await pick('Plain');
    await window.__until(() => window.__queries.includes('Plain'));
    return {
      before, height, board, tab: _activeTab().type, view: leaf.getViewState().state.viewName,
      found: workspace.getLeavesOfType('bases').length, plugin: !!document.querySelector('.bases-view'),
    };
  });
  expect(r).toEqual({
    before: ['bases', 'bases'], height: true, board: 'B A Home C', tab: 'base', view: 'Plain', found: 1, plugin: false,
  });
});
