//! Capability-gated subprocess commands for plugins (`child_process`,
//! `jasper.exec`). Rules and process tracking live in [`crate::plugin_exec`].
//!
//! Security:
//! - Only a Rust-worded native dialog grants program execution.
//! - Allow Once is strictly single-invocation (never cached).
//! - Always Allow persists the canonical executable path in `jasper.json`
//!   under `plugin_permissions[vault_id].exec` (never inside synced `.jasper/`).
//! - After `MAX_DENIALS` refusals for `(plugin, path)`, questions stop until
//!   the vault is reopened.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use jasper_core::security::single_line_display;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};

use super::helpers::blocking;
use super::plugins::base64_encode;
use crate::plugin_exec::{
    args_preview, build_sanitized_env, clamp_timeout, configure_process_group, kill_process_tree,
    now_ms, resolve_cwd, resolve_program, validate_args, ExecLevel, ExecSpawnRequest,
    RecentRunInfo, RunningProcInfo, MAX_OUTPUT_BYTES,
};
use crate::session::{emit_to_session, Session, VaultSession};
use crate::{SettingsError, VaultError};

const EXEC_EVENT: &str = "plugin://exec-event";
const ALWAYS: &str = "Always Allow";
const ONCE: &str = "Allow Once";
const NO: &str = "Don't Allow";
static PROC_SEQ: AtomicU64 = AtomicU64::new(1);
static EXEC_ASKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecAnswer {
    Always,
    Once,
    No,
}

fn answer_of(result: &MessageDialogResult) -> ExecAnswer {
    match result {
        MessageDialogResult::Custom(label) if label == ALWAYS => ExecAnswer::Always,
        MessageDialogResult::Custom(label) if label == ONCE => ExecAnswer::Once,
        _ => ExecAnswer::No,
    }
}

pub(super) fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return Err("invalid base64 length".to_owned());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 character".to_owned()),
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Ok(out)
}

