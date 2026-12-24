# Plugin Permissions

What a community plugin may do in Jasper, who decides, and how the decision is
enforced. For the loader and compatibility results see [PLUGIN.md](./PLUGIN.md);
for the wider trust model see [SECURITY.md](./SECURITY.md).

**Status (2026-12-18).** Sections marked *Planned* describe the approved design,
not code you can use yet.

| Part | State |
|---|---|
| Trusting a plugin through an isolated Rust-owned permissions window | **Built** |
| Connection list, blocking, streaming HTTP, and questions for local addresses | **Built** |
| Pure-JS `stream`, bounded `zlib`, RFC 2104 `crypto.createHmac`, safe `electron` subset | **Built** |
| Running programs (`child_process`), starting with Git (Level 3 / Level 4) | **Built** |
| Scoped outside-vault file picker capability handles (`plugin_fs`) | **Built** |
| Jasper-native plugin API (`require('jasper')` / `app.jasper`), declarative `manifest.jasper.permissions`, and isolated Web Worker runtime | **Built** |
| Claudian and Copilot's local agents (sync file I/O, raw `net`/`tls`) | Open question, step 4 |

## 1. In short

- A plugin runs only after you approve it, on this device, for this vault, for
  that exact version of its code and the permissions its manifest declares.
- Every first approval and every change to code, runtime or declared
  permissions opens an isolated Rust-owned review window
  with an icon-driven breakdown of what was found. A plugin can ask for it but
  cannot click it or change its wording.
- A plugin's `requestUrl` calls are listed in Settings and can be blocked. One
  to your own computer or local network asks first.
- Starting a program (`child_process` or `jasper.exec`) requires a native
  Level 3/4 dialog per program and can be stopped or revoked in Settings.
- **This is informed consent, not a sandbox.** Section 6 says what it cannot
  protect you from.

## 2. Levels

Each level includes the ones above it.

| Level | What the plugin can do | How you allow it | State |
|---|---|---|---|
| **0. Off** | Nothing. Its files are on disk but its code never runs | Default, also for plugins that arrive through a synced vault | Built |
| **1. Trusted** | Run inside Jasper's page: read and change the whole vault, call Jasper's own commands, connect to the internet | "Trust & Enable" in the isolated review window | Built |
| **2. Connect, controlled** | Same as level 1, but the hosts it contacts are listed and can be blocked. Your own computer and local network always ask | Settings, and a native dialog for local addresses | Built |
| **3. Run one program** | Start one named program, such as `git` | Native dialog: Allow Once, Always Allow, or Don't Allow | **Built** |
| **4. Run anything** | Start a shell, an interpreter or an AI agent (`sh`, `node`, `python`, `claude`). **This is full access to your computer** | Same dialog, with a stronger full-access warning | **Built** |

Level 2 narrows level 1; it does not add a right, and it applies to every
trusted plugin.

The line between 3 and 4 is about honesty, not enforcement. Level 3 programs can
often be talked into running others: `git` runs hooks and commands named in
`.git/config`. The dialog has to say so.

Two more permissions are named in the design and refused in its first version:
`listen` (a server on `127.0.0.1`) and `files` (a folder outside the vault).

## 3. How trust works today

### Restricted Mode

New vaults start in Restricted Mode. This also applies to temporary vaults
and older profiles that have no local decision. Reading and editing notes
still work. Jasper blocks community plugins, their code-block handlers,
worker tokens, plugin program launches, plugin network requests, plugin
secrets, community themes and CSS snippets.

In **Settings > Community plugins**, choose **Turn off and reload**. Check
the folder in the native confirmation. This allows previously approved
plugins and CSS to run again. Each new plugin still needs separate approval.
Turning Restricted Mode back on stops plugin processes and reloads the page
without editing the vault's shared list. Disabling an individual plugin
revokes its local approval and saved program and connection grants.

### The path of one approval

