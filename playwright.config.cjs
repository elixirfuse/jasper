// Playwright config — serves the static frontend from `src/` on port 8734 and
// runs the headless specs against that base URL. Matches the test strategy in
// AGENTS.md: each spec loads a paired *-headless.html page that stubs
// window.__TAURI__.core.invoke so tests run without the Tauri runtime.
//
// (Created so `npm test` works out of the box; previously the static server
// had to be started manually.)

const { defineConfig } = require('@playwright/test');

module.exports = defineConfig({
  testDir: './src/tests',
  testMatch: '**/*.spec.js',
  timeout: 30_000,
  retries: 0,
  use: {
    baseURL: 'http://127.0.0.1:8734',
    headless: true,
  },
  webServer: {
    command: 'python3 -m http.server 8734 --directory src',
    url: 'http://127.0.0.1:8734/index.html',
    reuseExistingServer: true,
    timeout: 30_000,
  },
});