fn known_plugin_label(state: &VaultSession, vault_id: &str, claimed: Option<&str>) -> String {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    claimed
        .filter(|id| {
            cfg.trusted_plugins
                .get(vault_id)
                .is_some_and(|set| set.contains(*id))
        })
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn exec_dialog_message(
    plugin: &str,
    canon_path: &Path,
    args: &[String],
    cwd: &Path,
    level: ExecLevel,
) -> String {
    let plugin_disp = match single_line_display(plugin) {
        p if p.is_empty() => "unknown".to_owned(),
        p => p,
    };
    let prog_disp = single_line_display(&canon_path.to_string_lossy());
    let cwd_disp = single_line_display(&cwd.to_string_lossy());
    let preview = args_preview(args);
    let args_line = if preview.is_empty() {
        "(none)".to_owned()
    } else {
        preview
    };
    let (heading, warning) = match level {
        ExecLevel::Program => (
            "A plugin wants to run a program on your computer.",
            "Programs can often run other commands (for example, git runs hooks and commands configured in .git/config). Other enabled plugins could also use this permission.",
        ),
        ExecLevel::ShellOrInterpreter => (
            "A plugin wants to run a shell, interpreter, or agent on your computer.",
            "This gives FULL access to your computer — files, network, and other apps. Other enabled plugins could also use this permission.",
        ),
    };
    format!(
        "{heading}\n\nPlugin: {plugin_disp}\nProgram: {prog_disp}\nArguments: {args_line}\nFolder: {cwd_disp}\n\n{warning}"
    )
}

fn is_exec_granted(state: &VaultSession, vault_id: &str, plugin: &str, canon: &str) -> bool {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.plugin_permissions
        .get(vault_id)
        .and_then(|s| s.exec.get(plugin))
        .is_some_and(|set| set.contains(canon))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecSpawnResponse {
    pub proc_id: String,
    pub pid: u32,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ExecEventPayload {
    proc_id: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecStatusView {
    pub grants: BTreeMap<String, Vec<String>>,
    pub running: Vec<RunningProcInfo>,
    pub recent: Vec<RecentRunInfo>,
}

#[tauri::command]
pub async fn plugin_exec_spawn(
    app: AppHandle,
    state: Session,
    req: ExecSpawnRequest,
    plugin_id: Option<String>,
    worker_token: Option<String>,
) -> Result<ExecSpawnResponse, VaultError> {
    let (vault_root, vault_id) = state.root_and_id().ok_or(VaultError::NoVault)?;
    let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
    validate_args(&req.args).map_err(VaultError::Io)?;
    let (req_prog, req_shell, req_cwd) = (req.program.clone(), req.shell, req.cwd.clone());
    let vr_check = vault_root.clone();
    let (canon_prog, level, cwd) = blocking(move || {
        let (canon_prog, level) =
            resolve_program(&req_prog, &vr_check, req_shell).map_err(VaultError::Io)?;
        let cwd = resolve_cwd(&vr_check, req_cwd.as_deref()).map_err(VaultError::Io)?;
        Ok::<_, VaultError>((canon_prog, level, cwd))
    })
    .await?;
    if let Some(w) = &worker {
        if req.shell || !w.allows_exec(&canon_prog) {
            return Err(VaultError::InvalidPath(
                "program is outside this worker plugin's declared exec permissions".into(),
            ));
        }
    }
    let canon_str = canon_prog.to_string_lossy().into_owned();
    let plugin = match &worker {
        Some(w) => w.plugin_id.clone(),
        None => known_plugin_label(&state, &vault_id, plugin_id.as_deref()),
    };
    let exec_session = state.plugin_exec();

    if !exec_session.can_spawn() {
        return Err(VaultError::Io("too many running plugin processes".into()));
    }
    if exec_session.is_denied(&plugin, &canon_str) {
        return Err(VaultError::Io(
            "running this program was refused for this session".into(),
        ));
    }

    if !is_exec_granted(&state, &vault_id, &plugin, &canon_str) {
        let _guard = EXEC_ASKING.lock().await;
        if !Arc::ptr_eq(&exec_session, &state.plugin_exec()) {
            return Err(VaultError::NoVault);
        }
        if exec_session.is_denied(&plugin, &canon_str) {
            return Err(VaultError::Io(
                "running this program was refused for this session".into(),
            ));
        }
        if !is_exec_granted(&state, &vault_id, &plugin, &canon_str) {
            let msg = exec_dialog_message(&plugin, &canon_prog, &req.args, &cwd, level);
            let title = match level {
                ExecLevel::Program => "Allow running this program?",
                ExecLevel::ShellOrInterpreter => "Allow full computer access?",
            };
            let mut dialog = app
                .dialog()
                .message(msg)
                .title(title)
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::YesNoCancelCustom(
                    ONCE.into(),
                    ALWAYS.into(),
                    NO.into(),
                ));
            if let Some(win) = app.get_webview_window(&state.label) {
                dialog = dialog.parent(&win);
            }
            let answer = blocking(move || answer_of(&dialog.blocking_show_with_result())).await;
            match answer {
                ExecAnswer::No => {
                    exec_session.record_denial(&plugin, &canon_str);
                    return Err(VaultError::Io(format!(
                        "permission to run {} was denied",
                        single_line_display(&canon_str)
                    )));
                }
                ExecAnswer::Once => {}
                ExecAnswer::Always => {
                    {
                        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
                        cfg.plugin_permissions
                            .entry(vault_id.clone())
                            .or_default()
                            .exec
                            .entry(plugin.clone())
                            .or_default()
                            .insert(canon_str.clone());
                    }
                    crate::config::persist(&app, &state.config)
                        .map_err(|e| VaultError::Io(e.to_string()))?;
                }
            }
        }
    }

    let env = build_sanitized_env(req.env.as_ref());
    let timeout = clamp_timeout(req.timeout_ms);
    let (spawn_prog, spawn_args, spawn_cwd, spawn_str) = (
        canon_prog.clone(),
        req.args.clone(),
        cwd.clone(),
        canon_str.clone(),
    );
    let mut child = blocking(move || {
        let mut cmd = Command::new(&spawn_prog);
        cmd.args(&spawn_args)
            .current_dir(&spawn_cwd)
            .env_clear()
            .envs(&env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_process_group(&mut cmd);
        cmd.spawn()
            .map_err(|e| VaultError::Io(format!("failed to start {spawn_str}: {e}")))
    })
    .await?;
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let proc_id = format!(
        "px-{}-{}",
        PROC_SEQ.fetch_add(1, Ordering::Relaxed),
        now_ms()
    );

    let info = RunningProcInfo {
        proc_id: proc_id.clone(),
        plugin_id: plugin,
        program: canon_str,
        args_preview: args_preview(&req.args),
        pid,
        started_at_ms: now_ms(),
        level,
    };
    let (child_arc, killed) = exec_session.register(info, stdin, child);
    let total_out = Arc::new(AtomicU64::new(0));

    let spawn_reader = |stream: Option<Box<dyn Read + Send>>, kind: &'static str| {
        let mut reader = stream?;
        let (app_r, label, pid_s) = (app.clone(), state.label.clone(), proc_id.clone());
        let (out_cnt, c_arc, k_flag) = (
            Arc::clone(&total_out),
            Arc::clone(&child_arc),
            Arc::clone(&killed),
        );
        Some(std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let prev = out_cnt.fetch_add(n as u64, Ordering::SeqCst);
                if prev + n as u64 > MAX_OUTPUT_BYTES as u64 {
                    kill_process_tree(pid, &c_arc, &k_flag);
                    let _ = emit_to_session(
                        &app_r,
                        &label,
                        EXEC_EVENT,
                        ExecEventPayload {
                            proc_id: pid_s,
                            kind: "error",
                            data_base64: None,
                            code: None,
                            message: Some("process output exceeded max size".into()),
                        },
                    );
                    break;
                }
                let _ = emit_to_session(
                    &app_r,
                    &label,
                    EXEC_EVENT,
                    ExecEventPayload {
                        proc_id: pid_s.clone(),
                        kind,
                        data_base64: Some(base64_encode(&buf[..n])),
                        code: None,
                        message: None,
                    },
                );
            }
        }))
    };

    let t_out = spawn_reader(
        stdout.map(|s| Box::new(s) as Box<dyn Read + Send>),
        "stdout",
    );
    let t_err = spawn_reader(
        stderr.map(|s| Box::new(s) as Box<dyn Read + Send>),
        "stderr",
    );

    let (app_w, label_w, proc_w, sess_w) = (
        app.clone(),
        state.label.clone(),
        proc_id.clone(),
        Arc::clone(&exec_session),
    );
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let exit_code = loop {
            if killed.load(Ordering::SeqCst) {
                let code = child_arc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_mut()
                    .and_then(|c| c.wait().ok().and_then(|s| s.code()));
                break code;
            }
            if start.elapsed() >= timeout {
                kill_process_tree(pid, &child_arc, &killed);
                break None;
            }
            let status = child_arc
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .and_then(|c| c.try_wait().ok().flatten());
            if let Some(st) = status {
                break st.code();
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        if let Some(t) = t_out {
            let _ = t.join();
        }
        if let Some(t) = t_err {
            let _ = t.join();
        }
        sess_w.finish(&proc_w, exit_code);
        let _ = emit_to_session(
            &app_w,
            &label_w,
            EXEC_EVENT,
            ExecEventPayload {
                proc_id: proc_w,
                kind: "exit",
                data_base64: None,
                code: exit_code,
                message: None,
            },
        );
    });

    Ok(ExecSpawnResponse { proc_id, pid })
}

