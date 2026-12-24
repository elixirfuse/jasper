//! Static permission analyzer for the plugin trust review dialog.
//!
//! Obsidian manifests have no permissions field, so before trusting a plugin
//! Jasper scans `main.js`, `manifest.json`, and the [`Compat`] report to build
//! a plain-English, icon-categorized breakdown of unusual, elevated, or
//! potentially unsafe capabilities.
//!
//! All scanning is bounded and linear (no backtracking regexes) over at most
//! [`MAX_SCAN_BYTES`]. It is an informed-consent heuristic, never a sandbox:
//! values constructed dynamically at runtime may not appear here.

use std::collections::BTreeSet;
use std::path::Path;

use jasper_core::security::single_line_display;
use serde::Serialize;

use super::compat::Compat;
use crate::plugin_exec::{classify_program, ExecLevel};
use crate::plugins::PluginManifest;

const MAX_SCAN_BYTES: usize = 10 * 1024 * 1024;
const MAX_DETAIL_ITEMS: usize = 12;
const MAX_DETAIL_LEN: usize = 96;
const MAX_URL_LEN: usize = 256;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PermissionItem {
    pub id: String,
    pub icon: String,
    pub severity: RiskLevel,
    pub title: String,
    pub summary: String,
    pub details: Vec<String>,
    pub more_count: usize,
    pub note: Option<String>,
    /// Gives a shell or interpreter: the window shows it in bold red.
    pub full_access: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PermissionReport {
    pub risk_level: RiskLevel,
    pub items: Vec<PermissionItem>,
    pub requires_prompt: bool,
}

/// AI agents the run-time gate has no entry for.
const EXTRA_AGENT_NAMES: &[&str] = &["opencode", "grok"];

/// A shell, interpreter or AI agent. Asks the gate that decides this when the
/// program is started, so this window never calls one an ordinary program.
pub fn is_shell_or_agent(program: &str) -> bool {
    classify_program(Path::new(program), false) == ExecLevel::ShellOrInterpreter
        || EXTRA_AGENT_NAMES.contains(&program_basename(program).as_str())
}

const IGNORED_HOSTS: &[&str] = &[
    "w3.org",
    "www.w3.org",
    "purl.org",
    "schema.org",
    "schemas.openxmlformats.org",
    "schemas.microsoft.com",
    "json-schema.org",
    "creativecommons.org",
    "opensource.org",
    "spdx.org",
    "apache.org",
    "www.apache.org",
    "gnu.org",
    "www.gnu.org",
    "mozilla.org",
    "developer.mozilla.org",
    "ecma-international.org",
    "example.com",
    "example.org",
    "example.net",
    "obsidian.md",
    "docs.obsidian.md",
    "forum.obsidian.md",
    "help.obsidian.md",
    "publish.obsidian.md",
    "codemirror.net",
    "lucide.dev",
    "typescriptlang.org",
    "reactjs.org",
    "svelte.dev",
    "vuejs.org",
    "momentjs.com",
    "lodash.com",
    "npmjs.com",
    "www.npmjs.com",
    "npmjs.org",
    "registry.npmjs.org",
    "yarnpkg.com",
    "esbuild.github.io",
    "webpack.js.org",
    "rollupjs.org",
    "vitejs.dev",
    "buymeacoffee.com",
    "www.buymeacoffee.com",
    "ko-fi.com",
    "patreon.com",
    "www.patreon.com",
    "opencollective.com",
    "paypal.me",
    "liberapay.com",
];

const GATED_PROGRAM_NOTE: &str =
    "Jasper asks before running each program and lets you stop or revoke it in Settings.";

/// Sanitize a single detail string (single line, no BiDi/control chars, capped).
pub fn sanitize_detail(text: &str) -> String {
    let line = single_line_display(text);
    if line.chars().count() <= MAX_DETAIL_LEN {
        return line;
    }
    let cut: String = line.chars().take(MAX_DETAIL_LEN).collect();
    format!("{cut}…")
}

fn cap_details(raw: BTreeSet<String>) -> (Vec<String>, usize) {
    let mut cleaned = BTreeSet::new();
    for item in raw {
        let s = sanitize_detail(&item);
        if !s.is_empty() {
            cleaned.insert(s);
        }
    }
    let total = cleaned.len();
    let details: Vec<String> = cleaned.into_iter().take(MAX_DETAIL_ITEMS).collect();
    let more_count = total.saturating_sub(details.len());
    (details, more_count)
}

fn make_item(
    id: &str,
    icon: &str,
    severity: RiskLevel,
    title: &str,
    summary: &str,
    raw_details: BTreeSet<String>,
    note: Option<String>,
) -> PermissionItem {
    let (details, more_count) = cap_details(raw_details);
    PermissionItem {
        id: id.to_owned(),
        icon: icon.to_owned(),
        severity,
        title: title.to_owned(),
        summary: summary.to_owned(),
        details,
        more_count,
        note,
        full_access: id == "shell",
    }
}

pub fn analyze(manifest: &PluginManifest, main_js: &[u8], compat: &Compat) -> PermissionReport {
    let src = &main_js[..main_js.len().min(MAX_SCAN_BYTES)];
    let mut items = Vec::new();
    let mut covered_modules: BTreeSet<&str> = BTreeSet::new();

    let has_child_process = has_mod(compat, "child_process");
    let (shell_targets, program_targets, has_shell_call) =
        scan_programs(manifest, src, has_child_process);

    let has_shell = !shell_targets.is_empty() || has_shell_call;
    if has_shell {
        covered_modules.insert("child_process");
        covered_modules.insert("node:child_process");
        items.push(make_item(
            "shell",
            "terminal",
            RiskLevel::High,
            "Run shell commands or interpreters",
            "Can run commands through a system shell, interpreter, or local AI tool with full \
             access to your computer (beyond this vault). Other enabled plugins could use this too.",
            shell_targets,
            Some(GATED_PROGRAM_NOTE.to_owned()),
        ));
    }

    if !program_targets.is_empty() || (has_child_process && !has_shell) {
        covered_modules.insert("child_process");
        covered_modules.insert("node:child_process");
        let details = if program_targets.is_empty() {
            BTreeSet::from(["child_process (programs decided at runtime)".to_owned()])
        } else {
            program_targets
        };
        items.push(make_item(
            "programs",
            "terminal",
            RiskLevel::High,
            "Run external programs",
            "Wants to launch programs on your computer. Programs run with your user permissions — \
             tools like git can also run scripts configured in a repository.",
            details,
            Some(GATED_PROGRAM_NOTE.to_owned()),
        ));
    }

    // Certificates & TLS
    let (cert_details, cert_bypass, has_tls_mod) = scan_certificates(src, compat);
    if has_tls_mod {
        covered_modules.insert("tls");
        covered_modules.insert("node:tls");
    }
    if !cert_details.is_empty() {
        let (icon, severity, title, summary) = if cert_bypass {
            (
                "shield-alert",
                RiskLevel::High,
                "Bypass HTTPS certificate checks",
                "Contains code that disables TLS certificate verification or embeds a private key. \
                 This weakens encryption and can expose traffic to interception.",
            )
        } else {
            (
                "globe-lock",
                RiskLevel::Medium,
                "Custom certificates or TLS",
                "Uses low-level TLS settings or embedded certificates to customize encrypted \
                 connections.",
            )
        };
        items.push(make_item(
            "certificates",
            icon,
            severity,
            title,
            summary,
            cert_details,
            None,
        ));
    }

    // Network: local / private hosts + external web domains
    let net_apis = scan_network_apis(src, compat);
    if has_mod(compat, "http") || has_mod(compat, "https") {
        for m in ["http", "node:http", "https", "node:https"] {
            covered_modules.insert(m);
        }
    }
    let ignore_urls = manifest_metadata_urls(manifest);
    let (mut local_hosts, mut remote_https, remote_insecure, mut has_public_ip) =
        scan_urls(src, &ignore_urls);

    let mut has_declared_net = false;
    if let Some(jasper) = &manifest.jasper {
        for raw in &jasper.permissions.net {
            let clean = sanitize_detail(raw);
            if clean.is_empty() {
                continue;
            }
            has_declared_net = true;
            let lc = clean.to_ascii_lowercase();
            let without_scheme = ["https://", "http://", "wss://", "ws://"]
                .iter()
                .find_map(|s| lc.strip_prefix(s))
                .unwrap_or(&lc);
            let host_port = without_scheme.split('/').next().unwrap_or(without_scheme);
            let host = strip_port(host_port);
            if is_local_or_private_host(host) {
                local_hosts.insert(clean);
            } else {
                if is_ipv4(host) {
                    has_public_ip = true;
                }
                remote_https.insert(clean);
            }
        }
    }

    let has_net_mod = has_mod(compat, "net") || has_mod(compat, "dgram");
    if has_net_mod {
        for m in ["net", "node:net", "dgram", "node:dgram"] {
            covered_modules.insert(m);
        }
    }
    let has_create_server = contains(src, b"createServer(");
    if !local_hosts.is_empty() || has_net_mod || has_create_server {
        let mut details = local_hosts;
        if has_mod(compat, "net") {
            details.insert("net (raw sockets)".to_owned());
        }
        if has_mod(compat, "dgram") {
            details.insert("dgram (UDP sockets)".to_owned());
        }
        if has_create_server {
            details.insert("createServer (local server)".to_owned());
        }
        items.push(make_item(
            "local_network",
            "server",
            RiskLevel::High,
            "Access your computer or local network",
            "May connect to services running on this device or your local network, which often \
             trust local connections without a password. Jasper will ask before connecting.",
            details,
            None,
        ));
    }

    let has_any_net_api = !net_apis.is_empty() || has_declared_net;
    let has_remote_urls = !remote_https.is_empty() || !remote_insecure.is_empty();
    if has_any_net_api && (has_remote_urls || items.iter().all(|i| i.id != "local_network")) {
        let mut details = remote_https;
        for h in &remote_insecure {
            details.insert(h.clone());
        }
        let (severity, summary, note) = if !remote_insecure.is_empty() || has_public_ip {
            let note = (!remote_insecure.is_empty()).then(|| {
                "Includes unencrypted http:// or ws:// endpoints — traffic is sent in plain text."
                    .to_owned()
            });
            (
                RiskLevel::High,
                "May connect to external web services, including unencrypted or raw IP addresses.",
                note,
            )
        } else if !has_remote_urls {
            for api in &net_apis {
                details.insert(api.clone());
            }
            (
                RiskLevel::Medium,
                "Makes web requests to destinations chosen at runtime (no fixed domains could be \
                 listed ahead of time).",
                None,
            )
        } else {
            (
                RiskLevel::Medium,
                "May send or receive data over the internet with the domains listed below. You can \
                 review or block hosts later in Settings.",
                None,
            )
        };
        items.push(make_item(
            "external_domains",
            "globe",
            severity,
            "Connect to external websites & APIs",
            summary,
            details,
            note,
        ));
    }

    // Desktop internals / Electron / native addons
    let mut sys_details = BTreeSet::new();
    for m in &compat.unsupported_modules {
        let bare = strip_node(m);
        if matches!(bare, "electron" | "original-fs" | "window.require") || bare.ends_with(".node")
        {
            sys_details.insert(m.clone());
            covered_modules.insert(m.as_str());
        }
    }
    if !sys_details.is_empty() {
        items.push(make_item(
            "system_apis",
            "cpu",
            RiskLevel::High,
            "Access desktop internals",
            "Asks for Electron, raw Node internals, or native system addons that go beyond normal \
             Obsidian plugins.",
            sys_details,
            Some("Restricted or unavailable in Jasper — some features may not work.".to_owned()),
        ));
    }

    // Dynamic code execution
    let mut dyn_details = BTreeSet::new();
    if has_mod(compat, "vm") {
        dyn_details.insert("vm module".to_owned());
        covered_modules.insert("vm");
        covered_modules.insert("node:vm");
    }
    if contains_bounded_call(src, b"eval(") {
        dyn_details.insert("eval()".to_owned());
    }
    if !dyn_details.is_empty() {
        items.push(make_item(
            "dynamic_code",
            "code-2",
            RiskLevel::High,
            "Run dynamically generated code",
            "Uses eval() or Node's vm module to execute code built at runtime, which makes its \
             behavior harder to inspect ahead of time.",
            dyn_details,
            None,
        ));
    }

    // Direct filesystem / OS modules & Jasper picker scopes
    let mut fs_details = BTreeSet::new();
    let mut has_picker_fs = false;
    for m in &compat.unsupported_modules {
        if matches!(strip_node(m), "fs" | "fs/promises" | "os") {
            fs_details.insert(m.clone());
            covered_modules.insert(m.as_str());
        }
    }
    if let Some(jasper) = &manifest.jasper {
        for raw in &jasper.permissions.fs {
            let clean = sanitize_detail(raw);
            if clean.is_empty() {
                continue;
            }
            if clean.eq_ignore_ascii_case("pick-read") || clean.eq_ignore_ascii_case("pick-write") {
                has_picker_fs = true;
            }
            fs_details.insert(clean);
        }
    }
    if contains(src, b".pickFile(") || contains(src, b".pickDirectory(") {
        has_picker_fs = true;
        fs_details.insert("jasper.fs picker".to_owned());
    }
    if !fs_details.is_empty() {
        let summary = if has_picker_fs {
            "Requests filesystem access. Direct Node fs stays inside this vault; outside-vault \
             files or folders require your approval in a native picker dialog."
        } else {
            "Requests Node filesystem or OS modules. Jasper keeps file access inside this vault \
             and blocks paths outside it."
        };
        items.push(make_item(
            "filesystem",
            "folder-open",
            RiskLevel::Medium,
            "Direct file or OS access",
            summary,
            fs_details,
            None,
        ));
    }

    // Vault secrets
    let mut secret_details = BTreeSet::new();
    if contains(src, b".secretStorage") {
        secret_details.insert("app.secretStorage".to_owned());
    }
    if contains(src, b"safeStorage") {
        secret_details.insert("safeStorage".to_owned());
    }
    if contains(src, b"keytar") {
        secret_details.insert("keytar".to_owned());
    }
    if contains(src, b"jasper.secrets") {
        secret_details.insert("jasper.secrets".to_owned());
    }
    if !secret_details.is_empty() {
        items.push(make_item(
            "secrets",
            "key-round",
            RiskLevel::Medium,
            "Store or read vault secrets",
            "Uses secret storage for passwords, tokens, or API keys saved for this vault.",
            secret_details,
            None,
        ));
    }

    // Remaining unsupported modules
    let mut other_mods = BTreeSet::new();
    for m in &compat.unsupported_modules {
        if !covered_modules.contains(m.as_str()) {
            other_mods.insert(m.clone());
        }
    }
    if !other_mods.is_empty() {
        items.push(make_item(
            "unsupported_modules",
            "package",
            RiskLevel::Medium,
            "Request unsupported Node modules",
            "Asks for extra modules that Jasper does not provide. Features relying on them may \
             fail to load or stop working.",
            other_mods,
            None,
        ));
    }

    let has_platform_card = items.iter().any(|i| {
        matches!(
            i.id.as_str(),
            "shell" | "programs" | "system_apis" | "filesystem" | "unsupported_modules"
        )
    });
    if manifest.is_desktop_only && !has_platform_card {
        items.push(make_item(
            "desktop_only",
            "monitor",
            RiskLevel::Medium,
            "Marked as desktop-only",
            "The author notes this plugin expects desktop-specific features that may not fully \
             match Jasper's environment.",
            BTreeSet::from(["isDesktopOnly: true".to_owned()]),
            None,
        ));
    }

    if manifest
        .jasper
        .as_ref()
        .is_some_and(|j| j.runtime == "worker")
    {
        items.push(make_item(
            "jasper_worker",
            "shield",
            RiskLevel::Low,
            "Runs in an isolated worker",
            "Declares Jasper's isolated Web Worker runtime without direct access to the main app \
             page. Declared permissions are enforced as a hard ceiling.",
            BTreeSet::from(["runtime: worker".to_owned()]),
            None,
        ));
    }

    // Stable sort: High -> Medium -> Low, keeping category order on ties.
    items.sort_by_key(|a| std::cmp::Reverse(a.severity));
    let risk_level = items
        .iter()
        .map(|i| i.severity)
        .max()
        .unwrap_or(RiskLevel::Low);
    let requires_prompt = items.iter().any(|i| i.severity != RiskLevel::Low);
    PermissionReport {
        risk_level,
        items,
        requires_prompt,
    }
}

fn strip_node(m: &str) -> &str {
    m.strip_prefix("node:").unwrap_or(m)
}

fn has_mod(compat: &Compat, bare: &str) -> bool {
    compat
        .unsupported_modules
        .iter()
        .any(|m| strip_node(m) == bare)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn is_ident_prev(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.')
}

fn contains_bounded_call(hay: &[u8], needle: &[u8]) -> bool {
    let mut i = 0;
    while let Some(pos) = hay[i..].windows(needle.len()).position(|w| w == needle) {
        let abs = i + pos;
        if abs == 0 || !is_ident_prev(hay[abs - 1]) {
            return true;
        }
        i = abs + needle.len();
    }
    false
}

fn scan_programs(
    manifest: &PluginManifest,
    src: &[u8],
    has_child_process: bool,
) -> (BTreeSet<String>, BTreeSet<String>, bool) {
    let mut shells = BTreeSet::new();
    let mut programs = BTreeSet::new();
    let mut has_shell_call = false;

    match manifest.id.as_str() {
        "realclaudian" => {
            for p in ["claude", "codex", "opencode", "grok", "node"] {
                shells.insert(p.to_owned());
            }
        }
        "obsidian-git" => {
            programs.insert("git".to_owned());
        }
        "templater-obsidian" if has_child_process => {
            shells.insert("shell commands".to_owned());
            has_shell_call = true;
        }
        "copilot" if has_child_process => {
            shells.insert("local AI agents".to_owned());
            has_shell_call = true;
        }
        _ => {}
    }

    if let Some(jasper) = &manifest.jasper {
        for raw in &jasper.permissions.exec {
            let clean = sanitize_detail(raw);
            if clean.is_empty() {
                continue;
            }
            if is_shell_or_agent(raw) {
                shells.insert(clean);
            } else {
                programs.insert(clean);
            }
        }
    }

    if contains(src, b".exec.run(") || contains(src, b".exec.spawn(") {
        let mut found_named = false;
        for fn_name in [b".exec.run(".as_slice(), b".exec.spawn(".as_slice()] {
            let mut i = 0;
            while let Some(pos) = src[i..].windows(fn_name.len()).position(|w| w == fn_name) {
                i += pos + fn_name.len();
                if let Some(arg) = read_first_string_arg(&src[i..]) {
                    let base = program_basename(&arg);
                    if base.is_empty() {
                        continue;
                    }
                    found_named = true;
                    if is_shell_or_agent(&arg) {
                        shells.insert(base);
                    } else {
                        programs.insert(base);
                    }
                }
            }
        }
        if !found_named && shells.is_empty() && programs.is_empty() {
            programs.insert("jasper.exec (programs decided at runtime)".to_owned());
        }
    }

    if !has_child_process {
        return (shells, programs, has_shell_call);
    }

    if contains(src, b".exec(")
        || contains(src, b".execSync(")
        || contains_bounded_call(src, b"exec(")
        || contains_bounded_call(src, b"execSync(")
    {
        shells.insert("exec() shell".to_owned());
        has_shell_call = true;
    }
    if contains(src, b"shell: true")
        || contains(src, b"shell:true")
        || contains(src, b"shell: !0")
        || contains(src, b"shell:!0")
    {
        shells.insert("shell: true".to_owned());
        has_shell_call = true;
    }

    for fn_name in [
        b"spawn(".as_slice(),
        b"spawnSync(".as_slice(),
        b"execFile(".as_slice(),
        b"execFileSync(".as_slice(),
    ] {
        let mut i = 0;
        while let Some(pos) = src[i..].windows(fn_name.len()).position(|w| w == fn_name) {
            i += pos + fn_name.len();
            if let Some(arg) = read_first_string_arg(&src[i..]) {
                let base = program_basename(&arg);
                if base.is_empty() {
                    continue;
                }
                if is_shell_or_agent(&arg) {
                    shells.insert(base);
                } else {
                    programs.insert(base);
                }
            }
        }
    }

    (shells, programs, has_shell_call)
}

fn read_first_string_arg(rest: &[u8]) -> Option<String> {
    let start = rest.iter().position(|b| !b.is_ascii_whitespace())?;
    let &q = rest.get(start)?;
    if !matches!(q, b'"' | b'\'') {
        return None;
    }
    let body = &rest[start + 1..];
    let end = body.iter().take(64).position(|&b| b == q)?;
    let s = std::str::from_utf8(&body[..end]).ok()?;
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(s.to_owned())
}

fn program_basename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    let base = base.strip_suffix(".cmd").unwrap_or(base);
    base.to_ascii_lowercase()
}

fn scan_certificates(src: &[u8], compat: &Compat) -> (BTreeSet<String>, bool, bool) {
    let mut details = BTreeSet::new();
    let mut bypass = false;
    let has_tls_mod = has_mod(compat, "tls");

    if contains(src, b"NODE_TLS_REJECT_UNAUTHORIZED") {
        details.insert("NODE_TLS_REJECT_UNAUTHORIZED".to_owned());
        bypass = true;
    }
    if has_reject_unauthorized_false(src) {
        details.insert("rejectUnauthorized: false".to_owned());
        bypass = true;
    }
    for (needle, label) in [
        (
            b"-----BEGIN PRIVATE KEY-----".as_slice(),
            "Embedded private key",
        ),
        (
            b"-----BEGIN RSA PRIVATE KEY-----".as_slice(),
            "Embedded RSA private key",
        ),
        (
            b"-----BEGIN EC PRIVATE KEY-----".as_slice(),
            "Embedded EC private key",
        ),
    ] {
        if contains(src, needle) {
            details.insert(label.to_owned());
            bypass = true;
        }
    }

    if has_tls_mod {
        details.insert("tls module".to_owned());
    }
    for (needle, label) in [
        (b"createSecureContext".as_slice(), "createSecureContext"),
        (b"X509Certificate".as_slice(), "X509Certificate"),
        (b"checkServerIdentity".as_slice(), "checkServerIdentity"),
        (
            b"setDefaultCACertificates".as_slice(),
            "setDefaultCACertificates",
        ),
        (
            b"-----BEGIN CERTIFICATE-----".as_slice(),
            "Embedded certificate",
        ),
    ] {
        if contains(src, needle) {
            details.insert(label.to_owned());
        }
    }

    (details, bypass, has_tls_mod)
}

fn has_reject_unauthorized_false(src: &[u8]) -> bool {
    let key = b"rejectUnauthorized";
    let mut i = 0;
    while let Some(pos) = src[i..].windows(key.len()).position(|w| w == key) {
        i += pos + key.len();
        let after = &src[i..src.len().min(i + 24)];
        let Some(colon) = after.iter().position(|&b| b == b':') else {
            continue;
        };
        if !after[..colon].iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let val = after[colon + 1..]
            .iter()
            .skip_while(|b| b.is_ascii_whitespace())
            .copied()
            .collect::<Vec<u8>>();
        if val.starts_with(b"false") || val.starts_with(b"!1") {
            return true;
        }
        if val.first() == Some(&b'0')
            && !val
                .get(1)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return true;
        }
    }
    false
}

