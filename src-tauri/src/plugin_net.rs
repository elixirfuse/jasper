//! Which addresses a plugin's `requestUrl` may reach, and which it reached.
//!
//! The rules run in ureq's resolver, so they apply to every hop of a redirect
//! and to the address actually connected to (no DNS rebinding gap).
//!
//! A plugin id comes from the page and is a claim, not a fact
//! (`docs/PLUGIN_PERMISSIONS.md`). Blocks therefore hold for every plugin in
//! the vault: one that could be dodged by naming another plugin is no block.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

/// Addresses remembered per open vault. A plugin chooses the names, so the
/// list must not grow without bound.
const MAX_SEEN: usize = 500;
/// Concurrent streaming HTTP requests allowed per open vault.
pub const MAX_CONCURRENT_STREAMS: usize = 32;

/// Saved answers for one vault, in `jasper.json` (per device, never synced).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginPermissions {
    /// Plugin id -> addresses ([`Target::key`]) it may always reach.
    pub connect: BTreeMap<String, BTreeSet<String>>,
    /// Host names no plugin may reach, on any port.
    pub blocked_hosts: BTreeSet<String>,
    /// Ask before any address without a saved answer, not only local ones.
    pub ask_new_hosts: bool,
    /// Plugin id -> canonical executable paths it may run without re-asking.
    #[serde(default)]
    pub exec: BTreeMap<String, BTreeSet<String>>,
}

/// Active streaming HTTP cancellation handles for one open vault.
#[derive(Debug, Default)]
pub struct StreamRegistry(Mutex<HashMap<String, Arc<AtomicBool>>>);

impl StreamRegistry {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<AtomicBool>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn register(&self, id: &str) -> Result<Arc<AtomicBool>, &'static str> {
        if id.is_empty() || id.len() > 128 {
            return Err("invalid stream id");
        }
        let mut map = self.lock();
        if map.contains_key(id) {
            return Err("duplicate stream id");
        }
        if map.len() >= MAX_CONCURRENT_STREAMS {
            return Err("too many concurrent HTTP streams");
        }
        let flag = Arc::new(AtomicBool::new(false));
        map.insert(id.to_owned(), Arc::clone(&flag));
        Ok(flag)
    }

    pub fn abort(&self, id: &str) -> bool {
        if let Some(flag) = self.lock().get(id) {
            flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn remove(&self, id: &str) {
        self.lock().remove(id);
    }

    pub fn abort_all(&self) {
        for flag in self.lock().values() {
            flag.store(true, Ordering::SeqCst);
        }
        self.lock().clear();
    }
}

fn default_port(uri: &Uri) -> u16 {
    if uri.scheme_str() == Some("https") {
        443
    } else {
        80
    }
}

/// Where a request goes, in the one spelling used for rules and the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    port: Option<u16>,
}

impl Target {
    pub fn of(uri: &Uri) -> Option<Self> {
        // `EXAMPLE.com.` reaches the same server as `example.com`.
        let host = uri.host()?.trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            return None;
        }
        let port = uri.port_u16().filter(|p| *p != default_port(uri));
        Some(Self { host, port })
    }

    /// Parse what the list shows (`host` or `host:port`).
    pub fn parse(key: &str) -> Option<Self> {
        let uri: Uri = format!("http://{key}/").parse().ok()?;
        (uri.path() == "/" && uri.query().is_none() && !key.contains('@'))
            .then(|| Self::of(&uri))
            .flatten()
    }

    /// `host`, or `host:port` when the port is not the scheme's own.
    pub fn key(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// The user blocked this host.
    Blocked,
    /// The user said no earlier; not asked again while the vault is open.
    Denied,
    Ask,
}

/// What the user answered in the native dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Always,
    ForNow,
    No,
}

#[derive(Debug, Default, Clone, Copy)]
struct Seen {
    requests: u32,
    refused: u32,
    local: bool,
}

type PluginAndKey = (String, String);

#[derive(Debug, Default)]
struct NetState {
    seen: BTreeMap<PluginAndKey, Seen>,
    truncated: bool,
    allowed: BTreeSet<PluginAndKey>,
    denied: BTreeSet<PluginAndKey>,
}

/// One open vault's contacted addresses, unsaved answers, and active HTTP streams.
#[derive(Debug, Default)]
pub struct NetSession {
    state: Mutex<NetState>,
    pub streams: StreamRegistry,
}

