// Static guard: translated, not just present. settings-headless enforces key
// PARITY across locales, which a file full of copied English passes. The
// Publish UI shipped that way (English in 10 of 15 locales) and nothing
// failed. This guard fails when a locale value is byte-identical to English
// for a key under a checked prefix, unless that value is allowlisted as
// legitimately the same in that language (loanwords, file names, syntax).
//
// No browser: the translation files are plain scripts that assign into a
// global TRANSLATIONS object, so they are evaluated in a Node vm context.

const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const DIR = path.resolve(__dirname, '..', 'js', 'translations');

// Prefixes held to "fully translated". Add a prefix once its strings are done.
const CHECKED_PREFIXES = ['publish.'];

// Values that are correctly identical to English, per locale. Keyed by
// locale, then key. Keep each entry justified by the language, not by
// convenience: an entry here hides a missing translation forever.
const ALLOWED_IDENTICAL = {
  // "Logo" is the standard word in each of these (Obsidian uses it too).
  de: ['publish.logo'],
  it: ['publish.logo'],
  tr: ['publish.logo'],
  // French plurals "Sites" and "Options" match English.
  fr: ['publish.sites_short', 'publish.options_short', 'publish.logo'],
  // Brazilian Portuguese uses the loanwords "sites" and "logo".
  pt: ['publish.sites_short', 'publish.logo'],
  // "Folder" is the standard Polish term.
  pl: ['publish.folder_short', 'publish.logo'],
  // "Publish" is the product name; Obsidian's es also leaves it. "General" is Spanish.
  es: ['publish.title', 'publish.opt_general'],
  // "Folder" is the standard Indonesian term; "Logo" is a loanword.
  id: ['publish.folder_short', 'publish.logo'],
  // Dutch plurals "Sites" and "Filters" match English; "Logo" is a loanword.
  nl: ['publish.sites_short', 'publish.filters_short', 'publish.logo'],
  // "Logo" is the usual Vietnamese UI term.
  vi: ['publish.logo'],
};

function load(locale) {
  const ctx = { TRANSLATIONS: {} };
  vm.runInNewContext(fs.readFileSync(path.join(DIR, `${locale}.js`), 'utf8'), ctx);
  return ctx.TRANSLATIONS[locale];
}

const locales = fs.readdirSync(DIR)
  .filter(f => /^[a-z]{2}\.js$/.test(f) && f !== 'en.js')
  .map(f => f.slice(0, 2));

test('checked prefixes are translated in every locale', () => {
  const en = load('en');
  const keys = Object.keys(en).filter(k => CHECKED_PREFIXES.some(p => k.startsWith(p)));
  expect(keys.length).toBeGreaterThan(0);

  const untranslated = {};
  for (const locale of locales) {
    const t = load(locale);
    const allowed = new Set(ALLOWED_IDENTICAL[locale] || []);
    const bad = keys.filter(k => t[k] === en[k] && !allowed.has(k));
    if (bad.length) untranslated[locale] = bad;
  }
  const summary = Object.entries(untranslated).map(([l, ks]) => `${l}: ${ks.length} (${ks.slice(0, 3).join(', ')}...)`);
  expect(summary, 'values still identical to English').toEqual([]);
});

test('allowlist has no stale entries', () => {
  // An allowlisted key that is now translated (or no longer exists) should be
  // removed, so the list stays an honest record of intentional matches.
  const en = load('en');
  const stale = [];
  for (const [locale, keys] of Object.entries(ALLOWED_IDENTICAL)) {
    const t = load(locale);
    for (const k of keys) if (t[k] !== en[k]) stale.push(`${locale}:${k}`);
  }
  expect(stale).toEqual([]);
});

test('all static i18n keys in index.html and js/ exist in en.js and every locale', () => {
  const en = load('en');
  const enKeys = new Set(Object.keys(en));
  const srcRoot = path.resolve(__dirname, '..');

  function walk(dir, out = []) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const p = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === 'tests' || entry.name === 'vendor' || entry.name === 'translations') continue;
        walk(p, out);
      } else if (/\.(html|js)$/.test(entry.name)) {
        out.push(p);
      }
    }
    return out;
  }

  const missingInEn = [];
  for (const f of walk(srcRoot)) {
    const text = fs.readFileSync(f, 'utf8');
    const rel = path.relative(srcRoot, f);
    let m;
    const reT = /I18n\.t\(\s*["']([a-z0-9_.-]+)["']/gi;
    while ((m = reT.exec(text)) !== null) {
      if (!m[1].endsWith('.') && !enKeys.has(m[1])) missingInEn.push(`${rel}: ${m[1]}`);
    }
    const reAttr = /data-i18n-(?:text|title|placeholder|aria-label)=["']([a-z0-9_.-]+)["']/gi;
    while ((m = reAttr.exec(text)) !== null) {
      if (!enKeys.has(m[1])) missingInEn.push(`${rel}: ${m[1]}`);
    }
  }
  expect(missingInEn, 'static i18n keys missing from en.js').toEqual([]);

  for (const locale of locales) {
    const t = load(locale);
    const missing = [...enKeys].filter(k => !(k in t));
    expect(missing, `keys missing in ${locale}.js`).toEqual([]);
  }
});

test('placeholders use the ${name} form I18n.t fills in', () => {
  // `{name}` reaches the user as is. `{{date}}` is literal template help.
  const bad = [];
  for (const locale of ['en', ...locales]) {
    for (const [key, value] of Object.entries(load(locale))) {
      if (/(?<![${])\{[a-zA-Z_]+\}(?!\})/.test(value)) bad.push(`${locale}: ${key}`);
    }
  }
  expect(bad).toEqual([]);
});

test('icon-only buttons in index.html have title and aria-label', () => {
  const html = fs.readFileSync(path.resolve(__dirname, '..', 'index.html'), 'utf8');
  const btnRe = /<button\b([^>]*)>([\s\S]*?)<\/button>/g;
  const bad = [];
  let m;
  while ((m = btnRe.exec(html)) !== null) {
    const attrs = m[1];
    const inner = m[2].replace(/<svg[\s\S]*?<\/svg>/g, '').replace(/<[^>]+>/g, '').trim();
    if (!inner || /^[×✕+\-−⋯•↺▾▸↑↓←→Aaⓘ&times;&minus;]+$/.test(inner)) {
      const hasTitle = /title=|data-i18n-title=/.test(attrs);
      const hasAria = /aria-label=|data-i18n-aria-label=/.test(attrs);
      if (!hasTitle || !hasAria) {
        bad.push(attrs.trim().slice(0, 80));
      }
    }
  }
  expect(bad, 'icon-only buttons missing title or aria-label').toEqual([]);
});
