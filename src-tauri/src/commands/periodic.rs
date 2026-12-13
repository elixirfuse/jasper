//! Tauri command handlers for Periodic Notes (daily, weekly, monthly, quarterly).

use std::path::Path;
use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::State;

use crate::session::{Session, VaultSession};

use super::helpers::{record_write, run_mutation, with_root};
use crate::commands::templates::engine::{substitute_template_vars_for_date, template_config};
use crate::periodic_notes::{
    find_adjacent_existing, list_existing_notes, now_local_date_hms, parse_periodic_date,
    resolve_rel_path, CivilDate, Period, PeriodicNotesConfig,
};
use crate::{fsio, security, AppState, VaultError};

/// Resolved periodic note identity + existence check.
#[derive(Debug, Serialize)]
pub struct PeriodicResolveResult {
    pub period: String,
    pub date: String,
    pub rel_path: String,
    pub title: String,
    pub exists: bool,
}

/// Result of opening or creating a periodic note.
#[derive(Debug, Serialize)]
pub struct PeriodicOpenResult {
    pub period: String,
    pub date: String,
    pub rel_path: String,
    pub title: String,
    pub created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_warning: Option<String>,
}

/// Listing entry for an existing periodic note.
#[derive(Debug, Serialize)]
pub struct PeriodicListEntry {
    pub date: String,
    pub rel_path: String,
    pub title: String,
}

pub(crate) fn first_day_from_state(app: &AppState) -> u32 {
    let setting = app
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .first_day_of_week
        .clone();
    let hint = app.locale_first_day.load(Ordering::Relaxed);
    resolve_first_day(&setting, hint)
}

/// An explicit setting wins; `auto` uses the webview's locale hint when one
/// was reported, else Monday (ISO).
fn resolve_first_day(setting: &str, locale_hint: u32) -> u32 {
    match setting {
        "auto" if locale_hint <= 6 => locale_hint,
        s => crate::periodic_notes::first_day_from_str(s),
    }
}

/// Record the first weekday the webview resolved for `auto` (0=Sun..6=Sat).
/// Locale data lives in the webview (`Intl.Locale` week info); without this
/// the CLI and Rust-side note names would always use Monday.
#[tauri::command]
pub fn set_locale_first_day(day: u32, app: State<AppState>) -> Result<(), VaultError> {
    if day > 6 {
        return Err(VaultError::InvalidPath(format!("invalid weekday: {day}")));
    }
    app.locale_first_day.store(day, Ordering::Relaxed);
    Ok(())
}

pub(crate) fn periodic_config_from_state(state: &VaultSession) -> PeriodicNotesConfig {
    let guard = state
        .active_vault_config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    PeriodicNotesConfig::from_vault_config(&guard)
}

fn parse_period(s: &str) -> Result<Period, VaultError> {
    Period::parse(s)
        .ok_or_else(|| VaultError::InvalidPath(format!("unknown periodic cadence: {s}")))
}

fn parse_target_date(date: Option<String>) -> Result<CivilDate, VaultError> {
    match date {
        Some(s) if !s.trim().is_empty() => CivilDate::parse_iso(&s)
            .ok_or_else(|| VaultError::InvalidPath(format!("invalid ISO date: {s}"))),
        _ => Ok(now_local_date_hms().0),
    }
}

fn parse_target_hms(time: Option<String>) -> (u32, u32, u32) {
    if let Some(s) = time {
        let parts: Vec<&str> = s.trim().split(':').collect();
        if parts.len() >= 2 {
            if let (Ok(h), Ok(m)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
                let sec = parts
                    .get(2)
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                if h < 24 && m < 60 && sec < 60 {
                    return (h, m, sec);
                }
            }
        }
    }
    now_local_date_hms().1
}

/// Ancestor folder paths (shallowest first) for `rel_path`.
pub(crate) fn ancestor_folders(rel_path: &str) -> Vec<String> {
    let mut dirs = Vec::new();
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() <= 1 {
        return dirs;
    }
    let mut acc = String::new();
    for seg in &parts[..parts.len() - 1] {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        dirs.push(acc.clone());
    }
    dirs
}