```
Settings toggle / Install / Re-trust          (or a plugin calling the command)
   |  api.trustPlugin(vaultId, id, expectedHash)      api/api_settings.js
   v
trust_plugin                                  commands/plugin_trust.rs
   1. is vaultId open in this window with Restricted Mode off?
   2. read main.js, hash it, compare with expectedHash
   3. read manifest.json; its id must equal the folder name
   4. already trusted with this code and these permissions?  -> true, no dialog
   5. scan permissions (plugin_catalog/permissions.rs + compat.rs + manifest.jasper)
   6. ask in the isolated plugin-trust-* window (trust-prompt.html, CSPRNG token)
   7. after the answer: same vault? same main.js? same declared permissions?
   8. pin both in jasper.json (commands/plugin_pin.rs)
   v
true (trusted) or false (you declined)
```

The isolated review window (`plugin-trust-*` loading static `trust-prompt.html`)
uses its own locked-down capability (`capabilities/plugin-trust-prompt.json`),
is restricted by `nav_policy.rs` to `/trust-prompt.html` only, and renders
text exclusively via `textContent` with allowlisted Lucide icons. Shell,
interpreter and AI agent access is written in bold red ("Gives full access to
your computer"), also when an update would keep such a permission; it is decided
by the same rule as the Level 4 dialog. The Level 3/4 dialog itself is a system
alert, which has no colour, so at Level 4 the warning is its first line. Detected
categories include: shell commands/interpreters/AI agents, external programs
(including `jasper.exec` and `manifest.jasper.permissions.exec`),
certificates/TLS overrides, local/private network access, external web domains
and APIs (flagging unencrypted `http://`/`ws://` and raw IP addresses, plus
`manifest.jasper.permissions.net`), desktop internals/Electron, dynamic code
(`eval()`/`vm`), direct filesystem/OS modules and `jasper.fs` picker scopes,
vault secrets (`app.secretStorage`/`jasper.secrets`), other unsupported modules,
`isDesktopOnly`, the `runtime: worker` info card, code changes, changes to the
declared permissions or runtime, and kept connection and program permissions
when anything changed.

The plugin is enabled only if the answer is exactly `true`. Declining a fresh
install removes its files. Declining an update keeps the new files, untrusted,
so the plugin stays off.

Later, at every start, `prepare_trusted_plugin` reads `main.js` and the
manifest once and checks both against the pin. That manifest decides where the
code runs. For the app page the loader (`plugin_loader.js`) gets a one-use
script URL for exactly those bytes, for a worker plugin their text. A changed plugin does not run until you approve it again.

### Why each step is there

| Step | What goes wrong without it |
|---|---|
| Isolated review window | Plugins share the main page and its command channel. Moving the prompt into a dedicated Rust-owned `plugin-trust-*` webview with a per-prompt CSPRNG token stops page script from clicking or rewording it |
| Approval for every plugin, including workers | Static analysis can miss calls constructed at runtime. The scan informs the user and cannot grant trust. |
| Text built in Rust, names flattened to one short line | A plugin could reword the question, or fake extra lines through its own name |
| `expectedHash` required | Trust would apply to whatever is on disk at that moment, not to what was reviewed |
| Declared permissions pinned with the code | `manifest.json` syncs too. With unchanged code it could widen a worker's permissions, or drop `runtime: worker` and run in the app page with full access |
| Re-check after the dialog | A sync client could swap `main.js` or `manifest.json`, or the window could switch vaults, while the dialog is open |
| One dialog at a time | A plugin could stack prompts until someone clicks yes |

### Where it is stored

The device's `jasper.json` records vault IDs in `unrestricted_vaults` only
after native confirmation. It stores plugin approvals in `approved_plugins`,
`trusted_plugin_hashes` and `trusted_plugin_permissions`, keyed by vault ID
and plugin ID. Older `trusted_plugins` entries could have been approved
silently and require a fresh review. The review lists any retained grants.
The general settings command cannot write these fields. The vault's
`.jasper/community-plugins.json` supplies only the enabled list.

## 4. Connections

Settings > Community plugins > Connections lists every address plugins reached
through `requestUrl` since the vault was opened, plus your saved choices.

| Address | What happens |
|---|---|
| On the internet | Allowed and listed. With "Ask before new connections" on (off by default), the first contact asks |
| This computer or the local network | Always asks first |
| Blocked | Refused for **every** plugin, on every port. Beats any permission |

The question is a native dialog with three answers: *Allow for Now* (until the
vault closes), *Always Allow* (saved) and *Don't Allow* (not asked again until
the vault is reopened). An answer covers one plugin, one host and one port.

