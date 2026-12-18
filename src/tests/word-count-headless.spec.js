// Status-bar counts follow Obsidian's rules: the frontmatter is not counted,
// a word is a run of letters, digits (1,000.5 is one number), hyphens and
// apostrophes (so a bullet's lone '-' counts, as in Obsidian), each CJK character is a word of its own, and characters are
// the body's length. fixtures/markdown-test.md is the comparison note:
// Obsidian 1.15.1 shows "268 words" and "1,841 characters" for it.
const fs = require('fs');
const path = require('path');
const { test, expect } = require('@playwright/test');

const NOTE = fs.readFileSync(path.join(__dirname, 'fixtures', 'markdown-test.md'), 'utf8');

async function counts(page, text) {
  return page.evaluate((t) => {
    _renderWordCount(t);
    return [document.getElementById('word-count').textContent, document.getElementById('char-count').textContent];
  }, text);
}

test('word and character counts match Obsidian', async ({ page }) => {
  await page.goto('/tests/word-count-headless.html');
  expect(await counts(page, NOTE)).toEqual(['268 words', '1,841 characters']);
  // Pipes and '#' are not words; a hyphen run is (Obsidian counts the '-' of a
  // bullet); a number keeps its separators; an apostrophe stays in its word.
  expect(await counts(page, '| a | - b --- 1,000.5 don\'t ##')).toEqual(['6 words', '30 characters']);
  // CJK: one word per character, next to space-delimited words.
  expect(await counts(page, '你好世界 hello')).toEqual(['5 words', '10 characters']);
  // An unterminated fence is not frontmatter.
  expect(await counts(page, '---\nnot: frontmatter')).toEqual(['3 words', '20 characters']);
  expect(await counts(page, '')).toEqual(['0 words', '0 characters']);
});
