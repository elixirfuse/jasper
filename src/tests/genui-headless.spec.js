// ```openui note block headless test. Coverage + manual residuals are listed
// in genui-headless.html's header comment.

const { test, expect } = require('@playwright/test');

const N = (type, props) => ({ type, props });

const GOOD = N('Stack', { children: [
  N('Card', { title: 'Sprint 14', children: [
    N('Stack', { direction: 'row', children: [
      N('Metric', { label: 'Done', value: 18 }),
      N('Metric', { label: 'Open', value: 5, caption: '2 blocked' }),
    ] }),
    N('Progress', { label: 'Complete', value: 140 }),
  ] }),
  N('Table', { columns: [
    N('Col', { label: 'Task', data: ['Parser', 'Docs'] }),
    N('Col', { label: 'Status', data: [N('Tag', { text: 'done', color: 'green' }), N('Tag', { text: 'blocked', color: 'red' })] }),
  ] }),
  N('Callout', { kind: 'warning', title: 'Heads up', children: [N('Text', { text: 'Ship Friday', variant: 'muted' })] }),
  N('List', { items: ['a', 'b'], ordered: true }),
  N('NoteLink', { target: 'Projects/Plan#Goals', label: 'The plan' }),
] });

test.describe('genui note blocks — headless', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/tests/genui-headless.html');
  });

  test('plugin off: the fence stays code and nothing is invoked', async ({ page }) => {
    const r = await page.evaluate(async () => {
      state.corePluginStates.genui = false;
      const rv = await window.__sweep(['root = Text("x")']);
      return { pre: rv.querySelectorAll('pre').length, calls: window.__calls.length };
    });
    expect(r).toEqual({ pre: 1, calls: 0 });
  });

  test('draws every component', async ({ page }) => {
    const r = await page.evaluate(async (tree) => {
      window.__results['good'] = { root: tree, errorCodes: [] };
      const rv = await window.__sweep(['good']);
      const q = s => rv.querySelector(s);
      return {
        pre: rv.querySelectorAll('pre').length,
        block: !!q('.genui-block'),
        title: q('.genui-card-title').textContent,
        row: !!q('.genui-stack.genui-row'),
        caption: q('.genui-metric-caption').textContent,
        progressWidth: q('.genui-progress-fill').style.width,
        progressLabel: q('.genui-progress-label').textContent,
        headers: Array.from(rv.querySelectorAll('.genui-table th')).map(th => th.textContent),
        cells: Array.from(rv.querySelectorAll('.genui-table td')).map(td => td.textContent),
        greenTag: !!q('.genui-tag--green'),
        callout: !!q('.genui-callout--warning'),
        muted: !!q('.genui-text--muted'),
        ol: rv.querySelectorAll('ol.genui-list li').length,
        link: { href: q('a').getAttribute('href'), wl: q('a').getAttribute('data-wikilink'), text: q('a').textContent },
        error: !!q('.genui-error'),
      };
    }, GOOD);
    expect(r).toEqual({
      pre: 0, block: true, title: 'Sprint 14', row: true, caption: '2 blocked',
      progressWidth: '100%', progressLabel: 'Complete 100%',
      headers: ['Task', 'Status'], cells: ['Parser', 'done', 'Docs', 'blocked'],
      greenTag: true, callout: true, muted: true, ol: 2,
      link: { href: '#', wl: 'Projects/Plan#Goals', text: 'The plan' },
      error: false,
    });
  });

  test('hostile trees draw nothing executable', async ({ page }) => {
    const r = await page.evaluate(async () => {
      const N = (type, props) => ({ type, props });
      let deep = N('Text', { text: 'bottom' });
      for (let i = 0; i < 300; i++) deep = N('Stack', { children: [deep] });
      const tree = N('Stack', { children: [
        N('script', { text: 'window.__pwned = 1' }),
        N('img', { src: 'x', onerror: 'window.__pwned = 1' }),
        N('__proto__', {}),
        N('constructor', {}),
        N('toString', {}),
        N('Text', { text: '<img src=x onerror="window.__pwned=1">', onclick: 'window.__pwned=1', variant: 'body onload' }),
        N('Tag', { text: 't', color: 'red genui-x" onmouseover="x' }),
        N('Callout', { kind: 'info x', children: [N('Text', { text: { nested: true } })] }),
        N('NoteLink', { target: 'javascript:window.__pwned=1' }),
        N('NoteLink', { target: '   ' }),
        N('Progress', { label: 'p', value: 'NaN; width: 9999px' }),
        deep,
        N('List', { items: new Array(20000).fill('i') }),
      ] });
      window.__results['hostile'] = { root: tree, errorCodes: [] };
      const rv = await window.__sweep(['hostile']);
      const all = Array.from(rv.querySelectorAll('*'));
      const allowedTags = new Set(['DIV', 'SECTION', 'P', 'SPAN', 'UL', 'OL', 'LI', 'TABLE', 'THEAD', 'TBODY', 'TR', 'TH', 'TD', 'A']);
      return {
        pwned: !!window.__pwned,
        badTags: all.filter(e => !allowedTags.has(e.tagName)).map(e => e.tagName),
        onAttrs: all.flatMap(e => Array.from(e.attributes).map(a => a.name)).filter(n => n.startsWith('on')),
        badClasses: all.flatMap(e => Array.from(e.classList)).filter(c => !/^genui-[a-z-]+$/.test(c) && c !== ''),
        hrefs: all.filter(e => e.hasAttribute('href')).map(e => e.getAttribute('href')),
        links: all.filter(e => e.tagName === 'A').length,
        text: rv.querySelector('.genui-text').textContent,
        variantFallback: !!rv.querySelector('.genui-text--body'),
        tagFallback: !!rv.querySelector('.genui-tag--gray'),
        calloutFallback: !!rv.querySelector('.genui-callout--info'),
        progressWidth: rv.querySelector('.genui-progress-fill').style.width,
        nodes: all.length,
        reachedBottom: rv.textContent.includes('bottom'),
      };
    });
    expect(r.pwned).toBe(false);
    expect(r.badTags).toEqual([]);
    expect(r.onAttrs).toEqual([]);
    expect(r.badClasses).toEqual([]);
    // The javascript: target is only a data-wikilink value; href stays '#'.
    expect(r.hrefs).toEqual(['#']);
    expect(r.links).toBe(1);
    expect(r.text).toBe('<img src=x onerror="window.__pwned=1">');
    expect(r.variantFallback).toBe(true);
    expect(r.tagFallback).toBe(true);
    expect(r.calloutFallback).toBe(true);
    expect(r.progressWidth).toBe('0%');
    // Node budget and depth cap both hold.
    expect(r.nodes).toBeLessThan(5200);
    expect(r.reachedBottom).toBe(false);
  });

  test('a failed render keeps the source and adds one note', async ({ page }) => {
    const r = await page.evaluate(async () => {
      window.__results['bad'] = { root: null, errorCodes: ['unknown-component', 'no-root'] };
      const rv = await window.__sweep(['bad']);
      await runPostProcessors(rv); // second sweep over the same DOM
      return {
        pre: rv.querySelectorAll('pre').length,
        notes: Array.from(rv.querySelectorAll('.genui-error')).map(n => n.textContent),
        calls: window.__calls.length,
      };
    });
    expect(r.pre).toBe(1);
    expect(r.notes).toEqual(['Some of this block could not be drawn (unknown-component, no-root)']);
    expect(r.calls).toBe(1);
  });

  test('a partial render draws the tree and lists the codes', async ({ page }) => {
    const r = await page.evaluate(async () => {
      window.__results['part'] = { root: { type: 'Text', props: { text: 'ok' } }, errorCodes: ['unknown-component'] };
      const rv = await window.__sweep(['part']);
      return { text: rv.querySelector('.genui-text').textContent, note: rv.querySelector('.genui-block .genui-error').textContent };
    });
    expect(r).toEqual({ text: 'ok', note: 'Some of this block could not be drawn (unknown-component)' });
  });

  test('a fence detached during the render is left alone', async ({ page }) => {
    const r = await page.evaluate(async () => {
      window.__results['slow'] = { root: { type: 'Text', props: { text: 'late' } }, errorCodes: [] };
      window.__delay = 50;
      const rv = document.getElementById('rv');
      const pending = window.__sweep(['slow']);
      await new Promise(res => setTimeout(res, 10));
      const pre = rv.querySelector('pre');
      pre.remove();
      await pending;
      return { blocks: document.querySelectorAll('.genui-block').length };
    });
    expect(r.blocks).toBe(0);
  });
});
