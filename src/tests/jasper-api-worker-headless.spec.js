// Tests for first-class `require('jasper')` / `app.jasper` and the isolated
// Web Worker plugin runtime (`manifest.jasper.runtime === 'worker'`).
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
});

test('require("jasper") and app.jasper enforce safe contracts across net, exec, fs handles, and compress', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const calls = [];
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args]);
          if (cmd === 'plugin_fs_pick_file') {
            return { handleId: 'h-ro', name: 'note.txt', kind: 'file', writable: false };
          }
          if (cmd === 'plugin_fs_pick_directory') {
            return { handleId: 'h-dir', name: 'docs', kind: 'dir', writable: true };
          }
          if (cmd === 'plugin_fs_handle_read') {
            return { bytesBase64: btoa('hello file'), text: 'hello file' };
          }
          if (cmd === 'plugin_fs_handle_write') return;
          if (cmd === 'plugin_fs_handle_list') {
            return { entries: [{ name: 'a.md', kind: 'file', size: 1 }], truncated: false };
          }
          if (cmd === 'plugin_fs_handle_revoke') return true;
          if (cmd === 'webviewer_open_external') return true;
          return null;
        },
      },
    };
    const app = new window.__obsidianModule.App();
    window.__pluginApp = app;
    const j = _evalPlugin('module.exports = require("jasper");', 'jasper-probe', '', app);

    let shellRejected = false;
    try { await j.exec.run('git', ['status'], { shell: true }); } catch (e) { shellRejected = e instanceof TypeError; }
    let stringArgsRejected = false;
    try { j.exec.spawn('git', 'status'); } catch (e) { stringArgsRejected = e instanceof TypeError; }

    const fh = await j.fs.pickFile({ title: 'Pick' });
    const text = await fh.readText();
    let roWriteRejected = false;
    try { await fh.writeText('nope'); } catch (_) { roWriteRejected = true; }
    await fh.revoke();

    const dh = await j.fs.pickDirectory({ writable: true });
    const listing = await dh.list();
    await dh.writeText('hi', 'out.txt');

    const gz = await j.compress.gzip('jasper-api-compress');
    const ungz = (await j.compress.gunzip(gz)).toString('utf8');

    let badScheme = false;
    try { await j.shell.openExternal('file:///etc/passwd'); } catch (e) { badScheme = e.code === 'ERR_NOT_SUPPORTED'; }

    return {
      apiVersion: j.apiVersion,
      hasAppJasper: !!app.jasper && app.jasper.apiVersion === '1.0.0',
      shellRejected,
      stringArgsRejected,
      text,
      roWriteRejected,
      listing: listing.entries.map(e => e.name),
      ungz,
      badScheme,
      wroteCmd: calls.some(([c, a]) => c === 'plugin_fs_handle_write' && a.handleId === 'h-dir'),
    };
  });
  expect(r).toEqual({
    apiVersion: '1.0.0',
    hasAppJasper: true,
    shellRejected: true,
    stringArgsRejected: true,
    text: 'hello file',
    roWriteRejected: true,
    listing: ['a.md'],
    ungz: 'jasper-api-compress',
    badScheme: true,
    wroteCmd: true,
  });
});

test('worker-runtime plugin runs isolated without window/document/__TAURI__, attaches host token, and stops on unload', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const calls = [];
    const notices = [];
    window.showToast = (m) => notices.push(m);
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args]);
          if (cmd === 'plugin_mint_worker_token') return 'secret-worker-token-1234';
          if (cmd === 'plugin_request_url') {
            return { status: 200, headers: {}, text: '{"ok":true}' };
          }
          if (cmd === 'plugin_fs_pick_file') {
            return { handleId: 'wh-1', name: 'x.txt', kind: 'file', writable: false };
          }
          if (cmd === 'plugin_fs_handle_revoke') return true;
          if (cmd === 'plugin_revoke_worker_token') return;
          if (cmd === 'plugin_exec_stop_plugin') return;
          return null;
        },
      },
    };
    const app = new window.__obsidianModule.App();
    const manifest = {
      id: 'w-probe',
      name: 'Worker Probe',
      jasper: { apiVersion: '1', runtime: 'worker', permissions: { net: ['api.example.com'], exec: [], fs: ['pick-read'] } },
    };
    const code = `
      const jasper = require('jasper');
      module.exports = class WorkerProbe {
        async onload() {
          const env = {
            hasWindow: typeof window !== 'undefined',
            hasDocument: typeof document !== 'undefined',
            hasTauri: typeof __TAURI__ !== 'undefined',
          };
          const resp = await jasper.net.request({ url: 'https://api.example.com/ping' });
          const fh = await jasper.fs.pickFile();
          await fh.revoke();
          let vaultDenied = false;
          try { await jasper.vault.listFiles(); } catch (_) { vaultDenied = true; }
          await jasper.ui.notice(JSON.stringify({ env, ok: resp.json.ok, vaultDenied }));
        }
      };
    `;
    const host = await window.__jasperLaunchWorkerPlugin('w-probe', code, manifest, app);
    const seenNet = calls.find(([c]) => c === 'plugin_request_url');
    const seenRevoke = calls.find(([c]) => c === 'plugin_fs_handle_revoke');
    host.unload();
    const tokenRevoked = calls.some(([c, a]) => c === 'plugin_revoke_worker_token' && a.pluginId === 'w-probe');
    const execStopped = calls.some(([c, a]) => c === 'plugin_exec_stop_plugin' && a.pluginId === 'w-probe');
    return {
      report: JSON.parse(notices[0]),
      netHasToken: seenNet?.[1]?.workerToken === 'secret-worker-token-1234',
      revokeHasToken: seenRevoke?.[1]?.workerToken === 'secret-worker-token-1234',
      tokenRevoked,
      execStopped,
    };
  });
  expect(r).toEqual({
    report: {
      env: { hasWindow: false, hasDocument: false, hasTauri: false },
      ok: true,
      vaultDenied: true,
    },
    netHasToken: true,
    revokeHasToken: true,
    tokenRevoked: true,
    execStopped: true,
  });
});
