use std::path::Path;

use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

use crate::{
    cli, cli_server, commands,
    config::{
        self, delete_window_state, load_global, reconcile_legacy_vault_path, save_global,
        should_show_starter, SettingsError,
    },
    nav_policy, new_vault_id, protocol, AppState, VAULT_SCHEME,
};

/// The main entrypoint for the Jasper backend application. Initializes the Tauri builder,
/// registers custom plugins, protocols, state, commands, and starts the event loop.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    config::apply_disable_gpu_from_config();

    let builder = tauri::Builder::default();

    // macOS: the default menu's Quit ends the process without any window
    // close event, skipping every save flush. Swap it for one that closes
    // the windows through their close path (`quit.rs`).
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(crate::quit::app_menu)
        .on_menu_event(|app, event| {
            if event.id() == crate::quit::QUIT_MENU_ID {
                crate::quit::request_quit(app);
            }
        });

    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        // OS file association / "Open with" on Windows/Linux while already
        // running: the file path arrives as argv here. Handled regardless of
        // the CLI toggle (it is an OS integration, not the CLI), and argv that
        // carried openable files is not re-dispatched as a CLI request.
        // `jasper://` deep links (Windows/Linux deliver them as argv too).
        let links = commands::deep_link::deep_links_from_args(&argv);
        if commands::deep_link::handle_os_deep_links(app, &links) {
            return;
        }
        if commands::external_open::handle_os_open_args(app, &argv, Some(Path::new(&cwd))) {
            return;
        }
        handle_second_instance(app, argv, cwd);
    }));

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Self-updater (EH-0010): the plugin's `check()`/`download_and_install()`
        // always minisign-verify against `plugins.updater.pubkey`
        // (tauri.conf.json) before install — see commands/updater.rs.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(AppState::default())
        .plugin(nav_policy::init())
        // Deny device/sensor permissions (camera, microphone, …) in EVERY
        // webview. This is the app-level hook, so it also covers the
        // config-declared `main` window, which the builder-only per-webview
        // hook cannot reach. Without it wry's macOS delegate grants camera and
        // microphone to any script without a prompt — see
        // `nav_policy::permission_response` (CVE-2023-33244).
        .on_permission_request(|_webview, kind| nav_policy::permission_response(kind))
        .register_asynchronous_uri_scheme_protocol(VAULT_SCHEME, protocol::handle_vault_uri)
        // Backstop cleanup for process-lifetime per-window maps: a closed window
        // must drop its stashed floating-subtree (#1) and pending-update handle
        // (#2), which are otherwise never removed and leak for the process run.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                let label = window.label();
                commands::window::forget_floating_subtree(label);
                commands::updater::forget_pending_update(label);
                commands::webviewer::close_all_for_window(window.app_handle(), label);
                commands::window::forget_boot_vault(label);
                commands::plugin_trust::on_prompt_window_destroyed(label);
                commands::plugin_trust::close_prompt_for_owner(window.app_handle(), label);
                let app = window.app_handle();
                if let Some(state) = app.try_state::<AppState>() {
                    state.external_open.lock().unwrap().forget(label);
                    let quit_requested = state.take_quit_requested(label);
                    let group = state.window_group(label);
                    if let Some(session) = state.forget_window(label) {
                        // Pop-outs of this vault have nothing to show any more.
                        for l in group.iter().filter(|l| *l != label) {
                            if let Some(w) = app.get_webview_window(l) {
                                let _ = w.close();
                            }
                        }
                        // Other top-level windows still open = the user closed
                        // just this vault; none left = the app is exiting.
                        let others = app.webview_windows().keys().any(|l| {
                            l != label
                                && !l.starts_with("floating-")
                                && !l.starts_with("plugin-trust-")
                        });
                        let quitting = crate::quit::keeps_vault_open(
                            state.exiting.load(std::sync::atomic::Ordering::Relaxed),
                            others,
                            quit_requested,
                        );
                        // The teardown (flushes behind the mutation
                        // watchdog, the worker join) is queued, not run here.
                        // Quitting: the process ends once this handler
                        // returns, so it has to finish first, on this thread.
                        // Otherwise the window just closed and the app lives
                        // on: never make the main thread wait for it. Either
                        // way the next lifecycle operation drains the queue
                        // before its own body.
                        state.lifecycle.queue_retire(session, quitting);
                        if quitting {
                            commands::registry::helpers::drain_retiring(app);
                        } else {
                            let app = app.clone();
                            let spawned = std::thread::Builder::new()
                                .name("jasper-retire".into())
                                .spawn(move || commands::registry::helpers::drain_retiring(&app));
                            if let Err(e) = spawned {
                                eprintln!("[retire] no thread, tearing down inline: {e:?}");
                                commands::registry::helpers::drain_retiring(window.app_handle());
                            }
                        }
                    }
                }
            }
            // OS file/folder drop: allowlist the delivered paths so
            // `import_dropped_path` only ever reads what the user dropped.
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                commands::folder_import::record_dropped(paths);
            }
        })
        .setup(|app| {
            if let Err(e) = startup_reconcile(app.handle()) {
                eprintln!("[startup] config reconcile failed: {e:?}");
            }
            // EH-0006: the default "main" window ships `visible: false` (see
            // tauri.conf.json) precisely so this branch decides, once, which
            // window the user actually sees on cold start — never both.
            // Cold-start vault reopen shares this branch: the `else` arm shows
            // "main", then `reopen_vaults_on_cold_start` hands it the newest
            // open vault and spawns a window for each other one.
            // Windows/Linux file-association cold start: the file arrives as
            // argv. Show the full main window for it instead of the starter.
            let argv: Vec<String> = std::env::args().collect();
            let cwd = std::env::current_dir().ok();
            let no_vault =
                is_no_vault_launch(&argv, std::env::var("JASPER_NO_VAULT").ok().as_deref());
            if let Some(state) = app.try_state::<AppState>() {
                state
                    .no_vault_mode
                    .store(no_vault, std::sync::atomic::Ordering::Relaxed);
            }
            let external_files =
                crate::external_open::openable_files_from_args(&argv, cwd.as_deref());
            let deep_links = commands::deep_link::deep_links_from_args(&argv);
            let show_starter = !no_vault
                && external_files.is_empty()
                && deep_links.is_empty()
                && app
                    .try_state::<AppState>()
                    .map(|s| should_show_starter(&s.config.lock().unwrap()))
                    .unwrap_or(false);
            if show_starter {
                spawn_starter_window(app.handle());
            } else if let Some(main) = app.get_webview_window("main") {
                commands::startup::enlarge_window_to_screen(&main);
                let _ = main.show();
                if !no_vault {
                    reopen_vaults_on_cold_start(app.handle());
                }
            }
            let cli_enabled = app
                .try_state::<AppState>()
                .map(|s| s.config.lock().unwrap().cli)
                .unwrap_or(false);
            sync_cli_daemon(app.handle(), cli_enabled);
            if !deep_links.is_empty() {
                // Queued until main's frontend drains it on boot.
                commands::deep_link::handle_os_deep_links(app.handle(), &deep_links);
            }
            if !external_files.is_empty() {
                // Queued until main's frontend drains it on boot.
                commands::external_open::handle_os_open(app.handle(), external_files);
            } else if cli_enabled && deep_links.is_empty() {
                dispatch_own_argv_on_cold_start(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::set_vault,
            commands::read_vault_tree,
            commands::read_file,
            commands::get_file_stat,
            commands::list_dir,
            commands::get_vault_fs_info,
            commands::write_file,
            commands::create_note,
            commands::create_attachment,
            commands::create_folder,
            commands::rename_entry,
            commands::delete_entry,
            commands::read_file_binary,
            commands::write_file_binary,
            commands::render_markdown,
            commands::parse_live_preview,
            commands::render_markdown_fragment,
            commands::get_settings,
            commands::set_settings,
            commands::get_vault_config,
            commands::set_vault_config,
            commands::save_vault_config,
            commands::get_default_hotkeys,
            commands::get_hotkeys,
            commands::set_hotkeys,
            commands::save_hotkeys,
            commands::get_workspace,
            commands::set_workspace,
            commands::save_workspace,
            commands::load_types_config,
            commands::set_types_config,
            commands::save_types_config,
            #[cfg(feature = "sync")]
            commands::save_sync_session,
            #[cfg(feature = "sync")]
            commands::get_sync_session,
            commands::search_vault,
            commands::resolve_wikilink,
            commands::get_backlinks,
            commands::get_file_times,
            commands::get_unlinked_mentions,
            commands::overlay_draft_links,
            commands::clear_draft_overlays,
            commands::get_graph_edges,
            commands::get_file_metadata,
            commands::get_file_tags,
            commands::get_vault_metadata_snapshot,
            commands::get_file_cached_metadata,
            commands::rename_tag,
            commands::add_vault,
            commands::inspect_vault_target,
            commands::create_vault,
            commands::remove_vault,
            commands::list_vaults,
            commands::open_external_file,
            commands::handle_deep_link,
            commands::confirm_deep_link_write,
            commands::open_vault,
            commands::close_vault,
            commands::get_resource_prefix,
            commands::set_cli_enabled,
            commands::open_floating_leaf,
            commands::take_floating_subtree,
            commands::list_plugins,
            commands::get_core_plugins,
            commands::get_all_properties,
            commands::get_bookmarks,
            commands::set_bookmarks,
            commands::list_css_snippets,
            commands::read_css_snippet,
            commands::set_css_snippet_enabled,
            commands::open_snippets_folder,
            commands::get_file_recovery_settings,
            commands::set_file_recovery_settings,
            commands::list_recovery_files,
            commands::list_file_snapshots,
            commands::read_file_snapshot,
            commands::restore_file_snapshot,
            commands::clear_file_recovery,
            commands::set_core_plugins,
            commands::get_community_plugins,
            commands::set_community_plugins,
            commands::read_plugin_file,
            commands::read_plugin_data,
            commands::write_plugin_data,
            commands::uninstall_plugin,
            commands::install_plugin,
            commands::is_plugin_trusted,
            commands::plugin_trust_status,
            commands::list_plugin_statuses,
            commands::read_trusted_plugin_main,
            commands::trust_plugin,
            commands::get_plugin_trust_prompt,
            commands::ready_plugin_trust_prompt,
            commands::resolve_plugin_trust_prompt,
            commands::revoke_plugin_trust,
            commands::plugin_request_url,
            commands::plugin_request_url_stream,
            commands::plugin_abort_http_stream,
            commands::plugin_connections,
            commands::plugin_block_host,
            commands::plugin_unblock_host,
            commands::plugin_revoke_connection,
            commands::plugin_set_ask_new_hosts,
            commands::plugin_exec_spawn,
            commands::plugin_exec_write_stdin,
            commands::plugin_exec_kill,
            commands::plugin_exec_stop_plugin,
            commands::plugin_exec_status,
            commands::plugin_exec_revoke,
            commands::plugin_fs_pick_file,
            commands::plugin_fs_pick_directory,
            commands::plugin_fs_handle_read,
            commands::plugin_fs_handle_write,
            commands::plugin_fs_handle_list,
            commands::plugin_fs_handle_revoke,
            commands::plugin_mint_worker_token,
            commands::plugin_revoke_worker_token,
            commands::list_themes,
            commands::read_theme_css,
            commands::trust_theme,
            commands::open_themes_folder,
            commands::detect_obsidian_vault,
            commands::preview_obsidian_import,
            commands::import_obsidian_config,
            commands::query_base,
            commands::set_frontmatter_property,
            commands::list_system_fonts,
            commands::keychain_list,
            commands::keychain_set,
            commands::keychain_delete,
            commands::plugin_secrets_load,
            commands::plugin_secret_set,
            commands::plugin_catalog_list,
            commands::plugin_catalog_install,
            commands::plugin_catalog_check_updates,
            commands::plugin_catalog_flagged,
            commands::check_for_update,
            commands::get_autostart,
            commands::set_autostart,
            commands::install_update,
            commands::sync_capabilities,
            #[cfg(feature = "sync")]
            commands::sync_status,
            #[cfg(feature = "sync")]
            commands::sync_config,
            #[cfg(feature = "sync")]
            commands::sync_preview,
            #[cfg(feature = "sync")]
            commands::sync_connect,
            #[cfg(feature = "sync")]
            commands::sync_disconnect,
            #[cfg(feature = "sync")]
            commands::sync_set_config,
            #[cfg(feature = "sync")]
            commands::sync_reset_state,
            #[cfg(feature = "sync")]
            commands::sync_pause,
            #[cfg(feature = "sync")]
            commands::sync_resume,
            #[cfg(feature = "sync")]
            commands::sync_now,
            #[cfg(feature = "sync")]
            commands::sync_deleted,
            #[cfg(feature = "sync")]
            commands::sync_history,
            #[cfg(feature = "sync")]
            commands::sync_read_version,
            #[cfg(feature = "sync")]
            commands::sync_diff,
            #[cfg(feature = "sync")]
            commands::sync_restore,
            #[cfg(feature = "sync")]
            commands::sync_restore_deleted,
            commands::expand_template,
            commands::merge_template_frontmatter,
            commands::list_template_files,
            commands::resolve_periodic_note,
            commands::open_or_create_periodic_note,
            commands::navigate_periodic_note,
            commands::list_periodic_notes,
            commands::set_locale_first_day,
            cli_server::register_cli,
            cli_server::take_pending_cli_events,
            commands::get_index_status,
            commands::get_startup_snapshot,
            commands::get_startup_flags,
            commands::promote_starter_window,
            commands::import_dropped_path,
            commands::import_formats,
            commands::import_pick_source,
            commands::import_run,
            commands::import_cancel,
            commands::transfer_list_export_formats,
            commands::transfer_pick_export_destination,
            commands::transfer_run_export,
            commands::transfer_cancel_export,
            commands::transfer_reveal_output,
            commands::transfer_save_text_export,
            commands::open_vault_window,
            commands::take_window_boot_vault,
            commands::merge_notes,
            commands::paste_html_to_markdown,
            commands::extract_note_section,
            commands::publish_get_config,
            commands::publish_pick_output_dir,
            commands::publish_create_site,
            commands::publish_update_site,
            commands::publish_delete_site,
            commands::publish_set_active_site,
            commands::publish_set_filters,
            commands::publish_save_options,
            commands::publish_scan_changes,
            commands::publish_find_linked,
            commands::publish_apply_changes,
            commands::publish_cancel,
            commands::publish_compare_file,
            commands::publish_restore_file,
            commands::publish_start_preview,
            commands::publish_stop_preview,
            commands::publish_preview_status,
            commands::publish_open_preview,
            commands::publish_open_output_folder,
            commands::genui_render,
            commands::genui_system_prompt,
            commands::webviewer_ensure,
            commands::webviewer_navigate,
            commands::webviewer_set_bounds,
            commands::webviewer_set_visible,
            commands::webviewer_close,
            commands::webviewer_nav_action,
            commands::webviewer_set_zoom,
            commands::webviewer_clear_data,
            commands::webviewer_open_external,
            commands::webviewer_fetch_reader
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // Windows destroyed after this keep their vault's `open` flag.
            if let tauri::RunEvent::ExitRequested { .. } = &_event {
                if let Some(state) = _app.try_state::<AppState>() {
                    state
                        .exiting
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            // macOS delivers Finder double-click / "Open With" / `open -a` of
            // an associated file as an Apple Event, not argv.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &_event {
                commands::external_open::handle_opened_urls(_app, urls);
                commands::deep_link::handle_opened_urls(_app, urls);
            }
        });
}

/// Spawn the singleton Starter Window (EH-0006): a small, non-resizable
/// vault picker/creator shown instead of the full "main" window when
/// [`should_show_starter`] is true. Reuses the existing frontend (loads
/// `index.html` exactly like "main") — with no vault open, `file_tree.js`'s
/// "No vault open" placeholder already drives the pick-or-create flow via
/// `selectVault()`; no separate picker page exists or is needed.
///
/// Guards against a duplicate spawn (the "starter" label already existing)
/// even though `.setup()` only runs once per process, in case a future
/// caller re-enters this path.
fn spawn_starter_window(app: &AppHandle) {
    if app.get_webview_window("starter").is_some() {
        return;
    }
    let result = WebviewWindowBuilder::new(app, "starter", WebviewUrl::App("index.html".into()))
        .title("Jasper")
        .inner_size(1440.0, 900.0)
        .resizable(true)
        .center()
        .build();
    match result {
        Ok(win) => commands::startup::enlarge_window_to_screen(&win),
        Err(e) => eprintln!("[startup] failed to spawn starter window: {e:?}"),
    }
}

fn handle_second_instance<R: Runtime>(app: &tauri::AppHandle<R>, argv: Vec<String>, cwd: String) {
    use cli_server::AppEmitter;
    #[cfg(desktop)]
    {
        use tauri::Manager as _;
        let target = commands::external_open::primary_window_label(app);
        if let Some(win) = app.get_webview_window(&target) {
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let cfg = state.config.lock().unwrap().clone();
    // Respect the "Command line interface" toggle here too — otherwise
    // disabling it in Settings only stops the socket daemon, not a re-launch
    // of the app itself reaching this callback with CLI-style args. The
    // window-focus behavior above still applies to any second launch
    // (double-click, `open -a Jasper`, ...), just not the argv dispatch.
    if !cfg.cli {
        return;
    }
    let active_id = commands::external_open::primary_vault_id(app);
    let request = cli::parse_cli_args(&argv, false);
    let outcome = cli::dispatch_request(&cfg, &request, &cwd, active_id.as_deref());
    match outcome {
        cli::DispatchOutcome::Events(events) => {
            let emitter = AppEmitter::new(app.clone());
            for (name, payload) in &events {
                cli::CliEmitter::emit(&emitter, name, payload);
            }
        }
        // No stdout/stderr channel back to the launching process for a
        // second-instance re-launch (unlike the socket daemon's reply line) —
        // nothing else to surface.
        cli::DispatchOutcome::Message(_) => {}
        // A relaunch `jasper append ...` still applies; there is no reply
        // channel, so the result only goes to stderr.
        cli::DispatchOutcome::Op(op) => {
            // Not on this callback's thread (the main thread on Windows): the
            // op queues a file mutation and can wait out the 60 s watchdog.
            let app = app.clone();
            std::thread::spawn(move || {
                eprintln!("[cli] {}", crate::cli_server::ops_exec::run_op(&app, op));
            });
        }
    }
}

/// Resolve this process's OWN command-line arguments as a CLI request on a
/// cold start, i.e. when no other Jasper instance was already running to
/// hand them to via [`handle_second_instance`]. The resolved events are
/// stashed in `AppState::pending_cli_events` rather than emitted immediately:
/// at this point in `.setup()` the webview hasn't necessarily loaded its JS
/// and registered a `cli://...` listener yet, so a live `emit` here would
/// race that load and be silently dropped. The frontend pulls this once,
/// early in its own startup, via `cli_server::take_pending_cli_events`.
fn dispatch_own_argv_on_cold_start(app: &AppHandle) {
    // #21: macOS Finder cold-starts pass a `-psn_0_<n>` process-serial-number
    // argument (and other launchers may inject `-`-prefixed junk);
    // `parse_cli_args` would treat it as a bare command id and queue a spurious
    // `cli://command` event. Drop `-`-prefixed tokens, keeping argv[0] (the
    // binary path).
    let argv: Vec<String> = std::env::args()
        .enumerate()
        .filter(|(i, a)| *i == 0 || !a.starts_with('-'))
        .map(|(_, a)| a)
        .collect();
    // Only a real invocation (more than just the binary path) is worth
    // resolving; a bare double-click/launcher-icon start has nothing to do.
    if argv.len() < 2 {
        return;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let cfg = state.config.lock().unwrap().clone();
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let request = cli::parse_cli_args(&argv, false);
    // Nothing is open yet on a cold start, so `active_id` is always `None`.
    if let cli::DispatchOutcome::Events(events) = cli::dispatch_request(&cfg, &request, &cwd, None)
    {
        state.pending_cli_events.lock().unwrap().extend(events);
    }
}

fn startup_reconcile(app: &AppHandle) -> Result<(), SettingsError> {
    let mut cfg = load_global(app)?;
    let mut stale = config::prune_missing(&mut cfg);
    // Temporary "open file from outside the vault" entries never survive a
    // restart (normally removed on teardown; this catches a crash/force-quit).
    stale.extend(config::prune_temporary(&mut cfg));
    for id in &stale {
        let _ = delete_window_state(app, id);
        crate::commands::startup::delete_snapshot(app, id);
    }
    let install_dir = commands::registry::helpers::app_install_dir();
    let reconciled = reconcile_legacy_vault_path(&mut cfg, install_dir.as_deref(), new_vault_id);
    if !stale.is_empty() {
        eprintln!(
            "[startup] pruned {} stale vault(s): {:?}",
            stale.len(),
            stale
        );
    }
    if reconciled || !stale.is_empty() {
        save_global(app, &cfg)?;
    }
    if let Some(state) = app.try_state::<AppState>() {
        *state.config.lock().unwrap() = cfg;
    }
    Ok(())
}

/// Cold-start reopen (Obsidian's model): every vault still flagged `open`
/// from the last run gets its own window. The most recently used one goes to
/// "main" (handed off via `take_window_boot_vault`, so the frontend does not
/// guess); the rest each get a new window. Each window opens its vault into
/// its own session, so the reopened vaults never share identity state.
fn reopen_vaults_on_cold_start(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let ordered = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        reopen_order(&cfg)
    };
    let Some((first, rest)) = ordered.split_first() else {
        return;
    };
    commands::window::set_boot_vault("main", first);
    for id in rest {
        if let Err(e) = commands::window::spawn_vault_window(app, id) {
            eprintln!("[startup] reopen of vault {id} failed: {e:?}");
        }
    }
}

/// Vaults due for reopen, most recently used first. Temporary vaults never
/// reopen (startup prunes them; this is the belt to that brace).
pub(crate) fn reopen_order(cfg: &config::GlobalConfig) -> Vec<String> {
    let mut due: Vec<(String, u64)> = crate::vaults_due_for_reopen(cfg)
        .into_iter()
        .filter_map(|id| {
            let e = cfg.vaults.get(&id)?;
            (!e.temporary).then_some((id, e.ts))
        })
        .collect();
    due.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    due.into_iter().map(|(id, _)| id).collect()
}

/// True when launched with `--no-vault` or `JASPER_NO_VAULT=1`/`true`.
pub(crate) fn is_no_vault_launch(argv: &[String], env_val: Option<&str>) -> bool {
    if argv.iter().any(|a| a == "--no-vault") {
        return true;
    }
    matches!(
        env_val.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true")
    )
}

pub(crate) fn sync_cli_daemon(app: &AppHandle, want_enabled: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let mut guard = state.cli_daemon.lock().unwrap();
    if want_enabled && guard.is_none() {
        match cli_server::CliDaemon::spawn(app.clone()) {
            Ok(daemon) => {
                *guard = Some(daemon);
                eprintln!("[cli] daemon spawned");
            }
            Err(e) => eprintln!("[cli] daemon spawn failed: {e}"),
        }
    } else if !want_enabled && guard.take().is_some() {
        eprintln!("[cli] daemon stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::{is_no_vault_launch, reopen_order};
    use crate::{GlobalConfig, VaultEntry};

    #[test]
    fn reopen_order_is_newest_first_and_skips_closed_and_temporary() {
        let mut cfg = GlobalConfig::default();
        for (id, ts, open, temporary) in [
            ("old", 1, true, false),
            ("new", 9, true, false),
            ("closed", 20, false, false),
            ("temp", 30, true, true),
        ] {
            cfg.vaults.insert(
                id.into(),
                VaultEntry {
                    path: format!("/v/{id}"),
                    ts,
                    open,
                    temporary,
                },
            );
        }
        assert_eq!(reopen_order(&cfg), vec!["new", "old"]);
    }

    #[test]
    fn no_vault_launch_detects_flag_and_env() {
        let bare = vec!["jasper".to_string()];
        assert!(!is_no_vault_launch(&bare, None));
        assert!(!is_no_vault_launch(&bare, Some("0")));
        assert!(!is_no_vault_launch(&bare, Some("false")));
        assert!(is_no_vault_launch(&bare, Some("1")));
        assert!(is_no_vault_launch(&bare, Some("TRUE")));
        let flagged = vec!["jasper".to_string(), "--no-vault".to_string()];
        assert!(is_no_vault_launch(&flagged, None));
    }
}
