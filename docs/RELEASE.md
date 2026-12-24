# Jasper Release Process

This document describes how to cut a release of Jasper, including the self-updater
infrastructure (minisign signing key, `latest.json` manifest, and update endpoint).

---

## Prerequisites

- Rust toolchain (`rustup`)
- Node.js (LTS)
- Tauri CLI (`cargo install tauri-cli`)
- A GitHub repository with write access

---

## 1. Generate a minisign keypair (one-time setup)

Jasper's self-updater uses **minisign** (Ed25519) to sign update packages. The updater
plugin verifies every downloaded artifact against the public key baked into the app,
so a tampered or unsigned package will never install.

```bash
cargo tauri signer generate -w ~/.jasper-updater-key
```

This produces two files:

| File | Purpose | Security |
|---|---|---|
| `~/.jasper-updater-key` | Private key (Ed25519 seed) | **SECRET — never commit, never share.** Store in CI as `TAURI_SIGNING_PRIVATE_KEY`. |
| `~/.jasper-updater-key.pub` | Public key (single-line base64 string) | **Public — goes in `tauri.conf.json`.** |

### Store the private key as a CI secret

In your GitHub repository: **Settings → Secrets and variables → Actions → New repository secret**

- **Name:** `TAURI_SIGNING_PRIVATE_KEY`
- **Value:** The contents of `~/.jasper-updater-key` (the private key file, not the `.pub` file)
- **Also set:** `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (if you set a password during generation)

> ⚠️ **Without the CI secret, the updater artifacts won't be signed.** The release workflow
> uses `tauri-action` which reads `TAURI_SIGNING_PRIVATE_KEY` from the environment
> and signs the `.msi`/`.dmg`/`.AppImage`/`.deb`/`.rpm` artifacts automatically.

---

## 2. The public key in `tauri.conf.json`

`plugins.updater.pubkey` holds the contents of `~/.jasper-updater-key.pub` (key ID
`1D8A4BDDB7EA66EE`, set 2026-12-24). It must belong to the private key in the CI secret.

Never replace it once a release is published: installed copies trust only the key they
were built with, so they would refuse every update signed with another one. For the same
reason, keep a backup of the private key and its password.

### Why GitHub Releases works for hosting `latest.json`

GitHub Release assets are served over HTTPS from `https://github.com/<owner>/<repo>/releases/latest/download/<filename>`.
This is a free, CDN-backed HTTPS endpoint, no separate server needed. The release workflow makes
`latest.json` and uploads it next to the installers (section 4).

---

## 3. `createUpdaterArtifacts` is `true`

This tells `cargo tauri build` to make the update packages and their `.sig` files (section 6).
Without it there is nothing for the updater to verify.

It also makes a local build fail when `TAURI_SIGNING_PRIVATE_KEY` is not set. Build with
`cargo tauri build --no-sign`, which skips the signatures.

---

## 4. The `latest.json` manifest

The updater plugin fetches `latest.json` from the configured endpoint to find out about
updates. **Do not write or upload it by hand.** `tauri-action` makes it from the signed
packages (`uploadUpdaterJson`, on by default) and attaches it to the draft release. Each
platform's job adds its own entry.

The `latest.json` in the repo root is not used by the workflow, and its signatures are
empty. Uploading it would replace the signed one, and every update would then fail
verification.

If no `.sig` files were made, `tauri-action` only logs a warning and uploads no
`latest.json`. Check the draft before publishing it (section 5).

---

## 5. Release workflow step-by-step

### Before tagging

1. **Update the version** in these files:
   - `src-tauri/tauri.conf.json` → `version`
   - `src-tauri/Cargo.toml` → `version`
   - `package.json` → `version`

2. **Commit** the version bumps, with `Cargo.lock` (it holds the version too).

### Tag and push

```bash
git tag v0.2.0
git push origin v0.2.0
```

Pushing a `v*.*.*` tag triggers `.github/workflows/release.yml`, which:
- Fails before building if the tag and the three version fields disagree, or if
  updater signing is not set up (placeholder `pubkey`, `createUpdaterArtifacts`
  not `true`, or no `TAURI_SIGNING_PRIVATE_KEY` secret)