impl NetSession {
    fn state(&self) -> MutexGuard<'_, NetState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn verdict(
        &self,
        saved: &PluginPermissions,
        plugin: &str,
        target: &Target,
        local: bool,
    ) -> Verdict {
        if saved.blocked_hosts.contains(&target.host) {
            return Verdict::Blocked;
        }
        let key = target.key();
        if saved.connect.get(plugin).is_some_and(|s| s.contains(&key)) {
            return Verdict::Allow;
        }
        let pair = (plugin.to_owned(), key);
        let state = self.state();
        if state.allowed.contains(&pair) || !(local || saved.ask_new_hosts) {
            Verdict::Allow
        } else if state.denied.contains(&pair) {
            Verdict::Denied
        } else {
            Verdict::Ask
        }
    }

    /// Remember an answer until the vault closes. [`Answer::Always`] is saved
    /// by the caller as well.
    pub fn remember(&self, plugin: &str, target: &Target, answer: Answer) {
        let pair = (plugin.to_owned(), target.key());
        let mut state = self.state();
        match answer {
            Answer::No => state.denied.insert(pair),
            Answer::Always | Answer::ForNow => state.allowed.insert(pair),
        };
    }

    pub fn forget(&self, plugin: &str, key: &str) {
        let pair = (plugin.to_owned(), key.to_owned());
        self.state().allowed.remove(&pair);
    }

    pub fn forget_plugin(&self, plugin: &str) {
        self.state().allowed.retain(|(p, _)| p != plugin);
    }

    fn record(&self, plugin: &str, target: &Target, local: bool, refused: bool) {
        let pair = (plugin.to_owned(), target.key());
        let mut state = self.state();
        if state.seen.len() >= MAX_SEEN && !state.seen.contains_key(&pair) {
            state.truncated = true;
            return;
        }
        let seen = state.seen.entry(pair).or_default();
        seen.requests = seen.requests.saturating_add(1);
        seen.refused = seen.refused.saturating_add(u32::from(refused));
        seen.local |= local;
    }

    /// Everything Settings lists: addresses contacted while this vault was
    /// open, plus saved answers for ones that were not.
    pub fn view(&self, saved: &PluginPermissions) -> ConnectionsView {
        let state = self.state();
        let mut rows: BTreeMap<PluginAndKey, Seen> = state.seen.clone();
        for (plugin, keys) in &saved.connect {
            for key in keys {
                rows.entry((plugin.clone(), key.clone())).or_default();
            }
        }
        let host_of = |key: &str| Target::parse(key).map(|t| t.host);
        let listed: BTreeSet<String> = rows.keys().filter_map(|(_, k)| host_of(k)).collect();
        for host in saved.blocked_hosts.difference(&listed) {
            rows.insert((String::new(), host.clone()), Seen::default());
        }
        let connections = rows
            .into_iter()
            .map(|((plugin, address), seen)| {
                let pair = (plugin, address);
                let blocked = host_of(&pair.1).is_some_and(|h| saved.blocked_hosts.contains(&h));
                let always = saved
                    .connect
                    .get(&pair.0)
                    .is_some_and(|s| s.contains(&pair.1));
                let state = if blocked {
                    ConnectionState::Blocked
                } else if always {
                    ConnectionState::Always
                } else if state.allowed.contains(&pair) {
                    ConnectionState::ForNow
                } else if state.denied.contains(&pair) {
                    ConnectionState::Denied
                } else {
                    ConnectionState::Open
                };
                Connection {
                    plugin: pair.0,
                    address: pair.1,
                    requests: seen.requests,
                    refused: seen.refused,
                    local: seen.local,
                    state,
                }
            })
            .collect();
        ConnectionsView {
            ask_new_hosts: saved.ask_new_hosts,
            truncated: state.truncated,
            connections,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    /// No rule: allowed because nothing says otherwise.
    Open,
    Always,
    ForNow,
    Denied,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Connection {
    /// Empty when the caller did not name a trusted plugin.
    pub plugin: String,
    pub address: String,
    pub requests: u32,
    pub refused: u32,
    pub local: bool,
    pub state: ConnectionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionsView {
    pub ask_new_hosts: bool,
    /// More addresses were contacted than are kept.
    pub truncated: bool,
    pub connections: Vec<Connection>,
}

/// This computer or its network. 198.18.0.0/15 is left out: "fake IP" proxy
/// tools answer every public name with it, which would turn each request of
/// each plugin into a question about the local network.
fn is_local(ip: IpAddr) -> bool {
    let fake_ip =
        matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 198 && v4.octets()[1] & 0xfe == 18);
    !fake_ip && !crate::webviewer::is_public_ip(ip)
}

/// Why one attempt was stopped.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub target: Target,
    pub verdict: Verdict,
    /// Set when the target is on this computer or its network.
    pub local: Option<IpAddr>,
    /// Nothing was sent to anyone yet.
    pub first_hop: bool,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = self.target.key();
        match self.verdict {
            Verdict::Blocked => write!(
                f,
                "{key} is blocked in Jasper (Settings > Community plugins)"
            ),
            _ => write!(f, "the connection to {key} was not allowed in Jasper"),
        }
    }
}

