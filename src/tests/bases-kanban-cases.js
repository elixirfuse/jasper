// Test cases for bases-kanban-headless.html (kept separate so the fixture
// stays readable). Uses the fixture's helpers: load, dragTo, col, card, ...
'use strict';

(async () => {
  try {
    // ── Kanban render + "Showing X of Y" ─────────────────────
    await load(STATUS_BOARD);
    assert('kanban renders one column per group', cols().length === 3, 'cols=' + cols().length);
    assert('cards land in their group column',
      col('v:todo').querySelectorAll('.base-card').length === 2
        && col('v:done').querySelectorAll('.base-card').length === 1);
    const missingTitle = col('missing').querySelector('.base-kanban-title').textContent;
    assert('missing-value column uses the localized "(No value)" label',
      missingTitle === I18n.t('bases.group_none'), missingTitle);
    const count = container().querySelector('.base-count');
    assert('"Showing X of Y" shows when limit truncated results',
      count && count.textContent === I18n.t('bases.showing_of', { shown: 4, total: 5 }),
      count && count.textContent);
    assert('cards are draggable for a frontmatter groupBy', card('Notes/a.md').draggable === true);

    // ── Drop -> set_frontmatter_property ─────────────────────
    const queriesBefore = countOf('query_base');
    await dragTo('Notes/a.md', 'v:done');
    const w = lastOf('set_frontmatter_property');
    assert('drop writes the target column value into the note',
      w && w.args.rel === 'Notes/a.md' && w.args.key === 'status' && w.args.value === 'done',
      JSON.stringify(w && w.args));
    assert('drop never moves the file for a property groupBy', countOf('rename_entry') === 0);
    assert('base is re-queried after a successful drop', countOf('query_base') === queriesBefore + 1);
    assert('a clean open tab of the moved note is refreshed', refreshed.includes('Notes/a.md'));

    const writesBefore = countOf('set_frontmatter_property');
    await dragTo('Notes/c.md', 'v:done');
    assert('dropping into the same column writes nothing',
      countOf('set_frontmatter_property') === writesBefore);

    await dragTo('Notes/b.md', 'missing');
    const rm = lastOf('set_frontmatter_property');
    assert('drop into the "(No value)" column removes the property (value null)',
      rm && rm.args.rel === 'Notes/b.md' && rm.args.value === null, JSON.stringify(rm && rm.args));

    // ── Dirty tab refusal ────────────────────────────────────
    state.workspace.root.tabs[1].dirty = true;
    const beforeDirty = countOf('set_frontmatter_property');
    await dragTo('Notes/a.md', 'v:done');
    assert('a note with unsaved edits is not written; user is told why',
      countOf('set_frontmatter_property') === beforeDirty
        && toasts.includes(I18n.t('bases.kanban_unsaved')), JSON.stringify(toasts));
    state.workspace.root.tabs[1].dirty = false;

    // ── note.* key strip ─────────────────────────────────────
    await load(Object.assign({}, STATUS_BOARD, { group_by: 'note.status' }));
    await dragTo('Notes/c.md', 'v:todo');
    const ns = lastOf('set_frontmatter_property');
    assert('note.status groupBy writes frontmatter key "status"',
      ns && ns.args.key === 'status' && ns.args.value === 'todo', JSON.stringify(ns && ns.args));

    // ── file.folder -> rename_entry ──────────────────────────
    const FOLDER_BOARD = {
      view_name: 'Folders', view_type: 'kanban', columns: [], rows: [],
      group_by: 'file.folder', total_rows: 2,
      groups: [
        { key: '', rows: [row('root.md')] },
        { key: 'Projects', rows: [row('Projects/x.md')] },
      ],
    };
    await load(FOLDER_BOARD);
    assert('no "Showing X of Y" when nothing is truncated', !container().querySelector('.base-count'));
    assert('root folder column is labelled "/"',
      col('v:').querySelector('.base-kanban-title').textContent === '/');
    const propWrites = countOf('set_frontmatter_property');
    await dragTo('root.md', 'v:projects');
    const mv = lastOf('rename_entry');
    assert('file.folder drop moves the file via rename_entry (links rewritten)',
      mv && mv.args.from === 'root.md' && mv.args.to === 'Projects/root.md' && mv.args.updateLinks === true,
      JSON.stringify(mv && mv.args));
    assert('file.folder drop does not write frontmatter',
      countOf('set_frontmatter_property') === propWrites);
    await dragTo('Projects/x.md', 'v:');
    const mvRoot = lastOf('rename_entry');
    assert('drop into the root column moves the file to the vault root',
      mvRoot && mvRoot.args.from === 'Projects/x.md' && mvRoot.args.to === 'x.md',
      JSON.stringify(mvRoot && mvRoot.args));

    // ── formula.* is read-only ───────────────────────────────
    await load(Object.assign({}, STATUS_BOARD, { group_by: 'formula.bucket' }));
    assert('formula groupBy cards are not draggable', card('Notes/a.md').draggable === false);

    // ── Column collapse ──────────────────────────────────────
    await load(STATUS_BOARD);
    const toggle = col('v:todo').querySelector('.base-group-toggle');
    toggle.click();
    assert('column collapse toggles class + aria-expanded',
      col('v:todo').classList.contains('collapsed') && toggle.getAttribute('aria-expanded') === 'false');

    // ── Groups menu: hide, reorder, add ──────────────────────
    container().querySelector('.base-group-menu-btn').click();
    await tick(); // outside-click/Escape listeners attach on the next task
    let menu = document.querySelector('.base-group-menu');
    assert('Groups menu opens listing every group', menu && menu.querySelectorAll('.base-group-menu-item').length === 3);
    menu.querySelector('.base-group-menu-item[data-group-id="v:done"] input[type="checkbox"]').click();
    assert('unchecking a group hides its column', !col('v:done') && cols().length === 2);
    assert('collapse state survives a menu re-render', col('v:todo').classList.contains('collapsed'));
    menu.querySelector('.base-group-menu-item[data-group-id="v:done"] input[type="checkbox"]').click();
    assert('re-checking shows it again', !!col('v:done'));
    const doneUp = menu.querySelectorAll('.base-group-menu-item[data-group-id="v:done"] button')[0];
    doneUp.click();
    assert('menu stays open after a reorder click', document.body.contains(menu));
    const order = cols().map(c => c.dataset.groupId);
    assert('"Move up" reorders columns', order[0] === 'v:done' && order[1] === 'v:todo', JSON.stringify(order));

    const input = menu.querySelector('.base-group-add-input');
    input.value = 'Review';
    menu.querySelector('.base-group-add').dispatchEvent(new Event('submit', { cancelable: true }));
    assert('"Add group" creates an empty column', !!col('v:review') && col('v:review').querySelectorAll('.base-card').length === 0);
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await tick();
    assert('Escape closes the Groups menu', !document.querySelector('.base-group-menu'));

    await dragTo('Notes/d.md', 'v:review');
    const add = lastOf('set_frontmatter_property');
    assert('dropping into an added column writes its name',
      add && add.args.rel === 'Notes/d.md' && add.args.value === 'Review', JSON.stringify(add && add.args));
    assert('re-query keeps the session group order', cols()[0].dataset.groupId === 'v:done');

    // ── Collapsible groups in a table view ───────────────────
    await load(Object.assign({}, STATUS_BOARD, { view_type: 'table', view_name: 'Tbl' }));
    const section = container().querySelector('.base-group[data-group-id="v:todo"]');
    assert('grouped table renders collapsible sections', section && section.querySelector('.base-group-toggle'));
    section.querySelector('.base-group-toggle').click();
    assert('table group collapses', section.classList.contains('collapsed'));
    assert('table view has a Groups menu but no add-group form', (() => {
      container().querySelector('.base-group-menu-btn').click();
      const m = document.querySelector('.base-group-menu');
      const ok = m && !m.querySelector('.base-group-add');
      if (m) m.remove();
      return ok;
    })());
  } catch (e) {
    assert('no exception thrown', false, String(e && e.stack || e));
  }
  printResults();
})();