- Runs the full CI suite (`ci.yml`) on the tagged commit; installers are built
  only if it passes
- Fails if `Cargo.lock` is out of date with the manifests (it is committed, and
  builds use exactly those versions)
- Builds the app for macOS (aarch64 + x86_64), Linux (x86_64), and Windows (x86_64)
- Signs each artifact with the private key from `TAURI_SIGNING_PRIVATE_KEY`
- Creates a **draft** GitHub Release with all artifacts and the signed `latest.json` attached

To test the installer builds without releasing anything, run the Release
workflow manually (Actions -> Release -> Run workflow). A manual run builds every
platform, attaches the installers to the run as artifacts (kept 7 days), and
creates no release or tag.

### Publish the release

1. Go to the GitHub Releases page
2. Find the draft release for the new tag
3. Check the `latest.json` that is already attached (replace the tag):

   ```bash
   gh release download v0.2.0 -R elixirfuse/jasper -p latest.json -O - | jq '{version, platforms: (.platforms | map_values(.signature != ""))}'
   ```

   `version` must be the new one, and `darwin-aarch64`, `darwin-x86_64`, `linux-x86_64` and
   `windows-x86_64` must all be there and `true`. If not, do not publish: fix the build.
4. Review the release notes
5. Click **Publish release**

Once published, the `latest.json` is available at:
```
https://github.com/<owner>/<repo>/releases/latest/download/latest.json
```

Existing installs that run `check_for_update` will fetch this URL, see the new version,
download the appropriate platform artifact, verify its minisign signature against
the baked-in pubkey, and install it on the next restart.

---

## 6. Platform-specific asset naming

With `createUpdaterArtifacts: true` the installers themselves are the update packages on
Linux and Windows. Only macOS gets an extra archive. Names can vary slightly by Tauri version:

| Platform | Update package (each with a `.sig`) | `latest.json` key |
|---|---|---|
| macOS Apple Silicon | `jasper_aarch64.app.tar.gz` | `darwin-aarch64` |
| macOS Intel | `jasper_x64.app.tar.gz` | `darwin-x86_64` |
| Linux | `jasper_<ver>_amd64.AppImage` | `linux-x86_64` |
| Windows | `jasper_<ver>_x64_en-US.msi` | `windows-x86_64` |

`latest.json` can also hold keys per installer type, such as `windows-x86_64-nsis`.

---

## 7. Verifying the updater works

After publishing a release:

1. Install an older version of Jasper
2. Go to Settings → General → Check for updates (or the equivalent UI)
3. The app should detect the newer version, download it, verify the signature,
   and prompt to restart

You can also test the endpoint manually:

```bash
curl https://github.com/<owner>/<repo>/releases/latest/download/latest.json
```

---

## 8. Security checklist before first release

- [ ] Private key (`~/.jasper-updater-key`) stored as `TAURI_SIGNING_PRIVATE_KEY` CI secret
- [ ] Private key NEVER committed to the repo (check with `git log --all --full-history -- ~/.jasper-updater-key`)
- [ ] `tauri.conf.json` `pubkey` is the real public key (not the placeholder)
- [ ] `tauri.conf.json` `createUpdaterArtifacts` is `true`
- [ ] `tauri.conf.json` `endpoints` points to the real `latest.json` URL
- [ ] The draft's own `latest.json` has the new version and a signature for all four platforms (section 5)
- [ ] Draft release published
- [ ] Endpoint is reachable: `curl -I https://github.com/<owner>/<repo>/releases/latest/download/latest.json` returns 200

---

## 9. Installer code signing (optional, add later)

`.github/workflows/release.yml` builds on every `v*.*.*` tag push and checks
that the tag matches `tauri.conf.json`, `Cargo.toml` and `package.json`. Every
signing path is secret-driven: with no secrets you get working unsigned
installers, and adding the secrets below switches signing on with no workflow
edit. The run log prints a notice per platform saying which mode it used.