/// Ensure all parent folders of `rel_path` exist inside `root` safely.
pub(crate) fn ensure_ancestor_folders(root: &Path, rel_path: &str) -> Result<(), VaultError> {
    for dir in ancestor_folders(rel_path) {
        match fsio::create_folder_at(root, &dir) {
            Ok(_) | Err(VaultError::AlreadyExists) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Resolve the vault-relative path and existence of a periodic note without writing.
#[tauri::command]
pub async fn resolve_periodic_note(
    period: String,
    date: Option<String>,
    app: State<'_, AppState>,
    state: Session,
) -> Result<PeriodicResolveResult, VaultError> {
    let first_day = first_day_from_state(&app);
    // The existence check touches the vault: off the main thread.
    crate::commands::helpers::blocking(move || {
        let p = parse_period(&period)?;
        let target = parse_target_date(date)?;
        let all_cfg = periodic_config_from_state(&state);
        let cfg = all_cfg.for_period(p);
        let (rel_path, title) = resolve_rel_path(cfg, p, target, first_day)?;
        let exists = with_root(&state, |root| {
            Ok(security::resolve_in_vault(root, &rel_path).is_ok_and(|abs| abs.is_file()))
        })?;
        Ok(PeriodicResolveResult {
            period: p.as_str().to_owned(),
            date: target.to_iso(),
            rel_path,
            title,
            exists,
        })
    })
    .await
}

/// Open an existing periodic note or create it (creating folders and expanding its template).
#[tauri::command]
pub async fn open_or_create_periodic_note(
    period: String,
    date: Option<String>,
    time: Option<String>,
    app: State<'_, AppState>,
    state: Session,
) -> Result<PeriodicOpenResult, VaultError> {
    let first_day = first_day_from_state(&app);
    crate::commands::helpers::blocking(move || {
        let p = parse_period(&period)?;
        let target = parse_target_date(date)?;
        let hms = parse_target_hms(time);
        let all_cfg = periodic_config_from_state(&state);
        let cfg = all_cfg.for_period(p).clone();
        let (rel_path, title) = resolve_rel_path(&cfg, p, target, first_day)?;
        // One identity read for the whole command: the create and the reindex
        // after it must be the same vault even if the window switches.
        let stamp = super::helpers::VaultStamp::capture(&state).ok_or(VaultError::NoVault)?;
        let root = stamp.root.clone();

        match security::resolve_in_vault(&root, &rel_path) {
            Ok(abs) if abs.is_file() => {
                return Ok(PeriodicOpenResult {
                    period: p.as_str().to_owned(),
                    date: target.to_iso(),
                    rel_path,
                    title,
                    created: false,
                    template_warning: None,
                });
            }
            Ok(abs) if abs.exists() => return Err(VaultError::AlreadyExists),
            Err(VaultError::OutsideVault) => return Err(VaultError::OutsideVault),
            Err(VaultError::InvalidPath(msg)) => return Err(VaultError::InvalidPath(msg)),
            _ => {}
        }

        let mut template_warning = None;
        let contents = if cfg.template.is_empty() {
            String::new()
        } else {
            match fsio::read_file_at(&root, &cfg.template) {
                Ok(raw) => {
                    let (_tpl_folder, date_fmt, time_fmt) = template_config(&state);
                    substitute_template_vars_for_date(
                        &raw, &title, target, hms, &date_fmt, &time_fmt, first_day,
                    )
                }
                Err(_) => {
                    template_warning = Some(cfg.template.clone());
                    String::new()
                }
            }
        };

        for dir in ancestor_folders(&rel_path) {
            record_write(&state, &dir);
        }
        record_write(&state, &rel_path);

        let root_for_op = root.clone();
        let rel_for_op = rel_path.clone();
        let create_res = run_mutation(&state, move || {
            ensure_ancestor_folders(&root_for_op, &rel_for_op)?;
            fsio::create_note_at(&root_for_op, &rel_for_op, &contents, None)
        });

        match create_res {
            Ok(_) => {
                super::fs::reindex_written(&state, &stamp, &rel_path);
                Ok(PeriodicOpenResult {
                    period: p.as_str().to_owned(),
                    date: target.to_iso(),
                    rel_path,
                    title,
                    created: true,
                    template_warning,
                })
            }
            Err(VaultError::AlreadyExists)
                if security::resolve_in_vault(&root, &rel_path).is_ok_and(|abs| abs.is_file()) =>
            {
                Ok(PeriodicOpenResult {
                    period: p.as_str().to_owned(),
                    date: target.to_iso(),
                    rel_path,
                    title,
                    created: false,
                    template_warning: None,
                })
            }
            Err(e) => Err(e),
        }
    })
    .await
}

/// Navigate to the previous or next periodic note from `current_rel`.
#[tauri::command]
pub async fn navigate_periodic_note(
    period: String,
    current_rel: String,
    direction: String,
    existing_only: bool,
    app: State<'_, AppState>,
    state: Session,
) -> Result<Option<String>, VaultError> {
    let first_day = first_day_from_state(&app);
    crate::commands::helpers::blocking(move || {
        let forward = match direction.trim().to_ascii_lowercase().as_str() {
            "next" => true,
            "prev" | "previous" => false,
            _ => {
                return Err(VaultError::InvalidPath(format!(
                    "invalid navigation direction: {direction}"
                )))
            }
        };
        let period_opt = if period.trim().eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(parse_period(&period)?)
        };
        let all_cfg = periodic_config_from_state(&state);

        with_root(&state, |root| {
            if existing_only {
                return Ok(find_adjacent_existing(
                    root,
                    &all_cfg,
                    period_opt,
                    &current_rel,
                    forward,
                    first_day,
                ));
            }
            let detected = match period_opt {
                Some(p) => parse_periodic_date(&current_rel, all_cfg.for_period(p), p, first_day)
                    .map(|d| (p, d)),
                None => Period::all()
                    .into_iter()
                    .filter(|&p| all_cfg.for_period(p).enabled)
                    .find_map(|p| {
                        parse_periodic_date(&current_rel, all_cfg.for_period(p), p, first_day)
                            .map(|d| (p, d))
                    }),
            };
            let Some((p, date)) = detected else {
                return Ok(None);
            };
            let stepped = date.step(p, if forward { 1 } else { -1 });
            let (rel, _) = resolve_rel_path(all_cfg.for_period(p), p, stepped, first_day)?;
            Ok(Some(rel))
        })
    })
    .await
}

/// List all existing periodic notes for a cadence, newest first.
#[tauri::command]
pub async fn list_periodic_notes(
    period: String,
    app: State<'_, AppState>,
    state: Session,
) -> Result<Vec<PeriodicListEntry>, VaultError> {
    let first_day = first_day_from_state(&app);
    crate::commands::helpers::blocking(move || {
        let p = parse_period(&period)?;
        let all_cfg = periodic_config_from_state(&state);
        let cfg = all_cfg.for_period(p);
        with_root(&state, |root| {
            Ok(list_existing_notes(root, cfg, p, first_day)
                .into_iter()
                .map(|(date, rel_path, title)| PeriodicListEntry {
                    date: date.to_iso(),
                    rel_path,
                    title,
                })
                .collect())
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::resolve_first_day;

    #[test]
    fn explicit_setting_beats_locale_hint() {
        assert_eq!(resolve_first_day("sunday", 1), 0);
        assert_eq!(resolve_first_day("monday", 0), 1);
        assert_eq!(resolve_first_day("saturday", 0), 6);
    }

    #[test]
    fn auto_uses_hint_else_monday() {
        assert_eq!(resolve_first_day("auto", 0), 0);
        assert_eq!(resolve_first_day("auto", 5), 5);
        assert_eq!(resolve_first_day("auto", u32::MAX), 1);
    }
}
