// Static guards for src/styles/obsidian-compat.css (the Obsidian CSS variable
// contract for plugin and theme CSS). No browser: these read the stylesheets
// and, when present, the local (gitignored) Obsidian docs snapshot from disk.
//
// What each guard protects:
//   1. No name is defined both here and in jasper's own stylesheets. The compat
//      layer only fills gaps; a second definition would silently fight the
//      first by source order.
//   2. Every var() the layer references resolves to a name defined somewhere.
//   3. The scheme primitives reference only jasper raw palette tokens. Themes
//      restate Obsidian's derivations (--text-muted: var(--color-base-70)), so
//      a primitive that pointed at an Obsidian-named variable would form a
//      var() cycle and void both.
//   4. Every app-side variable in the docs snapshot is defined. Obsidian
//      Publish variables are out of scope.
//
// Computed values (the ramp order, live accent, theme overrides) are checked
// in a real engine by themes-headless.

const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..', '..');
const STYLES = path.join(ROOT, 'src', 'styles');
const COMPAT = path.join(STYLES, 'obsidian-compat.css');
const DOCS = path.join(ROOT, '.agents', 'skills', 'obsidian-api', 'docs', 'css');

const stripComments = css => css.replace(/\/\*[\s\S]*?\*\//g, '');
const definedIn = css => new Set(stripComments(css).match(/--[a-zA-Z0-9-]+(?=\s*:)/g) || []);
const referencedIn = css => new Set(
  [...stripComments(css).matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map(m => m[1]),
);

function walk(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap(e => (
    e.isDirectory() ? walk(path.join(dir, e.name)) : [path.join(dir, e.name)]
  ));
}

const compatCss = fs.readFileSync(COMPAT, 'utf8');
const otherCss = fs.readdirSync(STYLES)
  .filter(f => f.endsWith('.css') && f !== 'obsidian-compat.css')
  .map(f => fs.readFileSync(path.join(STYLES, f), 'utf8'))
  .join('\n');
const compatDefined = definedIn(compatCss);
const otherDefined = definedIn(otherCss);

test.describe('obsidian-compat.css static guards', () => {
  test('defines no name that jasper stylesheets already define', () => {
    const both = [...compatDefined].filter(n => otherDefined.has(n)).sort();
    expect(both, 'defined in both obsidian-compat.css and another stylesheet').toEqual([]);
  });

  test('every var() reference resolves to a defined name', () => {
    const dangling = [...referencedIn(compatCss)]
      .filter(n => !compatDefined.has(n) && !otherDefined.has(n))
      .sort();
    expect(dangling, 'referenced but defined nowhere').toEqual([]);
  });

  test('scheme primitives reference only jasper raw palette tokens', () => {
    const RAW = new Set([
      '--background', '--card', '--secondary', '--foreground', '--muted-foreground', '--accent',
    ]);
    const css = stripComments(compatCss);
    const bad = [];
    for (const m of css.matchAll(/(--color-base-\d+|--color-accent-[12])\s*:\s*([^;]+);/g)) {
      for (const ref of m[2].matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)) {
        if (!RAW.has(ref[1])) bad.push(`${m[1]} -> ${ref[1]}`);
      }
    }
    expect(css.match(/--color-base-\d+\s*:/g) || [], 'ramp stops found').toHaveLength(12);
    expect(bad, 'primitive references a non-raw token (var() cycle risk)').toEqual([]);
  });

  test('covers every documented app-side Obsidian variable', () => {
    test.skip(!fs.existsSync(DOCS), 'Obsidian docs snapshot not present');
    // Names that appear in backticks in the docs but are not variables to
    // define. Keep this list short and explained.
    const NOT_VARIABLES = new Set([
      '--size', // Spacing.md prose: "the predefined `--size` CSS variables"
      // Docs typo for --nav-heading-color-collapsed-hover (the real name in
      // Obsidian's app.css, asserted below).
      '--nav-heading-color-colapsed-hover',
    ]);
    const documented = new Set();
    for (const file of walk(DOCS)) {
      if (!file.endsWith('.md') || file.split(path.sep).includes('Publish')) continue;
      for (const m of fs.readFileSync(file, 'utf8').matchAll(/`(--[a-zA-Z0-9-]+)`/g)) {
        documented.add(m[1]);
      }
    }
    expect(documented.size, 'docs snapshot parsed').toBeGreaterThan(500);
    const missing = [...documented]
      .filter(n => !NOT_VARIABLES.has(n) && !compatDefined.has(n) && !otherDefined.has(n))
      .sort();
    expect(missing, 'documented by Obsidian, defined nowhere in src/styles').toEqual([]);
    expect(compatDefined.has('--nav-heading-color-collapsed-hover')).toBe(true);
  });
});

// Obsidian class hooks that live in static markup. The ones built in JS are
// asserted where their renderer is tested (file-tree, batch-ux, plugins).
test.describe('Obsidian class hooks in index.html', () => {
  const html = fs.readFileSync(path.join(ROOT, 'src', 'index.html'), 'utf8');
  const classesOf = (id) => {
    const tag = html.match(new RegExp(`<[a-z]+[^>]*\\bid="${id}"[^>]*>`));
    const cls = tag && tag[0].match(/\bclass="([^"]*)"/);
    return cls ? cls[1].split(/\s+/) : [];
  };

  test('sidebars carry the split classes, and a collapsed one says so both ways', () => {
    expect(classesOf('left-panel')).toEqual(expect.arrayContaining(['mod-sidebar', 'mod-left', 'mod-left-split']));
    const right = classesOf('right-panel');
    expect(right).toEqual(expect.arrayContaining(['mod-sidebar', 'mod-right', 'mod-right-split']));
    // setRightPanel keeps the two in step at runtime; the markup must start in step.
    expect(right.includes('is-collapsed')).toBe(right.includes('collapsed'));
    expect(classesOf('left-panel').includes('is-collapsed')).toBe(classesOf('left-panel').includes('collapsed'));
  });

  test('sidebar toolbars are .nav-header, never .view-header', () => {
    // Obsidian hides .view-header inside .mod-left-split / .mod-right-split, so
    // a sidebar header carrying it would vanish under any theme that copies
    // that rule. Sidebar toolbars are .nav-header > .nav-buttons-container.
    const panelHeaders = html.match(/<div class="panel-header[^"]*">/g) || [];
    expect(panelHeaders.length).toBeGreaterThan(0);
    for (const h of panelHeaders) expect(h).not.toMatch(/\bview-header\b/);
    expect(html).toMatch(/<div class="panel-header nav-header">\s*<span class="panel-title"[^>]*>[^<]*<\/span>\s*<div class="panel-toolbar nav-buttons-container">/);
  });
});
