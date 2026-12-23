use super::*;
use crate::http_test_server::{redirect, response, TestServer};

fn target(url: &str) -> Target {
    Target::of(&url.parse().unwrap()).unwrap()
}

fn saved(change: impl FnOnce(&mut PluginPermissions)) -> PluginPermissions {
    let mut out = PluginPermissions::default();
    change(&mut out);
    out
}

/// Runs a GET through the real resolver; returns whether it was answered.
fn fetch(gate: &Arc<Gate>, url: &str) -> bool {
    let agent = ureq::Agent::with_parts(
        crate::http_agent::config().build(),
        ureq::unversioned::transport::DefaultConnector::new(),
        GateResolver::new(Arc::clone(gate)),
    );
    agent.get(url).call().is_ok()
}

/// The same server under another host name.
fn as_localhost(server: &TestServer) -> String {
    server.base.replace("127.0.0.1", "localhost")
}

#[test]
fn one_address_has_one_spelling() {
    for (url, key) in [
        ("https://Example.COM/a?b", "example.com"),
        ("https://example.com.:443/", "example.com"),
        ("http://example.com:443/", "example.com:443"),
        ("http://127.0.0.1:11434/api", "127.0.0.1:11434"),
        ("http://[::1]:80/", "[::1]"),
    ] {
        assert_eq!(target(url).key(), key, "{url}");
        assert_eq!(Target::parse(key).unwrap().key(), key);
    }
    for bad in ["", "a/b", "user@host", "a b", "host?x"] {
        assert!(Target::parse(bad).is_none(), "{bad}");
    }
}

#[test]
fn local_addresses_ask_and_public_ones_do_not() {
    let net = NetSession::default();
    let rules = PluginPermissions::default();
    let t = target("https://example.com/");
    assert_eq!(net.verdict(&rules, "p", &t, false), Verdict::Allow);
    assert_eq!(net.verdict(&rules, "p", &t, true), Verdict::Ask);
    let strict = saved(|s| s.ask_new_hosts = true);
    assert_eq!(net.verdict(&strict, "p", &t, false), Verdict::Ask);
}

#[test]
fn an_answer_covers_one_plugin_and_one_port() {
    let net = NetSession::default();
    let rules = PluginPermissions::default();
    let t = target("http://localhost:11434/");
    net.remember("p", &t, Answer::ForNow);
    assert_eq!(net.verdict(&rules, "p", &t, true), Verdict::Allow);
    assert_eq!(net.verdict(&rules, "q", &t, true), Verdict::Ask);
    let other = target("http://localhost:22/");
    assert_eq!(net.verdict(&rules, "p", &other, true), Verdict::Ask);

    net.remember("p", &other, Answer::No);
    assert_eq!(net.verdict(&rules, "p", &other, true), Verdict::Denied);
}

#[test]
fn a_block_beats_a_permission_and_covers_every_plugin_and_port() {
    let net = NetSession::default();
    let t = target("http://nas.example:8080/");
    let rules = saved(|s| {
        s.connect
            .insert("p".into(), BTreeSet::from(["nas.example:8080".into()]));
        s.blocked_hosts.insert("nas.example".into());
    });
    net.remember("p", &t, Answer::ForNow);
    for (plugin, url) in [
        ("p", "http://nas.example:8080/"),
        ("q", "https://nas.example/"),
        ("", "https://NAS.example./"),
    ] {
        let verdict = net.verdict(&rules, plugin, &target(url), true);
        assert_eq!(verdict, Verdict::Blocked, "{plugin} {url}");
    }
}

