use super::*;
use crate::plugin_catalog::compat;

fn manifest(id: &str, desktop_only: bool) -> PluginManifest {
    PluginManifest {
        id: id.to_owned(),
        name: "Test Plugin".to_owned(),
        version: "1.0.0".to_owned(),
        author: "Author".to_owned(),
        description: String::new(),
        min_app_version: String::new(),
        is_desktop_only: desktop_only,
        dir: String::new(),
        jasper: None,
        extra: Default::default(),
    }
}

fn run(m: &PluginManifest, js: &str) -> PermissionReport {
    let c = compat::scan(js.as_bytes(), m.is_desktop_only);
    analyze(m, js.as_bytes(), &c)
}

#[test]
fn clean_obsidian_plugin_with_doc_and_svg_urls_has_no_elevated_permissions() {
    let mut m = manifest("clean-notes", false);
    m.extra.insert(
        "authorUrl".into(),
        serde_json::json!("https://my-blog.example.dev/author"),
    );
    let js = r#"
        const o = require("obsidian");
        // License: https://opensource.org/licenses/MIT
        // Repo: https://github.com/someone/clean-notes
        const svg = "http://www.w3.org/2000/svg";
        const author = "https://my-blog.example.dev/author/";
    "#;
    let r = run(&m, js);
    assert!(!r.has_elevated_permissions, "{r:?}");
    assert!(r.items.is_empty());
    assert_eq!(r.risk_level, RiskLevel::Low);
}

#[test]
fn single_permission_plugins_produce_one_item() {
    let r = run(
        &manifest("vault-auth", false),
        "this.app.secretStorage.get('k')",
    );
    assert!(r.has_elevated_permissions);
    assert_eq!(r.items.len(), 1);
    assert_eq!(r.items[0].id, "secrets");
    assert_eq!(r.items[0].icon, "key-round");
    assert_eq!(r.risk_level, RiskLevel::Medium);

    let d = run(&manifest("desk-only", true), "require('obsidian')");
    assert!(d.has_elevated_permissions);
    assert_eq!(d.items.len(), 1);
    assert_eq!(d.items[0].id, "desktop_only");
    assert_eq!(d.items[0].icon, "monitor");

    let api = run(
        &manifest("weather", false),
        r#"requestUrl({ url: "https://api.weather.example/v1" })"#,
    );
    assert!(api.has_elevated_permissions);
    assert_eq!(api.items.len(), 1);
    assert_eq!(api.items[0].id, "external_domains");
    assert_eq!(api.items[0].details, vec!["api.weather.example"]);
}

#[test]
fn git_and_claudian_known_programs_are_detected() {
    let git = run(
        &manifest("obsidian-git", true),
        r#"require("child_process")"#,
    );
    assert_eq!(git.risk_level, RiskLevel::High);
    assert_eq!(git.items[0].id, "programs");
    assert!(git.items[0].details.contains(&"git".to_owned()));
    assert!(git.items[0]
        .note
        .as_deref()
        .unwrap()
        .contains("asks before running"));

    let claude = run(
        &manifest("realclaudian", true),
        r#"require("child_process")"#,
    );
    assert_eq!(claude.risk_level, RiskLevel::High);
    assert_eq!(claude.items[0].id, "shell");
    assert!(claude.items[0].details.contains(&"claude".to_owned()));
    assert!(claude.items[0].details.contains(&"node".to_owned()));
}

#[test]
fn multi_permission_report_sorts_high_before_medium_and_detects_tls_bypass() {
    let js = r#"
        const cp = require("child_process");
        const fs = require("fs");
        cp.exec("ls -la");
        const agent = { rejectUnauthorized: false };
        fetch("http://localhost:11434/api/chat");
        fetch("https://api.openai.com/v1/chat");
        eval("1+1");
        this.app.secretStorage.set("tok", "x");
    "#;
    let r = run(&manifest("combo", true), js);
    assert!(r.has_elevated_permissions);
    assert_eq!(r.risk_level, RiskLevel::High);
    let ids: Vec<&str> = r.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ids.contains(&"shell"), "{ids:?}");
    assert!(ids.contains(&"certificates"), "{ids:?}");
    assert!(ids.contains(&"local_network"), "{ids:?}");
    assert!(ids.contains(&"dynamic_code"), "{ids:?}");
    assert!(ids.contains(&"filesystem"), "{ids:?}");
    assert!(ids.contains(&"secrets"), "{ids:?}");
    assert!(ids.contains(&"external_domains"), "{ids:?}");

    // Ensure every High item precedes every Medium item.
    let first_med = r.items.iter().position(|i| i.severity != RiskLevel::High);
    let last_high = r.items.iter().rposition(|i| i.severity == RiskLevel::High);
    if let (Some(fm), Some(lh)) = (first_med, last_high) {
        assert!(lh < fm, "expected High before Medium: {ids:?}");
    }
}

