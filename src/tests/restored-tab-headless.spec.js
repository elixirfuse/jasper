// A tab restored from workspace.json has no text until it is read from disk.
// Mounting it early put an empty editor over the note and saved that emptiness.
const { test, expect } = require('@playwright/test');

test('switching to a restored tab never writes an empty note', async ({ page }) => {
  await page.goto('/index.html');
  const result = await page.evaluate(async () => {
    const disk = { 'A.md': 'alpha', 'B.md': 'bravo', 'C.md': 'charlie' };
    const writes = [];
    api.readFile = async path => disk[path];
    api.writeFile = async (path, text) => { writes.push([path, text]); disk[path] = text; };
    const wait = () => new Promise(r => setTimeout(r, 900));
    state.workspace = deserializeWorkspace({
      root: { kind: 'leaf', id: 'leaf-1', activeTabId: 'tab-a', tabs: ['A', 'B', 'C'].map(n =>
        ({ id: 'tab-' + n.toLowerCase(), title: n, type: 'md', path: n + '.md' })) },
      activeLeafId: 'leaf-1',
    });
    renderWorkspaceTree();
    await wait();
    const shown = () => getEditorHandle('leaf-1')?.getDoc();
    const first = shown();
    openFileInEditor('B', 'B.md');
    await wait();
    const second = shown();
    openFileInEditor('C', 'C.md');
    openFileInEditor('A', 'A.md'); // leave C before its read resolves
    await wait();
    // A saved id far past the counter must not be handed out again.
    state.workspace = deserializeWorkspace({
      root: { kind: 'leaf', id: 'leaf-1', activeTabId: 'tab-500', tabs: [
        { id: 'tab-500', title: 'A', type: 'md', path: 'A.md' },
        { id: 'tab-500', title: 'B', type: 'md', path: 'B.md' },
      ] },
      activeLeafId: 'leaf-1',
    });
    renderWorkspaceTree();
    openFileInEditor('C', 'C.md');
    await wait();
    const ids = state.workspace.root.tabs.map(t => t.id);
    const third = shown();
    return { ids, third, first, second, disk, emptied: writes.filter(([, text]) => !text) };
  });
  expect(result.emptied).toEqual([]);
  expect(result.disk).toEqual({ 'A.md': 'alpha', 'B.md': 'bravo', 'C.md': 'charlie' });
  expect(result.first).toBe('alpha');
  expect(result.second).toBe('bravo');
  expect(new Set(result.ids).size).toBe(result.ids.length);
  expect(result.third).toBe('charlie');
});
