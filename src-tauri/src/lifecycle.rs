use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

use crate::{
    cli, cli_server, commands,
    config::{
        self, delete_window_state, load_global, save_global, should_show_starter, SettingsError,
    },
    nav_policy, protocol, AppState, VAULT_SCHEME,
};

/// The main entrypoint for the Jasper backend application. Initializes the Tauri builder,
/// registers custom plugins, protocols, state, commands, and starts the event loop.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();

    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        handle_second_instance(app, argv, cwd);
    }));

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Self-updater (EH-0010): the plugin's `check()`/`download_and_install()`
        // always minisign-verify against `plugins.updater.pubkey`
        // (tauri.conf.json) before install — see commands/updater.rs.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .plugin(nav_policy::init())
        .register_uri_scheme_protocol(VAULT_SCHEME, protocol::handle_vault_uri)
        // Backstop cleanup for process-lifetime per-window maps: a closed window
        // must drop its stashed floating-subtree (#1) and pending-update handle
        // (#2), which are otherwise never removed and leak for the process run.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                let label = window.label();
                commands::window::forget_floating_subtree(label);
                commands::updater::forget_pending_update(label);
            }
        })
        .setup(|app| {
            if let Err(e) = startup_reconcile(app.handle()) {
                eprintln!("[startup] config reconcile failed: {e:?}");
            }
            // EH-0006: the default "main" window ships `visible: false` (see
            // tauri.conf.json) precisely so this branch decides, once, which
            // window the user actually sees on cold start — never both.
            // EH-0005 (cold-start vault reopen) shares this branch: it will
            // extend the `else` arm to reopen `vaults_due_for_reopen` before
            // showing "main".
            let show_starter = app
                .try_state::<AppState>()
                .map(|s| should_show_starter(&s.config.lock().unwrap()))
                .unwrap_or(false);
            if show_starter {
                spawn_starter_window(app.handle());
            } else if let Some(main) = app.get_webview_window("main") {
                let _ = main.show();
            }
            let cli_enabled = app
                .try_state::<AppState>()
                .map(|s| s.config.lock().unwrap().cli)
                .unwrap_or(false);
            sync_cli_daemon(app.handle(), cli_enabled);
            if cli_enabled {
                dispatch_own_argv_on_cold_start(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::set_vault,
            commands::read_vault_tree,
            commands::read_file,
            commands::get_file_stat,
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
            commands::overlay_draft_links,
            commands::clear_draft_overlays,
            commands::get_graph_edges,
            commands::get_file_metadata,
            commands::get_file_tags,
            commands::add_vault,
            commands::create_vault,
            commands::remove_vault,
            commands::list_vaults,
            commands::open_vault,
            commands::close_vault,
            commands::get_resource_prefix,
            commands::set_cli_enabled,
            commands::open_floating_leaf,
            commands::take_floating_subtree,
            commands::list_plugins,
            commands::get_core_plugins,
            commands::set_core_plugins,
            commands::get_community_plugins,
            commands::set_community_plugins,
            commands::read_plugin_file,
            commands::read_plugin_data,
            commands::write_plugin_data,
            commands::uninstall_plugin,
            commands::install_plugin,
            commands::is_plugin_trusted,
            commands::trust_plugin,
            commands::revoke_plugin_trust,
            commands::plugin_request_url,
            commands::list_themes,
            commands::read_theme_css,
            commands::open_themes_folder,
            commands::detect_obsidian_vault,
            commands::preview_obsidian_import,
            commands::import_obsidian_config,
            commands::query_base,
            commands::list_system_fonts,
            commands::check_for_update,
            commands::install_update,
            commands::expand_template,
            commands::list_template_files,
            cli_server::register_cli,
            cli_server::take_pending_cli_events
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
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
        .inner_size(800.0, 650.0)
        .resizable(false)
        .center()
        .build();
    if let Err(e) = result {
        eprintln!("[startup] failed to spawn starter window: {e:?}");
    }
}

fn handle_second_instance<R: Runtime>(app: &tauri::AppHandle<R>, argv: Vec<String>, cwd: String) {
    use cli_server::AppEmitter;
    #[cfg(desktop)]
    {
        use tauri::Manager as _;
        if let Some(win) = app.get_webview_window("main") {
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
    let active_id = state.active_vault_id();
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
    let stale = config::prune_missing(&mut cfg);
    for id in &stale {
        let _ = delete_window_state(app, id);
    }
    if !stale.is_empty() {
        eprintln!(
            "[startup] pruned {} stale vault(s): {:?}",
            stale.len(),
            stale
        );
        save_global(app, &cfg)?;
    }
    if let Some(state) = app.try_state::<AppState>() {
        *state.config.lock().unwrap() = cfg;
    }
    Ok(())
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
