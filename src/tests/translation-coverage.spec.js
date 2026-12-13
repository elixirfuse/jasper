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
