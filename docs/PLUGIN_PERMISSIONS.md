# Plugin Permissions

What a community plugin may do in Jasper, who decides, and how the decision is
enforced. For the loader and compatibility results see [PLUGIN.md](./PLUGIN.md);
for the wider trust model see [SECURITY.md](./SECURITY.md).

**Status (2026-12-18).** Sections marked *Planned* describe the approved design,
not code you can use yet.

| Part | State |
|---|---|
| Trusting a plugin through an isolated Rust-owned permissions window | **Built** |
| Connection list, blocking, and questions for local addresses | **Built** |
| Running programs (`child_process`), starting with Git | Planned, step 3 |
| Claudian and Copilot's local agents | Open question, step 4 |

## 1. In short

- A plugin runs only after you approve it, on this device, for this vault, for
  that exact version of its code.
- Clean Obsidian-only plugins trust quietly on first enable. Plugins with
  unusual, elevated, or potentially unsafe permissions (and trusted plugins
  whose `main.js` changed) open an isolated Rust-owned review window with an
  icon-driven breakdown of what was found. A plugin can ask for it but cannot
  click it or change its wording.
- A plugin's `requestUrl` calls are listed in Settings and can be blocked. One
  to your own computer or local network asks first.
- No plugin can start a program today. The plan is to allow it per program,
  after asking you.
- **This is informed consent, not a sandbox.** Section 6 says what it cannot
  protect you from.

## 2. Levels

Each level includes the ones above it.

| Level | What the plugin can do | How you allow it | State |
|---|---|---|---|
| **0. Off** | Nothing. Its files are on disk but its code never runs | Default, also for plugins that arrive through a synced vault | Built |
| **1. Trusted** | Run inside Jasper's page: read and change the whole vault, call Jasper's own commands, connect to the internet | Trusted directly if clean; "Trust & Enable" in the isolated review window if elevated or changed | Built |
| **2. Connect, controlled** | Same as level 1, but the hosts it contacts are listed and can be blocked. Your own computer and local network always ask | Settings, and a native dialog for local addresses | Built |
| **3. Run one program** | Start one named program, such as `git` | Native dialog: once, always, or no | Planned |
| **4. Run anything** | Start a shell, an interpreter or an AI agent (`sh`, `node`, `python`, `claude`). **This is full access to your computer** | Same dialog, with a stronger warning | Planned |

Level 2 narrows level 1; it does not add a right, and it applies to every
trusted plugin.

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
   5. scan permissions (plugin_catalog/permissions.rs + compat.rs)
   6. clean & first trust -> pin directly; elevated or code changed -> open
      isolated plugin-trust-* window (trust-prompt.html, CSPRNG token)
   7. after the answer: same vault? same main.js?
   8. pin the hash in jasper.json
   v
true (trusted) or false (you declined)
```

The isolated review window (`plugin-trust-*` loading static `trust-prompt.html`)
uses its own locked-down capability (`capabilities/plugin-trust-prompt.json`),
is restricted by `nav_policy.rs` to `/trust-prompt.html` only, and renders
text exclusively via `textContent` with allowlisted Lucide icons. Detected
categories include: shell commands/interpreters/AI agents, external programs,
certificates/TLS overrides, local/private network access, external web domains
and APIs (flagging unencrypted `http://`/`ws://` and raw IP addresses), desktop
internals/Electron, dynamic code (`eval()`/`vm`), direct filesystem/OS modules,
vault secrets, other unsupported modules, `isDesktopOnly`, code changes, and kept
connection permissions when code changes.

The plugin is enabled only if the answer is exactly `true`. Declining a fresh
install removes its files. Declining an update keeps the new files, untrusted,
so the plugin stays off.

Later, at every start, `read_trusted_plugin_main` reads `main.js` once, checks
it against the pinned hash, and returns those same bytes to the loader
(`plugin_loader.js`). A changed file does not run until you approve it again.

### Why each step is there

| Step | What goes wrong without it |
|---|---|
| Isolated review window | Plugins share the main page and its command channel. Moving the prompt into a dedicated Rust-owned `plugin-trust-*` webview with a per-prompt CSPRNG token stops page script from clicking or rewording it |
| Elevated-only gating (tradeoff) | Clean Obsidian-only plugins trust quietly to reduce prompt fatigue. Because static analysis cannot catch runtime-built calls, an already-enabled plugin could still silently trust another clean-looking plugin via IPC — see Section 6 |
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

## 5. How program permissions will work *(Planned)*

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

Grants will sit beside the connection choices in `jasper.json`. When a plugin's
code changes, its grants are shown again and kept only if you confirm them.

## 6. What this cannot promise

- **Clean-plugin auto-trust is a static heuristic.** Clean Obsidian-only
  plugins bypass the review popup on first enable. A plugin that hides
  privileged calls behind dynamic strings or runtime code generation may avoid
  static detection, and an enabled plugin could call `trust_plugin` on another
  clean-looking plugin without showing a dialog.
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

## 8. Working on this code

| What | Where |
|---|---|
| Trust command, isolated window lifecycle, token auth, re-checks | `src-tauri/src/commands/plugin_trust.rs`, tests in `plugin_trust_tests.rs` |
| Isolated trust review window UI & styles | `src/trust-prompt.html`, `src/styles/trust_prompt.css`, `src/js/ui/trust_prompt.js`, `src-tauri/capabilities/plugin-trust-prompt.json` |
| Static permission analyzer | `src-tauri/src/plugin_catalog/permissions.rs`, tests in `permissions_tests.rs` |
| Hashing, status, verified read of `main.js`, the HTTP agent and its limits | `src-tauri/src/commands/plugins.rs` |
| Connection rules, list, per-hop check | `src-tauri/src/plugin_net.rs` |
| `plugin_request_url`, connection dialogs, block and revoke commands | `src-tauri/src/commands/plugin_permissions.rs` |
| Connections section in Settings | `src/js/settings_panels/plugin_connections.js` |
| Scan for unsupported modules | `src-tauri/src/plugin_catalog/compat.rs` |
| Stored records | `GlobalConfig` in `src-tauri/src/config/types.rs` |
| `require()` map and stand-ins | `src/js/plugins/plugin_loader.js`, `node_standins.js`, `node_polyfills.js`, `node_crypto.js`, `vault_fs_shim.js` |
| Settings and install flows | `src/js/settings_panels/settings_ui_plugins.js`, `plugin_catalog_ui.js` |

Rules:

1. Only an isolated Rust-owned review window (`plugin-trust-*`) or native
   dialog worded in Rust may grant elevated permissions, trust changed code, or
   loosen connection rules. No command may write a grant without one.
2. Treat a plugin id sent by the page as a claim. Use it for labels and for
   stopping the right processes, never as proof.
3. Enable a plugin only when `trustPlugin` returns `=== true`.
4. Do not add `child_process` or the other refused modules to `SUPPORTED` in
   `compat.rs`. Step 3 must change that rule here, in `AGENTS.md`,
   `SECURITY.md` and `PLUGIN.md` together.
5. Every check needs a test that fails when the check is removed.
