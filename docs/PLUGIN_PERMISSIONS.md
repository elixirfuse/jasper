# Plugin Permissions

What a community plugin may do in Jasper, who decides, and how the decision is
enforced. For the loader and compatibility results see [PLUGIN.md](./PLUGIN.md);
for the wider trust model see [SECURITY.md](./SECURITY.md).

**Status (2026-12-18).** Sections marked *Planned* describe the approved design,
not code you can use yet.

| Part | State |
|---|---|
| Trusting a plugin through a native dialog | **Built** |
| Grants (run, connect), the Settings list, the host log | Planned, step 2 |
| Running programs (`child_process`), starting with Git | Planned, step 3 |
| Claudian and Copilot's local agents | Open question, step 4 |

## 1. In short

- A plugin runs only after you approve it, on this device, for this vault, for
  that exact version of its code.
- The approval is a system dialog. A plugin can ask for it but cannot click it
  or change its wording.
- No plugin can start a program today. The plan is to allow it per program,
  after asking you.
- **This is informed consent, not a sandbox.** Section 5 says what it cannot
  protect you from.

## 2. Levels

Each level includes the ones above it.

| Level | What the plugin can do | How you allow it | State |
|---|---|---|---|
| **0. Off** | Nothing. Its files are on disk but its code never runs | Default, also for plugins that arrive through a synced vault | Built |
| **1. Trusted** | Run inside Jasper's page: read and change the whole vault, call Jasper's own commands, connect to the internet | "Trust Plugin" in the native dialog | Built |
| **2. Connect, controlled** | Same as level 1, but the hosts it contacts are listed and can be blocked. Your own computer and local network always ask | Settings, per host | Planned |
| **3. Run one program** | Start one named program, such as `git` | Native dialog: once, always, or no | Planned |
| **4. Run anything** | Start a shell, an interpreter or an AI agent (`sh`, `node`, `python`, `claude`). **This is full access to your computer** | Same dialog, with a stronger warning | Planned |

Level 2 narrows level 1; it does not add a right. Today a trusted plugin may
contact any `http(s)` address and nothing is recorded.

The line between 3 and 4 is about honesty, not enforcement. Level 3 programs can
often be talked into running others: `git` runs hooks and commands named in
`.git/config`. The dialog has to say so.

Two more permissions are named in the design and refused in its first version:
`listen` (a server on `127.0.0.1`) and `files` (a folder outside the vault).

## 3. How trust works today

### The path of one approval

```
Settings toggle / Install / Re-trust          (or a plugin calling the command)
   |  api.trustPlugin(vaultId, id, expectedHash)      api/api_settings.js
   v
trust_plugin                                  commands/plugin_trust.rs
   1. is vaultId the vault open in this window?
   2. read main.js, hash it, compare with expectedHash
   3. already trusted with this hash?  -> true, no dialog
   4. read manifest.json; its id must equal the folder name
   5. native dialog, text built in Rust
   6. after the answer: same vault? same main.js?
   7. pin the hash in jasper.json
   v
true (trusted) or false (you declined)
```

The plugin is enabled only if the answer is exactly `true`. Declining a fresh
install removes its files. Declining an update keeps the new files, untrusted,
so the plugin stays off.

Later, at every start, `read_trusted_plugin_main` reads `main.js` once, checks
it against the pinned hash, and returns those same bytes to the loader
(`plugin_loader.js`). A changed file does not run until you approve it again.

### Why each step is there

| Step | What goes wrong without it |
|---|---|
| Native dialog | Plugins share the page and its command channel. Any enabled plugin could call `trust_plugin` and approve another one unseen. This was possible until step 1 was built |
| Text built in Rust, names flattened to one short line | A plugin could reword the question, or fake extra lines through its own name |
| `expectedHash` required | Trust would apply to whatever is on disk at that moment, not to what was reviewed |
| Re-check after the dialog | A sync client could swap `main.js`, or the window could switch vaults, while the dialog is open |
| One dialog at a time | A plugin could stack prompts until someone clicks yes |

### Where it is stored

`jasper.json` in the app's config folder, under `trusted_plugins` and
`trusted_plugin_hashes`, keyed by vault id and plugin id. It is **never** stored
in the vault's `.jasper/` folder: that folder syncs, so another device could
approve its own plugin. `.jasper/community-plugins.json` holds only the on/off
list, and being on that list is not enough to run.

## 4. How program and network permissions will work *(Planned)*