#[test]
fn what_counts_as_local() {
    for ip in [
        "127.0.0.1",
        "10.0.0.8",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "fe80::1",
        "::ffff:127.0.0.1",
    ] {
        assert!(is_local(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["1.1.1.1", "198.18.0.7", "2606:4700::1111"] {
        assert!(!is_local(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn a_local_request_is_stopped_before_anything_is_sent() {
    let server = TestServer::start(|_| response(200, &[], b"secret"));
    let net = Arc::new(NetSession::default());
    let gate = Gate::new(Arc::clone(&net), PluginPermissions::default(), "p");
    assert!(!fetch(&gate, &server.base));
    let refusal = gate.refusal().unwrap();
    assert_eq!(refusal.verdict, Verdict::Ask);
    assert!(refusal.first_hop && refusal.local.is_some());
    assert!(server.heads().is_empty());

    net.remember("p", &refusal.target, Answer::ForNow);
    let gate = Gate::new(net, PluginPermissions::default(), "p");
    assert!(fetch(&gate, &server.base));
    assert!(gate.refusal().is_none());
}

/// Nothing is sent: past the ceiling, a local address with no saved answer is
/// a question.
#[test]
fn a_worker_may_spell_out_the_port_the_scheme_implies() {
    let verdict = |declared: &str, url: &str| {
        let worker = crate::plugin_tokens::WorkerIdentity {
            plugin_id: "w".into(),
            permissions: crate::plugins::JasperManifestPermissions {
                net: vec![declared.into()],
                exec: vec![],
                fs: vec![],
            },
        };
        let net = Arc::new(NetSession::default());
        let gate = Gate::with_ceiling(net, PluginPermissions::default(), "w", Some(worker));
        assert!(!fetch(&gate, url));
        gate.refusal().unwrap().verdict
    };
    for (declared, url, expected) in [
        ("127.0.0.1:443", "https://127.0.0.1/", Verdict::Ask),
        ("127.0.0.1:443", "https://127.0.0.1:443/", Verdict::Ask),
        ("127.0.0.1:80", "http://127.0.0.1/", Verdict::Ask),
        ("127.0.0.1", "https://127.0.0.1/", Verdict::Ask),
        ("127.0.0.1:443", "http://127.0.0.1/", Verdict::Blocked),
        ("127.0.0.1:443", "https://127.0.0.1:8443/", Verdict::Blocked),
        ("127.0.0.1:80", "https://127.0.0.1/", Verdict::Blocked),
    ] {
        assert_eq!(verdict(declared, url), expected, "{declared} {url}");
    }
}

#[test]
fn a_redirect_is_held_to_the_same_rules() {
    let inner = TestServer::start(|_| response(200, &[], b"secret"));
    let goal = as_localhost(&inner);
    let outer = TestServer::start(move |_| redirect(&goal));
    let net = Arc::new(NetSession::default());
    net.remember("p", &target(&outer.base), Answer::ForNow);

    let gate = Gate::new(Arc::clone(&net), PluginPermissions::default(), "p");
    assert!(!fetch(&gate, &outer.base));
    let refusal = gate.refusal().unwrap();
    assert_eq!(refusal.verdict, Verdict::Ask);
    assert!(!refusal.first_hop);
    assert_eq!(refusal.target, target(&as_localhost(&inner)));

    net.remember("p", &refusal.target, Answer::ForNow);
    let blocked = saved(|s| {
        s.blocked_hosts.insert("localhost".into());
    });
    let gate = Gate::new(net, blocked, "p");
    assert!(!fetch(&gate, &outer.base));
    assert_eq!(gate.refusal().unwrap().verdict, Verdict::Blocked);
    assert!(inner.heads().is_empty());
}

#[test]
fn the_list_shows_contacts_refusals_and_saved_answers() {
    let server = TestServer::start(|_| response(200, &[], b""));
    let net = Arc::new(NetSession::default());
    let here = target(&server.base);
    net.remember("p", &here, Answer::ForNow);
    let rules = saved(|s| {
        s.blocked_hosts.insert("localhost".into());
        s.blocked_hosts.insert("never.example".into());
        s.connect
            .insert("q".into(), BTreeSet::from(["10.0.0.8:8080".into()]));
    });
    let gate = Gate::new(Arc::clone(&net), rules.clone(), "p");
    assert!(fetch(&gate, &server.base));
    assert!(!fetch(&gate, &as_localhost(&server)));

    let view = net.view(&rules);
    let row = |plugin: &str, address: &str| {
        view.connections
            .iter()
            .find(|c| c.plugin == plugin && c.address == address)
            .unwrap_or_else(|| panic!("{plugin} {address}: {view:?}"))
            .clone()
    };
    let reached = row("p", &here.key());
    assert_eq!((reached.requests, reached.refused), (1, 0));
    assert!(reached.local);
    assert_eq!(reached.state, ConnectionState::ForNow);
    let stopped = row("p", &target(&as_localhost(&server)).key());
    assert_eq!((stopped.requests, stopped.refused), (1, 1));
    assert_eq!(stopped.state, ConnectionState::Blocked);
    assert_eq!(row("q", "10.0.0.8:8080").state, ConnectionState::Always);
    assert_eq!(row("", "never.example").state, ConnectionState::Blocked);
    assert_eq!(view.connections.len(), 4);
}

#[test]
fn the_list_stops_growing_and_says_so() {
    let net = NetSession::default();
    for i in 0..MAX_SEEN + 5 {
        net.record(
            "p",
            &target(&format!("https://h{i}.example/")),
            false,
            false,
        );
    }
    net.record("p", &target("https://h0.example/"), false, false);
    let view = net.view(&PluginPermissions::default());
    assert_eq!(view.connections.len(), MAX_SEEN);
    assert!(view.truncated);
    assert!(view.connections.iter().any(|c| c.requests == 2));
}

#[test]
fn revoking_makes_the_plugin_ask_again() {
    let net = NetSession::default();
    let rules = PluginPermissions::default();
    let (a, b) = (target("http://10.0.0.1/"), target("http://10.0.0.2/"));
    net.remember("p", &a, Answer::Always);
    net.remember("p", &b, Answer::ForNow);
    net.forget("p", &a.key());
    assert_eq!(net.verdict(&rules, "p", &a, true), Verdict::Ask);
    assert_eq!(net.verdict(&rules, "p", &b, true), Verdict::Allow);
    net.forget_plugin("p");
    assert_eq!(net.verdict(&rules, "p", &b, true), Verdict::Ask);
}
