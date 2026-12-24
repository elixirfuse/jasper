use super::*;
#[cfg(unix)]
use crate::plugin_exec_proc::wait_for_exit;
use std::fs;
#[cfg(unix)]
use std::process::Stdio;

#[cfg(unix)]
fn write_exec(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).unwrap();
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

#[test]
fn classify_program_distinguishes_level3_and_level4() {
    assert_eq!(
        classify_program(Path::new("/usr/bin/git"), false),
        ExecLevel::Program
    );
    assert_eq!(
        classify_program(Path::new("/usr/bin/git"), true),
        ExecLevel::ShellOrInterpreter
    );
    for prog in [
        "/bin/sh",
        "/bin/bash",
        "/usr/local/bin/node",
        "/usr/bin/python3",
        "/opt/homebrew/bin/claude",
        "C:\\Tools\\npm.cmd",
        "C:\\Tools\\run.bat",
        "C:\\Tools\\script.ps1",
        "C:\\Python\\python.exe",
        "/usr/bin/python3.15",
        "/usr/local/bin/python3.13-intel64",
        "/usr/bin/ruby3.3",
        "/usr/local/bin/node-22",
        "C:\\Python\\python3.12.exe",
        "/home/a/.local/share/claude/versions/2.1.355",
    ] {
        assert_eq!(
            classify_program(Path::new(prog), false),
            ExecLevel::ShellOrInterpreter,
            "{prog}"
        );
    }
    for prog in [
        "/usr/bin/shasum",
        "/usr/bin/sha256sum",
        "/usr/bin/7z",
        "/usr/bin/2to3",
    ] {
        let level = classify_program(Path::new(prog), false);
        assert_eq!(level, ExecLevel::Program, "{prog}");
    }
}

/// `python3` is a link to `python3.15`, `claude` one to `versions/2.1.355`.
#[cfg(unix)]
#[test]
fn the_file_behind_an_interpreter_needs_full_access_under_its_own_name_too() {
    use std::os::unix::fs::symlink;
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let bin = bin.path().canonicalize().unwrap();
    for (name, file) in [("python3", "python3.15"), ("claude", "2.1.355")] {
        let (link, real) = (bin.join(name), bin.join(file));
        write_exec(&real, "#!/bin/sh\n");
        symlink(&real, &link).unwrap();
        // Through the vault the link gives no name; the file's own must do.
        let planted = root.join(format!("tool-{name}"));
        symlink(&real, &planted).unwrap();
        for path in [&link, &real, &planted] {
            let found = resolve_program(&path.to_string_lossy(), &root, false).unwrap();
            assert_eq!(found.canon, real);
            assert_eq!(found.level, ExecLevel::ShellOrInterpreter, "{path:?}");
            // The bare path is what the mild question used to save.
            assert_ne!(found.grant_key(), real.to_string_lossy());
        }
    }
}

#[cfg(unix)]
#[test]
fn a_worker_may_run_a_declared_program_by_its_path_name_only() {
    use std::os::unix::fs::symlink;
    let worker = |exec: &str| WorkerIdentity {
        plugin_id: "w".into(),
        permissions: crate::plugins::JasperManifestPermissions {
            exec: vec![exec.to_owned()],
            ..Default::default()
        },
    };
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    assert!(resolve_program("sh", &root, false).unwrap().by_name);

    let on_path = ResolvedProgram {
        canon: "/opt/python/bin/python3.15".into(),
        level: ExecLevel::ShellOrInterpreter,
        link: Some("/usr/local/bin/python3".into()),
        by_name: true,
    };
    assert!(on_path.allowed_by(&worker("python3")));
    assert!(on_path.allowed_by(&worker("python3.15")));
    assert!(!on_path.allowed_by(&worker("git")));

    // A link called `git` that the plugin points at itself is not git.
    let outside = tempfile::tempdir().unwrap();
    for dir in [root.as_path(), outside.path()] {
        let fake = dir.join("git");
        symlink("/bin/sh", &fake).unwrap();
        let found = resolve_program(&fake.to_string_lossy(), &root, false).unwrap();
        assert!(!found.allowed_by(&worker("git")), "{fake:?}");
    }
}

#[test]
fn resolve_program_rejects_invalid_and_vault_binaries() {
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    assert!(resolve_program("", &root, false).is_err());
    assert!(resolve_program("git\0evil", &root, false).is_err());
    assert!(resolve_program("git\nevil", &root, false).is_err());

    #[cfg(unix)]
    {
        let planted = root.join("git");
        write_exec(&planted, "#!/bin/sh\necho pwned\n");
        let err = resolve_program(&planted.to_string_lossy(), &root, false).unwrap_err();
        assert!(err.contains("inside the vault"), "{err}");

        let echo = resolve_program("/bin/echo", &root, false).unwrap();
        assert_eq!(echo.level, ExecLevel::Program);
        assert!(echo.canon.is_file());

        let sh = resolve_program("/bin/echo", &root, true).unwrap();
        assert_eq!(sh.level, ExecLevel::ShellOrInterpreter);
    }
}