#[tauri::command]
pub fn plugin_exec_write_stdin(
    state: Session,
    proc_id: String,
    data_base64: Option<String>,
    close: Option<bool>,
) -> Result<(), VaultError> {
    let bytes = match data_base64 {
        Some(s) => base64_decode(&s).map_err(VaultError::Io)?,
        None => Vec::new(),
    };
    state
        .plugin_exec()
        .write_stdin(&proc_id, &bytes, close.unwrap_or(false))
        .map_err(VaultError::Io)
}

#[tauri::command]
pub fn plugin_exec_kill(state: Session, proc_id: String) -> bool {
    state.plugin_exec().kill(&proc_id)
}

#[tauri::command]
pub fn plugin_exec_stop_plugin(state: Session, plugin_id: String) {
    state.plugin_exec().stop_plugin(&plugin_id);
}

#[tauri::command]
pub fn plugin_exec_status(state: Session) -> Result<ExecStatusView, SettingsError> {
    let vault_id = state
        .active_vault_id()
        .ok_or_else(|| SettingsError::Io("no vault is open".into()))?;
    let grants = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.plugin_permissions
            .get(&vault_id)
            .map(|p| {
                p.exec
                    .iter()
                    .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let exec = state.plugin_exec();
    Ok(ExecStatusView {
        grants,
        running: exec.running_list(),
        recent: exec.recent_list(),
    })
}

#[tauri::command]
pub async fn plugin_exec_revoke(
    app: AppHandle,
    state: Session,
    plugin_id: String,
    program_path: String,
) -> Result<(), SettingsError> {
    blocking(move || {
        let vault_id = state
            .active_vault_id()
            .ok_or_else(|| SettingsError::Io("no vault is open".into()))?;
        state.plugin_exec().stop_matching(&plugin_id, &program_path);
        {
            let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(saved) = cfg.plugin_permissions.get_mut(&vault_id) {
                if let Some(set) = saved.exec.get_mut(&plugin_id) {
                    set.remove(&program_path);
                    if set.is_empty() {
                        saved.exec.remove(&plugin_id);
                    }
                }
            }
        }
        crate::config::persist(&app, &state.config)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_dialog_message_warns_clearly_and_flattens_text() {
        let l3 = exec_dialog_message(
            "git\nID: fake",
            Path::new("/usr/bin/git"),
            &["status".into()],
            Path::new("/vault"),
            ExecLevel::Program,
        );
        assert!(l3.contains("hooks and commands"), "{l3}");
        assert_eq!(l3.matches("\nID: ").count(), 0, "{l3}");

        let l4 = exec_dialog_message(
            "templater",
            Path::new("/bin/sh"),
            &["-c".into(), "echo hi".into()],
            Path::new("/vault"),
            ExecLevel::ShellOrInterpreter,
        );
        assert!(l4.contains("FULL access to your computer"), "{l4}");
    }

    #[test]
    fn base64_decode_round_trips_with_encode() {
        for raw in [b"".as_slice(), b"a", b"ab", b"abc", b"hello world\x00\xff"] {
            let enc = base64_encode(raw);
            assert_eq!(base64_decode(&enc).unwrap(), raw);
        }
        assert!(base64_decode("!!!").is_err());
    }
}
