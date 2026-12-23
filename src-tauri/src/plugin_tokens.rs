//! Unforgeable capability tokens for isolated Worker-runtime Jasper plugins.
//!
//! Security:
//! - A Worker plugin (`manifest.jasper.runtime == "worker"`) runs in a
//!   Web Worker with no `window`, `document`, or `__TAURI__`.
//! - The host page mints a token via `plugin_mint_worker_token` and keeps it
//!   ONLY on the host side — never sent into the Worker.
//! - When any privileged command receives `worker_token: Some(tok)`, Rust
//!   ignores the caller-supplied `plugin_id`, uses the token's authoritative
//!   `plugin_id`, and enforces the manifest's declared permissions as a hard
//!   default-deny ceiling before prompting or executing.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use crate::plugins::JasperManifestPermissions;

#[derive(Debug, Clone)]
pub struct WorkerIdentity {
    pub plugin_id: String,
    pub permissions: JasperManifestPermissions,
}

impl WorkerIdentity {
    /// True only if a declared `permissions.net` entry names `host` (any port)
    /// or `host:port`. `port` is the one connected to, also when it is the
    /// scheme's own: an entry may spell out `:443`.
    pub fn allows_net(&self, host: &str, port: u16) -> bool {
        let host_l = host.trim_end_matches('.').to_ascii_lowercase();
        let key = format!("{host_l}:{port}");
        self.permissions.net.iter().any(|entry| {
            let e = entry.trim().trim_end_matches('.').to_ascii_lowercase();
            !e.is_empty() && (e == key || e == host_l)
        })
    }

    /// True only if the executable basename matches a declared `permissions.exec` entry.
    pub fn allows_exec(&self, program_path: &Path) -> bool {
        let full = program_path.to_string_lossy();
        let base = full
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let stem = base.strip_suffix(".exe").unwrap_or(&base);
        self.permissions.exec.iter().any(|entry| {
            let e = entry.trim().to_ascii_lowercase();
            !e.is_empty() && (e == base || e == stem)
        })
    }

    /// True only if `scope` (`"vault"`, `"pick-read"`, `"pick-write"`) is declared.
    pub fn allows_fs(&self, scope: &str) -> bool {
        self.permissions
            .fs
            .iter()
            .any(|s| s.trim().eq_ignore_ascii_case(scope))
    }
}

fn new_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).expect("OS CSPRNG (getrandom) failed");
    let mut out = String::with_capacity(32);
    for b in &buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Per-vault registry of active Worker capability tokens. Cleared on teardown.
#[derive(Debug, Default)]
pub struct PluginTokenRegistry(Mutex<HashMap<String, WorkerIdentity>>);

impl PluginTokenRegistry {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, WorkerIdentity>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn mint(&self, plugin_id: &str, permissions: JasperManifestPermissions) -> String {
        let tok = new_token();
        self.lock().insert(
            tok.clone(),
            WorkerIdentity {
                plugin_id: plugin_id.to_owned(),
                permissions,
            },
        );
        tok
    }

    pub fn get(&self, token: &str) -> Option<WorkerIdentity> {
        self.lock().get(token).cloned()
    }

    pub fn revoke_plugin(&self, plugin_id: &str) {
        self.lock().retain(|_, id| id.plugin_id != plugin_id);
    }

    pub fn clear(&self) {
        self.lock().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(net: &[&str], exec: &[&str], fs: &[&str]) -> WorkerIdentity {
        WorkerIdentity {
            plugin_id: "worker-p".into(),
            permissions: JasperManifestPermissions {
                net: net.iter().map(|s| (*s).to_owned()).collect(),
                exec: exec.iter().map(|s| (*s).to_owned()).collect(),
                fs: fs.iter().map(|s| (*s).to_owned()).collect(),
            },
        }
    }

    #[test]
    fn mint_validate_and_revoke_token() {
        let reg = PluginTokenRegistry::default();
        let tok = reg.mint(
            "p1",
            JasperManifestPermissions {
                net: vec!["api.example.com".into()],
                exec: vec!["git".into()],
                fs: vec!["pick-read".into()],
            },
        );
        assert_eq!(tok.len(), 32);
        let id = reg.get(&tok).unwrap();
        assert_eq!(id.plugin_id, "p1");
        assert!(reg.get("bogus").is_none());

        reg.revoke_plugin("p1");
        assert!(reg.get(&tok).is_none());
    }

    #[test]
    fn net_exec_fs_ceilings_fail_closed() {
        let id = identity(
            &["api.example.com", "local.test:8080", "tls.example.com:443"],
            &["git"],
            &["pick-read"],
        );
        assert!(id.allows_net("API.EXAMPLE.COM.", 443));
        assert!(id.allows_net("api.example.com", 8443));
        assert!(id.allows_net("local.test", 8080));
        assert!(!id.allows_net("local.test", 80));
        assert!(id.allows_net("tls.example.com", 443));
        assert!(!id.allows_net("tls.example.com", 80));
        assert!(!id.allows_net("tls.example.com", 8443));
        assert!(!id.allows_net("evil.example.com", 443));

        assert!(id.allows_exec(Path::new("/usr/bin/git")));
        assert!(id.allows_exec(Path::new("C:\\Program Files\\Git\\git.exe")));
        assert!(!id.allows_exec(Path::new("/bin/sh")));

        assert!(id.allows_fs("pick-read"));
        assert!(!id.allows_fs("pick-write"));
        assert!(!id.allows_fs("vault"));
    }

    #[test]
    fn clear_invalidates_all_tokens() {
        let reg = PluginTokenRegistry::default();
        let t1 = reg.mint("a", JasperManifestPermissions::default());
        let t2 = reg.mint("b", JasperManifestPermissions::default());
        reg.clear();
        assert!(reg.get(&t1).is_none());
        assert!(reg.get(&t2).is_none());
    }
}