fn scan_network_apis(src: &[u8], compat: &Compat) -> BTreeSet<String> {
    let mut apis = BTreeSet::new();
    for (needle, label) in [
        (b"requestUrl".as_slice(), "requestUrl"),
        (b"XMLHttpRequest".as_slice(), "XMLHttpRequest"),
        (b"WebSocket".as_slice(), "WebSocket"),
        (b"EventSource".as_slice(), "EventSource"),
        (b"sendBeacon(".as_slice(), "sendBeacon"),
    ] {
        if contains(src, needle) {
            apis.insert(label.to_owned());
        }
    }
    if contains_bounded_call(src, b"fetch(") {
        apis.insert("fetch()".to_owned());
    }
    if has_mod(compat, "http") {
        apis.insert("http module".to_owned());
    }
    if has_mod(compat, "https") {
        apis.insert("https module".to_owned());
    }
    if contains(src, b".net.request(") || contains(src, b".net.stream(") {
        apis.insert("jasper.net".to_owned());
    }
    apis
}

fn manifest_metadata_urls(manifest: &PluginManifest) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for key in ["authorUrl", "fundingUrl"] {
        if let Some(val) = manifest.extra.get(key) {
            match val {
                serde_json::Value::String(s) => {
                    out.insert(s.trim().trim_end_matches('/').to_ascii_lowercase());
                }
                serde_json::Value::Object(map) => {
                    for v in map.values() {
                        if let Some(s) = v.as_str() {
                            out.insert(s.trim().trim_end_matches('/').to_ascii_lowercase());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn scan_urls(
    src: &[u8],
    ignore_urls: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>, bool) {
    let mut local = BTreeSet::new();
    let mut remote_https = BTreeSet::new();
    let mut remote_insecure = BTreeSet::new();
    let mut has_public_ip = false;

    for scheme in ["https://", "http://", "wss://", "ws://"] {
        let needle = scheme.as_bytes();
        let mut i = 0;
        while let Some(pos) = src[i..].windows(needle.len()).position(|w| w == needle) {
            let start = i + pos;
            i = start + needle.len();
            if start > 0 && is_ident_prev(src[start - 1]) {
                continue;
            }
            let rest = &src[start..src.len().min(start + MAX_URL_LEN)];
            let end = rest
                .iter()
                .position(|&b| {
                    b <= 0x20
                        || matches!(
                            b,
                            b'"' | b'\''
                                | b'`'
                                | b'<'
                                | b'>'
                                | b'('
                                | b')'
                                | b'{'
                                | b'}'
                                | b'\\'
                                | b','
                                | b';'
                        )
                })
                .unwrap_or(rest.len());
            let Ok(raw_url) = std::str::from_utf8(&rest[..end]) else {
                continue;
            };
            if raw_url.contains("${") {
                continue;
            }
            let norm_full = raw_url.trim_end_matches('/').to_ascii_lowercase();
            if ignore_urls.contains(&norm_full) {
                continue;
            }
            let after_scheme = &raw_url[scheme.len()..];
            let (host_port, path) = match after_scheme.find('/') {
                Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
                None => (after_scheme, ""),
            };
            if host_port.is_empty() || host_port.contains(['*', '$', '@']) {
                continue;
            }
            let host_port_lc = host_port.to_ascii_lowercase();
            let host = strip_port(&host_port_lc);
            if host.is_empty() || (!host.contains('.') && host != "localhost" && host != "[::1]") {
                continue;
            }
            if is_ignored_host(host, path) {
                continue;
            }
            if is_local_or_private_host(host) {
                local.insert(host_port_lc);
                continue;
            }
            if is_ipv4(host) {
                has_public_ip = true;
            }
            if scheme == "http://" || scheme == "ws://" {
                remote_insecure.insert(format!("{scheme}{host} (unencrypted)"));
            } else {
                remote_https.insert(host.to_owned());
            }
        }
    }

    (local, remote_https, remote_insecure, has_public_ip)
}

fn strip_port(host_port: &str) -> &str {
    if host_port.starts_with('[') {
        host_port
            .find(']')
            .map(|end| &host_port[..=end])
            .unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    }
}

fn is_ignored_host(host: &str, path: &str) -> bool {
    if IGNORED_HOSTS.contains(&host) {
        return true;
    }
    if host == "github.com" {
        return !path.contains("/releases/download/");
    }
    false
}

fn is_ipv4(host: &str) -> bool {
    host.parse::<std::net::Ipv4Addr>().is_ok()
}

fn is_local_or_private_host(host: &str) -> bool {
    if host == "localhost"
        || host == "[::1]"
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let [a, b, _, _] = ip.octets();
        return a == 127
            || a == 0
            || a == 10
            || (a == 192 && b == 168)
            || (a == 172 && (16..=31).contains(&b))
            || (a == 169 && b == 254);
    }
    false
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