Add secrets under **Settings -> Secrets and variables -> Actions**.

### Unsigned defaults (today)

| Platform | Output | What users see |
|---|---|---|
| macOS | `.dmg` / `.app`, **ad-hoc signed** (`APPLE_SIGNING_IDENTITY=-`) | "unidentified developer" prompt; right-click -> Open, or System Settings -> Privacy & Security -> Open Anyway. Ad-hoc avoids the unrecoverable "app is damaged" error on Apple Silicon. |
| Windows | `.msi` + NSIS `.exe`, unsigned | SmartScreen "Windows protected your PC" -> More info -> Run anyway |
| Linux | `.deb`, `.rpm`, `.AppImage`, unsigned | Nothing; Linux has no OS-level gate |

Note: `.dmg` is macOS-only. Linux ships `.AppImage` (portable), `.deb`, and `.rpm`.

### macOS: Developer ID signing + notarization

Needs a paid Apple Developer Program membership.

1. Create a **Developer ID Application** certificate, export it from Keychain
   Access as `.p12` with a password, then base64 it:
   `openssl base64 -A -in cert.p12 -out cert-base64.txt`
2. For notarization, prefer an App Store Connect API key (Users and Access ->
   Integrations -> Keys, role "Developer"). Download the `.p8` once.

| Secret | Value | Required |
|---|---|---|
| `APPLE_CERTIFICATE` | contents of `cert-base64.txt` | yes (turns signing on) |
| `APPLE_CERTIFICATE_PASSWORD` | `.p12` export password | yes |
| `APPLE_SIGNING_IDENTITY` | e.g. `Developer ID Application: Name (TEAMID)` | no, inferred from the cert |
| `APPLE_API_KEY` | API key ID | notarization, option A |
| `APPLE_API_ISSUER` | issuer UUID | notarization, option A |
| `APPLE_API_PRIVATE_KEY` | full text of the `.p8` file | notarization, option A |
| `APPLE_ID` / `APPLE_PASSWORD` / `APPLE_TEAM_ID` | Apple ID, app-specific password, team ID | notarization, option B |

If a certificate is set but no notarization secrets are, the build is signed
but not notarized and the log warns. Gatekeeper still blocks that on first launch,
so set up notarization too.

### Windows: Authenticode

Option A, `.pfx` file (works only if your CA issues an exportable key):

| Secret / variable | Value |
|---|---|
| `WINDOWS_CERTIFICATE` (secret) | base64 of the `.pfx` (`[Convert]::ToBase64String([IO.File]::ReadAllBytes("cert.pfx"))`) |
| `WINDOWS_CERTIFICATE_PASSWORD` (secret) | `.pfx` password |
| `WINDOWS_TIMESTAMP_URL` (repo **variable**, optional) | defaults to `http://timestamp.digicert.com` |

The workflow imports the cert and writes an uncommitted
`src-tauri/tauri.windows.conf.json` with the thumbprint, which Tauri merges on
Windows builds only.

Option B, cloud/HSM signing: since mid-2023, CAs issue new OV/EV code-signing keys
only on hardware tokens or cloud HSMs, so a `.pfx` is often not available. For
Azure Artifact Signing (formerly Trusted Signing), replace the
"Configure optional Windows code signing" step with one that sets
`bundle.windows.signCommand` (see the Tauri Windows signing guide) and provides
the Azure credentials as secrets.

### Linux: AppImage GPG signature

| Secret | Value |
|---|---|
| `LINUX_GPG_PRIVATE_KEY` | `gpg --armor --export-secret-keys <KEYID>` output |
| `LINUX_GPG_PASSPHRASE` | key passphrase |
| `LINUX_GPG_KEY_ID` | optional, specific key ID |

AppImage does not verify this signature automatically. It only helps users who
check it manually against a key you publish. `.deb`/`.rpm` signing applies only
if you host an apt/yum repository, which this setup does not do.

### Updater signing

`TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (sections 1-3)
are exported the same way. They are used only once `createUpdaterArtifacts` is
`true`. Turning that on without the secret fails the build on purpose.