1. **Install.** Obsidian's manifest has no permissions field, so Jasper scans
   `main.js` (`plugin_catalog/compat.rs`) and adds a short table of known
   programs. The trust dialog lists what was **found**. A scan can miss a name
   built at run time, so it never claims to be complete.
2. **First use.** Anything not granted opens a native dialog with the real
   program path, the arguments and the folder: *Allow once*, *Always allow*,
   *Don't allow*. Repeated refusals stop the questions until restart.
3. **Enforcement, in Rust.**
   - The program is found by Rust and pinned by absolute path. It must be
     outside the vault, so a synced vault cannot supply it.
   - No implicit shell. `exec()` and `shell: true` count as running `sh` or
     `cmd`, which is level 4.
   - The working folder stays inside the vault. Only an allow-list of
     environment variables is passed on; loader variables such as `NODE_OPTIONS`,
     `LD_PRELOAD` and `DYLD_*` are dropped.
   - Limits on processes, output and arguments.
   - All of a plugin's processes, children included, are stopped when it is
     disabled or revoked, the vault closes, or Jasper quits.
4. **Undo.** Settings lists grants, running programs (with Stop) and recent
   runs. The page may revoke a grant; only a native dialog may add one.

Grants will sit beside the trust records in `jasper.json`. When a plugin's code
changes, its grants are shown again and kept only if you confirm them.

**Connections** are recorded first and blocked on request. Asking about every
new host would interrupt many plugins that work today and teach people to click
Allow without reading.

## 5. What this cannot promise

- **Jasper cannot prove which plugin is asking.** All plugins share one page,
  and commands pass through page code another plugin can replace. If you allow
  `git` for one plugin, treat it as allowed for every enabled plugin.
- **Allowing a program usually means allowing what that program can do,** which
  is whatever you can do.
- **Blocking a host does not stop data leaving.** A trusted plugin has other
  ways out, such as opening a link in your browser.

Real isolation needs each plugin in its own page or process. Obsidian plugins
expect to share the app's page, so almost none would work. The practical rule:
enable few plugins, and grant level 4 only to ones you would install as a
program.

## 6. Node.js and `child_process`

Most plugins that fail in Jasper fail here.

### Why a plugin asks for Node

Obsidian runs on Electron, which ships Node.js, so a desktop plugin can call
`require('child_process')` or `require('fs')` and reach the whole computer
without a prompt. Jasper uses the system web view and a Rust backend. **There is
no Node.js inside**, so each module is either rebuilt, replaced, or refused:

| Module | In Jasper |
|---|---|
| `path`, `events`, `util`, `buffer`, `url`, `querystring`, `string_decoder`, small parts of `os` and `process` | Rebuilt in plain JavaScript. No system access |
| `crypto` | Random values and hashes only. Ciphers, signing and keys throw `ERR_NOT_SUPPORTED` |
| `fs`, `fs/promises` | Vault only, async. Outside the vault: `EACCES`. `readFileSync` and `writeFileSync`: `ENOTSUP` |
| `child_process`, `net`, `http`, `https`, `tls`, `vm`, `electron`, `original-fs`, `zlib`, native addons | Refused: the plugin fails to load and Settings names the module |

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

## 7. Working on this code

| What | Where |
|---|---|
| Trust command, dialog text, re-checks | `src-tauri/src/commands/plugin_trust.rs`, tests in `plugin_trust_tests.rs` |
| Hashing, status, verified read of `main.js`, `plugin_request_url` | `src-tauri/src/commands/plugins.rs` |
| Scan for unsupported modules | `src-tauri/src/plugin_catalog/compat.rs` |
| Stored records | `GlobalConfig` in `src-tauri/src/config/types.rs` |
| `require()` map and stand-ins | `src/js/plugins/plugin_loader.js`, `node_standins.js`, `node_polyfills.js`, `node_crypto.js`, `vault_fs_shim.js` |
| Settings and install flows | `src/js/settings_panels/settings_ui_plugins.js`, `plugin_catalog_ui.js` |

Rules:

1. Only a native dialog worded in Rust may grant anything. No command may write
   a trust record or a grant without one.
2. Treat a plugin id sent by the page as a claim. Use it for labels and for
   stopping the right processes, never as proof.
3. Enable a plugin only when `trustPlugin` returns `=== true`.
4. Do not add `child_process` or the other refused modules to `SUPPORTED` in
   `compat.rs`. Step 3 must change that rule here, in `AGENTS.md`,
   `SECURITY.md` and `PLUGIN.md` together.
5. Every check needs a test that fails when the check is removed.