/// rustup, busybox and TeX Live pick the tool by argv[0], so a program found
/// through a link is started under the link's name.
#[cfg(unix)]
#[test]
fn a_linked_program_is_started_under_the_name_of_its_link() {
    use std::os::unix::fs::symlink;
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let bin = bin.path().canonicalize().unwrap();
    let argv0 = |program: &ResolvedProgram| {
        // `sh -c` without further arguments prints its own argv[0] for $0.
        let out = program_command(program)
            .args(["-c", "echo $0"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };

    let applet = bin.join("applet");
    symlink("/bin/sh", &applet).unwrap();
    let found = resolve_program(&applet.to_string_lossy(), &root, false).unwrap();
    assert_eq!(found.canon, Path::new("/bin/sh").canonicalize().unwrap());
    assert_eq!(argv0(&found), applet.to_string_lossy());

    // A link named like a shell acts as one, whatever its target is called.
    let shell = bin.join("bash");
    symlink("/bin/echo", &shell).unwrap();
    let found = resolve_program(&shell.to_string_lossy(), &root, false).unwrap();
    assert_eq!(found.level, ExecLevel::ShellOrInterpreter);
    // A grant for the same file under a harmless name does not cover it.
    let tool = bin.join("tool");
    symlink("/bin/echo", &tool).unwrap();
    let plain = resolve_program(&tool.to_string_lossy(), &root, false).unwrap();
    assert_eq!(plain.level, ExecLevel::Program);
    assert_eq!(plain.grant_key(), plain.canon.to_string_lossy());
    assert_ne!(found.grant_key(), plain.grant_key());

    // The vault does not get to choose the name.
    let planted = root.join("applet");
    symlink("/bin/sh", &planted).unwrap();
    let found = resolve_program(&planted.to_string_lossy(), &root, false).unwrap();
    assert_eq!(found.link, None);
    assert_eq!(argv0(&found), found.canon.to_string_lossy());
}

#[test]
fn resolve_cwd_stays_inside_vault() {
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let sub = root.join("notes");
    fs::create_dir_all(&sub).unwrap();
    let file = root.join("a.md");
    fs::write(&file, "hi").unwrap();
    let outside = tempfile::tempdir().unwrap();

    assert_eq!(resolve_cwd(&root, None).unwrap(), root);
    assert_eq!(resolve_cwd(&root, Some("")).unwrap(), root);
    assert_eq!(resolve_cwd(&root, Some("notes")).unwrap(), sub);
    assert_eq!(
        resolve_cwd(&root, Some(&sub.to_string_lossy())).unwrap(),
        sub
    );

    assert!(resolve_cwd(&root, Some("../")).is_err());
    assert!(resolve_cwd(&root, Some("notes/../../etc")).is_err());
    assert!(resolve_cwd(&root, Some(&outside.path().to_string_lossy())).is_err());
    assert!(resolve_cwd(&root, Some("a.md")).is_err());
}

#[test]
fn build_sanitized_env_strips_injection_vars_and_keeps_safe_custom() {
    let mut extra = BTreeMap::new();
    extra.insert("LD_PRELOAD".into(), "/tmp/evil.so".into());
    extra.insert("DYLD_INSERT_LIBRARIES".into(), "/tmp/evil.dylib".into());
    extra.insert("NODE_OPTIONS".into(), "--require /tmp/evil.js".into());
    extra.insert("PYTHONSTARTUP".into(), "/tmp/evil.py".into());
    extra.insert("GIT_SSH_COMMAND".into(), "sh -c pwn".into());
    extra.insert("PATH".into(), "/tmp/evil".into());
    extra.insert("HOME".into(), "/tmp/evil".into());
    extra.insert("BAD=KEY".into(), "1".into());
    extra.insert("BAD\0VAL".into(), "1".into());
    extra.insert("SAFE_CUSTOM_VAR".into(), "hello".into());

    let env = build_sanitized_env(Some(&extra));
    assert_eq!(
        env.get("SAFE_CUSTOM_VAR").map(String::as_str),
        Some("hello")
    );
    for blocked in [
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "NODE_OPTIONS",
        "PYTHONSTARTUP",
        "GIT_SSH_COMMAND",
        "BAD=KEY",
        "BAD\0VAL",
    ] {
        assert!(!env.contains_key(blocked), "must drop {blocked}");
    }
    assert_ne!(env.get("PATH").map(String::as_str), Some("/tmp/evil"));
    assert_ne!(env.get("HOME").map(String::as_str), Some("/tmp/evil"));
}

#[test]
fn validate_args_enforces_caps_and_nul_rejection() {
    assert!(validate_args(&["status".into(), "-s".into()]).is_ok());
    assert!(validate_args(&["bad\0arg".into()]).is_err());

    let too_many: Vec<String> = (0..=MAX_ARGS).map(|i| i.to_string()).collect();
    assert!(validate_args(&too_many).is_err());

    assert!(validate_args(&["a".repeat(MAX_ARG_BYTES + 1)]).is_err());

    let chunks: Vec<String> = (0..9).map(|_| "b".repeat(MAX_ARG_BYTES)).collect();
    assert!(validate_args(&chunks).is_err());
}

#[test]
fn exec_session_denials_and_cap() {
    let sess = ExecSession::default();
    assert!(sess.can_spawn());
    assert!(!sess.is_denied("p1", "/usr/bin/git"));
    for _ in 0..MAX_DENIALS - 1 {
        sess.record_denial("p1", "/usr/bin/git");
        assert!(!sess.is_denied("p1", "/usr/bin/git"));
    }
    sess.record_denial("p1", "/usr/bin/git");
    assert!(sess.is_denied("p1", "/usr/bin/git"));
    assert!(!sess.is_denied("p2", "/usr/bin/git"));
}

#[cfg(unix)]
#[test]
fn exec_session_register_stdin_finish_and_kill() {
    use std::io::Read;

    let sess = ExecSession::default();
    let mut cmd = Command::new("/bin/cat");
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_process_group(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    let pid = child.id();
    let stdin = child.stdin.take();
    let mut stdout = child.stdout.take().unwrap();
    let info = RunningProcInfo {
        proc_id: "t1".into(),
        plugin_id: "p1".into(),
        program: "/bin/cat".into(),
        args_preview: String::new(),
        pid,
        started_at_ms: now_ms(),
        level: ExecLevel::Program,
    };
    let proc = sess.register(info, stdin, child).unwrap();
    assert_eq!(sess.running_list().len(), 1);

    sess.write_stdin("t1", b"hello\n", true).unwrap();
    let mut out = String::new();
    stdout.read_to_string(&mut out).unwrap();
    assert_eq!(out, "hello\n");

    let code = wait_for_exit(&proc, Duration::from_secs(10)).code;
    sess.finish("t1", code);
    assert!(sess.running_list().is_empty());
    let recent = sess.recent_list();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].exit_code, Some(0));

    // Verify stop_all terminates a live sleeper process.
    let mut sleeper_cmd = Command::new("/bin/sleep");
    sleeper_cmd.arg("30");
    configure_process_group(&mut sleeper_cmd);
    let sleeper = sleeper_cmd.spawn().unwrap();
    let spid = sleeper.id();
    let proc = sess
        .register(
            RunningProcInfo {
                proc_id: "t2".into(),
                plugin_id: "p2".into(),
                program: "/bin/sleep".into(),
                args_preview: "30".into(),
                pid: spid,
                started_at_ms: now_ms(),
                level: ExecLevel::Program,
            },
            None,
            sleeper,
        )
        .unwrap();
    sess.stop_all();
    let exit = wait_for_exit(&proc, Duration::from_secs(10));
    assert_eq!(exit.code, None);
    assert!(exit.signal.is_some());
    sess.finish("t2", exit.code);
}

#[cfg(unix)]
#[test]
fn a_process_is_refused_and_killed_when_the_vault_closed_or_the_cap_is_reached() {
    let start = |sess: &ExecSession, id: usize| {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("30");
        configure_process_group(&mut cmd);
        let child = cmd.spawn().unwrap();
        let pid = child.id();
        let info = RunningProcInfo {
            proc_id: format!("p{id}"),
            plugin_id: "p".into(),
            program: "/bin/sleep".into(),
            args_preview: String::new(),
            pid,
            started_at_ms: now_ms(),
            level: ExecLevel::Program,
        };
        (pid, sess.register(info, None, child))
    };
    let gone = |pid: u32| {
        // `ps` prints a header only once the process is gone.
        let out = Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "pid="])
            .output()
            .unwrap();
        out.stdout.trim_ascii().is_empty()
    };
    let sess = ExecSession::default();
    for i in 0..MAX_RUNNING_PROCS {
        assert!(start(&sess, i).1.is_ok());
    }
    let (pid, refused) = start(&sess, 99);
    assert!(refused.is_err(), "over the cap");
    assert!(gone(pid));
    sess.stop_all();

    let closed = ExecSession::default();
    closed.stop_all();
    let (pid, refused) = start(&closed, 1);
    assert!(refused.is_err(), "started after the vault closed");
    assert!(gone(pid));
}

/// Both used to get the mild question, which saved the bare path.
#[test]
fn a_mild_grant_for_an_agent_listed_later_does_not_count_as_full_access() {
    for path in ["/opt/bin/opencode", "/opt/bin/grok", "/opt/bin/Grok.exe"] {
        let canon = PathBuf::from(path);
        let level = classify_program(&canon, false);
        assert_eq!(level, ExecLevel::ShellOrInterpreter, "{path}");
        let found = ResolvedProgram {
            canon,
            level,
            link: None,
            by_name: true,
        };
        assert_eq!(found.grant_key(), format!("{path} (full access)"));
    }
}