#[test]
fn unencrypted_remote_and_local_hosts_are_classified_properly() {
    let js = r#"
        fetch("http://plain.example.org/data");
        new WebSocket("ws://stream.example.org/live");
        fetch("http://127.0.0.1:8080/local");
        fetch("http://192.168.1.50:9000/lan");
    "#;
    let r = run(&manifest("net-test", false), js);
    let local = r.items.iter().find(|i| i.id == "local_network").unwrap();
    assert_eq!(local.severity, RiskLevel::High);
    assert!(local.details.contains(&"127.0.0.1:8080".to_owned()));
    assert!(local.details.contains(&"192.168.1.50:9000".to_owned()));

    let ext = r.items.iter().find(|i| i.id == "external_domains").unwrap();
    assert_eq!(ext.severity, RiskLevel::High);
    assert!(ext
        .details
        .iter()
        .any(|d| d.contains("plain.example.org (unencrypted)")));
    assert!(ext
        .details
        .iter()
        .any(|d| d.contains("stream.example.org (unencrypted)")));
    assert!(ext.note.as_deref().unwrap().contains("unencrypted"));
}

#[test]
fn detail_cap_and_more_count_are_enforced() {
    let mut js = String::from("requestUrl('x');\n");
    for i in 0..16 {
        js.push_str(&format!("\"https://sub{i}.service.test/api\";\n"));
    }
    let r = run(&manifest("many-hosts", false), &js);
    let ext = r.items.iter().find(|i| i.id == "external_domains").unwrap();
    assert_eq!(ext.details.len(), MAX_DETAIL_ITEMS);
    assert_eq!(ext.more_count, 4);
}

#[test]
fn sanitize_detail_strips_bidi_and_control_chars() {
    let raw = "evil\u{202e}name\nline2";
    let clean = sanitize_detail(raw);
    assert!(!clean.contains('\u{202e}'));
    assert!(!clean.contains('\n'));
}

#[test]
fn jasper_manifest_worker_and_permissions_are_classified() {
    let mut m = manifest("worker-tool", false);
    m.jasper = Some(crate::plugins::JasperManifestMeta {
        api_version: "1".into(),
        runtime: "worker".into(),
        permissions: crate::plugins::JasperManifestPermissions {
            net: vec!["api.example.com".into(), "localhost:11434".into()],
            exec: vec!["git".into()],
            fs: vec!["pick-read".into()],
        },
    });
    let r = run(&m, "require('jasper');");
    assert!(r.has_elevated_permissions);
    assert_eq!(r.risk_level, RiskLevel::High);

    let find = |id: &str| {
        r.items
            .iter()
            .find(|i| i.id == id)
            .unwrap_or_else(|| panic!("missing {id} in {r:?}"))
    };
    let prog = find("programs");
    assert_eq!(prog.severity, RiskLevel::High);
    assert!(prog.details.contains(&"git".to_owned()));

    let local = find("local_network");
    assert_eq!(local.severity, RiskLevel::High);
    assert!(local.details.contains(&"localhost:11434".to_owned()));

    let ext = find("external_domains");
    assert_eq!(ext.severity, RiskLevel::Medium);
    assert!(ext.details.contains(&"api.example.com".to_owned()));

    let fs_item = find("filesystem");
    assert_eq!(fs_item.severity, RiskLevel::Medium);
    assert!(fs_item.details.contains(&"pick-read".to_owned()));
    assert!(fs_item.summary.contains("native picker"));

    let worker = find("jasper_worker");
    assert_eq!(worker.severity, RiskLevel::Low);
    assert!(worker.details.contains(&"runtime: worker".to_owned()));
}

#[test]
fn clean_worker_without_permissions_has_no_elevated_permissions() {
    let mut m = manifest("clean-worker", false);
    m.jasper = Some(crate::plugins::JasperManifestMeta {
        api_version: "1".into(),
        runtime: "worker".into(),
        permissions: Default::default(),
    });
    let r = run(&m, "require('jasper');");
    assert!(!r.has_elevated_permissions, "{r:?}");
    assert_eq!(r.risk_level, RiskLevel::Low);
    assert_eq!(r.items.len(), 1);
    assert_eq!(r.items[0].id, "jasper_worker");
}

#[test]
fn jasper_exec_call_without_child_process_triggers_programs() {
    let r = run(
        &manifest("jasper-git", false),
        r#"const j = require("jasper"); j.exec.run("git", ["status"]);"#,
    );
    assert!(r.has_elevated_permissions);
    assert_eq!(r.risk_level, RiskLevel::High);
    let prog = r.items.iter().find(|i| i.id == "programs").unwrap();
    assert!(prog.details.contains(&"git".to_owned()));
}

#[test]
fn every_shell_the_gate_knows_is_shown_as_shell_access() {
    for program in [
        "zsh",
        "env",
        "ksh",
        "deno",
        "php",
        "awk",
        "/bin/csh",
        "python3.13",
        "run.cmd",
        "opencode",
    ] {
        let mut m = manifest("tool", false);
        m.jasper = Some(crate::plugins::JasperManifestMeta {
            permissions: crate::plugins::JasperManifestPermissions {
                exec: vec![program.into()],
                ..Default::default()
            },
            ..Default::default()
        });
        let r = run(&m, "module.exports = 1;");
        let shell = r.items.iter().find(|i| i.id == "shell");
        assert!(shell.is_some_and(|i| i.full_access), "{program}: {r:?}");
        assert!(!r.items.iter().any(|i| i.id == "programs"), "{program}");
    }
    let git = run(
        &manifest("t", false),
        r#"require("jasper").exec.run("git", []);"#,
    );
    assert!(git.items.iter().all(|i| !i.full_access), "{git:?}");
}