How it is wired:

```
requestUrl()           each plugin gets its own `obsidian` module, which adds its id
   v
plugin_request_url     commands/plugin_permissions.rs
   v
GateResolver           plugin_net.rs: runs inside the HTTP client's name lookup
   |-- allowed          -> connect, count it
   |-- blocked, refused -> error, count it
   `-- unknown          -> stop, ask, then send the request again
```

- **The check sits in the name lookup**, so it sees every redirect and the
  address really connected to. A public name that points at `192.168.1.1` asks.
- **The 30 s limit does not run while the dialog is open.** The attempt ends
  before the question, and a new one starts after it.
- **A `POST` stopped at a later redirect is not repeated,** since the first
  server already acted on it. The call fails; the answer counts for the next one.
- **Anything that loosens a rule needs a native dialog:** allowing, unblocking,
  turning the switch off. The page may block, and remove permissions.
- Saved choices are in `jasper.json` (`plugin_permissions`). The list itself is
  in memory, at most 500 addresses. Uninstalling a plugin removes its
  permissions and keeps blocks. If its code changes, the trust dialog names the
  addresses it may still reach.
- `198.18.0.0/15` does not count as local: some proxy tools answer every name
  with it.

Not in the list: what Jasper itself contacts, and other ways out of the app
(section 6).

## 5. How program permissions work *(Built)*

1. **Install.** Obsidian's manifest has no permissions field, so Jasper scans
   `main.js` (`plugin_catalog/compat.rs` + `permissions.rs`) and warns on
   `child_process`, `http`, `https`, `electron`, `fs`, `os`, `net`, `tls`,
   `vm`, `@codemirror/collab`, and `jasper.exec`/`jasper.fs`/`jasper.net`.
   Jasper-native plugins may also declare `manifest.jasper.permissions`
   (`net`, `exec`, `fs`) and `"runtime": "worker"`; the isolated permissions
   review window displays them.
2. **First use.** Any program without a saved grant opens a native dialog
   (`commands/plugin_exec.rs`) with the real canonical path, arguments, and
   vault folder: *Allow Once* (single invocation), *Always Allow* (saved in
   `jasper.json`), or *Don't Allow* (3 refusals stop prompts until restart).
3. **Enforcement, in Rust (`plugin_exec.rs`).**
   - Binaries are resolved by Rust and pinned by canonical path. Any binary
     inside the vault is refused, so a synced vault cannot supply it.
   - No implicit shell. `exec()` / `shell: true` and known shells/interpreters
     (`sh`, `bash`, `node`, `python`, `claude`, `opencode`, `grok`, `.cmd`, `.bat`,
     `.ps1`, etc.)
     classify as Level 4 with a full-computer-access warning. So do their
     versioned files (`python3.15`, `node-22`, `claude/versions/2.1.355`),
     whether asked for by name, by path or through a link.
   - A worker plugin's declared `exec` name is matched against the real file's
     name, or the name it has on `PATH` (`python3`) when the plugin asked by
     name. A path the plugin passes counts only by its real file's name, so a
     link called `git` that leads to a shell is refused.
   - Working folder stays strictly inside the vault (`resolve_cwd`).
   - Environment starts empty (`env_clear()`) with an allowlist; `LD_*`,
     `DYLD_*`, `NODE_OPTIONS`, `PYTHON*`, `GIT_SSH_COMMAND`, etc. are dropped.
   - Limits on concurrent processes (8), args (256 / 256 KiB), output (16 MiB),
     stdin chunks (1 MiB), and timeout (default 120 s, max 600 s).
   - Process groups (`setpgid` / `CREATE_NEW_PROCESS_GROUP`) are stopped on
     disable, revoke, vault close, or quit.
4. **Undo.** Settings > Community plugins > **Programs** lists running
   processes (with **Stop**), saved grants (with **Revoke**), and recent runs.
   The page may only stop and revoke; only a native dialog may grant.

Grants sit in `jasper.json` under `plugin_permissions[vault].exec`. When a
plugin's code changes, the trust dialog names kept `connect` and `exec` grants.

## 6. What this cannot promise

- **Jasper cannot prove which plugin is asking.** All plugins share one page,
  and commands pass through page code another plugin can replace. If you allow
  `git` or an address for one plugin, treat it as allowed for every enabled
  plugin. The name in the connection list is likewise what the plugin said, and
  that is why a block applies to all of them.
- **Allowing a program usually means allowing what that program can do,** which
  is whatever you can do.
- **Blocking a host does not stop data leaving.** A trusted plugin has other
  ways out, such as opening a link in your browser.

Real isolation needs each plugin in its own page or process. Obsidian plugins
expect to share the app's page, so almost none would work. The practical rule:
enable few plugins, and grant level 4 only to ones you would install as a
program.

## 7. Node.js and `child_process`

Most plugins that fail in Jasper fail here.

### Why a plugin asks for Node

Obsidian runs on Electron, which ships Node.js, so a desktop plugin can call
`require('child_process')` or `require('fs')` and reach the whole computer
without a prompt. Jasper uses the system web view and a Rust backend. **There is
no Node.js inside**, so each module is either rebuilt, replaced, or refused:

| Module | In Jasper |
|---|---|
| `path`, `events`, `util`, `buffer`, `url`, `querystring`, `string_decoder`, `stream`, small parts of `os` and `process` | Rebuilt in plain JavaScript. No system access |
| `zlib` | Async & streaming via Web `CompressionStream` / `DecompressionStream` with a 32 MiB default (64 MiB hard) output cap. Sync & brotli throw `ERR_NOT_SUPPORTED` |
| `crypto` | Random values, hashes (`md5`/`sha1`/`sha256`/`sha384`/`sha512`), RFC 2104 `createHmac`, and `timingSafeEqual`. Ciphers, signing and keys throw `ERR_NOT_SUPPORTED` |
| `fs`, `fs/promises` | Vault only, async. Outside the vault: `EACCES`. `readFileSync` and `writeFileSync`: `ENOTSUP`. Outside-vault access uses native-picker capability handles (`jasper.fs.pickFile` / `pickDirectory`) |
| `http`, `https` | Client-only streaming via `plugin_request_url_stream` (same `GateResolver`, redirect checks, local/LAN prompts, global blocks). `createServer` throws `ERR_NOT_SUPPORTED` |
| `child_process` | Capability-gated async `spawn` / `execFile` / `exec` via Rust `plugin_exec_spawn` (native Level 3 / Level 4 dialogs, outside-vault pinned binary, env allowlist, process-group kill). Sync forms & `fork` throw `ERR_NOT_SUPPORTED` |
| `electron` | Narrow safe subset: `shell.openExternal` (http/https only via Rust `nav_policy`), `clipboard.readText`/`writeText`, inert `ipcRenderer` (copilot) or throwing (others). `remote`, `webFrame`, `app`, `dialog` absent |
| `jasper` | First-class async API (`net`, argv-only `exec`, `fs` picker handles, `compress`, `shell`, `clipboard`, `secrets`, `vault`) plus optional isolated Web Worker runtime (`manifest.jasper.runtime === "worker"`) |
| `net`, `tls`, `vm`, `original-fs`, native addons | Refused: the plugin fails to load and Settings names the module |

A few plugins need such a module only for one feature. Templater and Copilot get
a **stand-in** (`node_standins.js`) so the rest of the plugin works. It loads,
and every call that would run or connect to something throws.

### Why `child_process` is more than one missing module

| Problem | Consequence |
|---|---|
| **Sync calls.** `spawnSync`, `execSync` and `readFileSync` expect the answer before the next line runs. Jasper's backend answers asynchronously | `spawn` and `execFile` can be offered. The sync forms cannot without freezing the window, unless step 4 finds a way |
| **`exec()` is a shell.** It passes one string to `sh` or `cmd` | It needs level 4, even if the string only says `git status` |
| **Streams.** Plugins write to a running program's input and read its output as it arrives | Needs a two-way channel with limits, not one command that returns text |
| **`PATH`.** On macOS an app started from the Dock does not get your terminal's `PATH` | `git` may be "not found" although it works in a terminal. Rust must also look in the usual folders, as `sync/cloud/git.rs` does |
| **Windows.** `npm` and similar tools are `.cmd` scripts, which need `cmd.exe` | Counts as a shell, level 4 |
| **Children.** A program starts others that outlive it | Stopping it must stop the whole tree |
| **`node` is a program, not a module.** Some plugins start `node` to run a script | Level 4, and Node must be installed on your computer. Jasper will not bundle it |

A permission does not supply a missing module. Granting `run` gives a plugin
`child_process`; it does not give it `http`, `zlib` or sync file access.

### The plugins this is about

| Plugin | Blocked by | Outlook |
|---|---|---|
| **Git** (`obsidian-git` 2.45.0) | `child_process` for `git` | Likely to work in step 3. HTTPS password prompts use a small local server, so they wait for `listen`; SSH and credential helpers do not need it. Its "commit message script" option is a shell, level 4 |
| **Claudian** (`realclaudian` 2.3.61) | `child_process` for `claude`, `codex`, `node` and others; about 90 sync file calls, some in `~/.claude`; `http`, `tls`, `zlib` | Permissions alone will not fix it. Needs the step 4 trial first |
| **Importer** (`obsidian-importer` 3.2.0) | `original-fs` (missing module) | Not a permissions problem. Use Jasper's own importer |
| **Copilot** local agents | `child_process`, `net`, sync file calls | Chat works today; agents depend on step 4 |
| **Templater** shell commands | `child_process` through a shell | Possible after step 3, at level 4 |

## 8. Working on this code

| What | Where |
|---|---|
| Trust command, isolated review window, re-checks | `src-tauri/src/commands/plugin_trust.rs`, tests in `plugin_trust_tests.rs`, `src/trust-prompt.html`, `src/js/ui/trust_prompt.js`, `src/styles/trust_prompt.css` |
| Static permission analyzer | `src-tauri/src/plugin_catalog/permissions.rs`, tests in `permissions_tests.rs` |
| Prompt window isolation | `src-tauri/capabilities/plugin-trust-prompt.json`, `src-tauri/src/nav_policy.rs` |
| Hashing, status, verified read of `main.js`, the HTTP agent and its limits | `src-tauri/src/commands/plugins.rs` |
| Connection rules, list, per-hop check | `src-tauri/src/plugin_net.rs` |
| `plugin_request_url`, connection dialogs, block and revoke commands | `src-tauri/src/commands/plugin_permissions.rs` |
| Connections section in Settings | `src/js/settings_panels/plugin_connections.js` |
| Scan for unsupported modules | `src-tauri/src/plugin_catalog/compat.rs` |
| Stored records | `GlobalConfig` in `src-tauri/src/config/types.rs` |
| `require()` map and stand-ins | `src/js/plugins/plugin_loader.js`, `node_standins.js`, `node_polyfills.js`, `node_crypto.js`, `vault_fs_shim.js` |
| Settings and install flows | `src/js/settings_panels/settings_ui_plugins.js`, `plugin_catalog_ui.js` |

Rules:

1. Only the isolated Rust-owned `plugin-trust-*` review window may grant
   plugin trust. Only native Rust dialogs may turn off Restricted Mode or grant
   connection, program, or outside-vault file-picker permissions.
2. Treat a plugin id sent by the page as a claim. Use it for labels and for
   stopping the right processes, never as proof.
3. Enable a plugin only when `trustPlugin` returns `=== true`.
4. Do not add `child_process`, `http`, `https`, `electron`, `net`, `tls`, `vm`,
   `fs`, `os`, or `@codemirror/collab` to `SUPPORTED` in `compat.rs` so pre-trust
   warnings stay honest even for capability-gated modules. `stream`, `zlib`, and
   `jasper` are in `SUPPORTED`.
5. Every check needs a test that fails when the check is removed.