/// The rules for one attempt of one request.
#[derive(Debug)]
pub struct Gate {
    pub net: Arc<NetSession>,
    pub saved: PluginPermissions,
    pub plugin: String,
    /// Optional manifest ceiling for isolated Worker-runtime plugins: every hop
    /// must match one of these entries or the attempt fails closed.
    pub ceiling: Option<crate::plugin_tokens::WorkerIdentity>,
    /// `(hops resolved, what stopped the attempt)`.
    progress: Mutex<(u32, Option<Refusal>)>,
}

impl Gate {
    pub fn new(net: Arc<NetSession>, saved: PluginPermissions, plugin: &str) -> Arc<Self> {
        Arc::new(Self {
            net,
            saved,
            plugin: plugin.to_owned(),
            ceiling: None,
            progress: Mutex::default(),
        })
    }

    pub fn with_ceiling(
        net: Arc<NetSession>,
        saved: PluginPermissions,
        plugin: &str,
        ceiling: Option<crate::plugin_tokens::WorkerIdentity>,
    ) -> Arc<Self> {
        Arc::new(Self {
            net,
            saved,
            plugin: plugin.to_owned(),
            ceiling,
            progress: Mutex::default(),
        })
    }

    pub fn refusal(&self) -> Option<Refusal> {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }

    /// `port` is the one connected to; `target` leaves out a scheme's own.
    fn check(
        &self,
        target: &Target,
        port: u16,
        local: Option<IpAddr>,
        hop: u32,
    ) -> Result<(), ureq::Error> {
        if let Some(worker) = &self.ceiling {
            if !worker.allows_net(&target.host, port) {
                self.net.record(&self.plugin, target, local.is_some(), true);
                let refusal = Refusal {
                    target: target.clone(),
                    verdict: Verdict::Blocked,
                    local,
                    first_hop: hop == 1,
                };
                let error = std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "{} is outside this worker plugin's declared net permissions",
                        target.key()
                    ),
                );
                self.progress.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(refusal);
                return Err(ureq::Error::Io(error));
            }
        }
        let verdict = self
            .net
            .verdict(&self.saved, &self.plugin, target, local.is_some());
        if verdict == Verdict::Allow {
            return Ok(());
        }
        // A question is not an outcome: the retry that follows it is recorded.
        if verdict != Verdict::Ask {
            self.net.record(&self.plugin, target, local.is_some(), true);
        }
        let refusal = Refusal {
            target: target.clone(),
            verdict,
            local,
            first_hop: hop == 1,
        };
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, refusal.to_string());
        self.progress.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(refusal);
        Err(ureq::Error::Io(error))
    }
}

#[derive(Debug)]
pub struct GateResolver {
    gate: Arc<Gate>,
    dns: DefaultResolver,
}

impl GateResolver {
    pub fn new(gate: Arc<Gate>) -> Self {
        Self {
            gate,
            dns: DefaultResolver::default(),
        }
    }
}

impl Resolver for GateResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let gate = &self.gate;
        let target = Target::of(uri).ok_or(ureq::Error::HostNotFound)?;
        let port = uri.port_u16().unwrap_or_else(|| default_port(uri));
        let hop = {
            let mut progress = gate.progress.lock().unwrap_or_else(|e| e.into_inner());
            progress.0 += 1;
            progress.0
        };
        // Before the lookup: a name server sees the name too.
        if gate.saved.blocked_hosts.contains(&target.host) {
            gate.check(&target, port, None, hop)?;
        }
        let found = match self.dns.resolve(uri, config, timeout) {
            Ok(found) => found,
            Err(e) => {
                gate.net.record(&gate.plugin, &target, false, false);
                return Err(e);
            }
        };
        let local = found.iter().map(|a| a.ip()).find(|ip| is_local(*ip));
        gate.check(&target, port, local, hop)?;
        gate.net
            .record(&gate.plugin, &target, local.is_some(), false);
        Ok(found)
    }
}

#[cfg(test)]
#[path = "plugin_net_tests.rs"]
mod tests;
