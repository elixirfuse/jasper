//! Execution helpers and tests for periodic CLI verbs (`daily:*`, `weekly:*`,
//! `monthly:*`, `quarterly:*`).

use std::collections::BTreeMap;
use std::path::Path;

use super::ops::{insert_text, OpResult, TemplateCfg, VaultOp};
use crate::commands::periodic::{ancestor_folders, ensure_ancestor_folders};
use crate::commands::templates::engine::substitute_template_vars_for_date;
use crate::periodic_notes::{
    now_local_date_hms, resolve_rel_path, CivilDate, Period, PeriodicNotesConfig,
};
use crate::{fsio, security, VaultError};

fn target_date_and_hms(date: Option<&str>) -> Result<(CivilDate, (u32, u32, u32)), VaultError> {
    let (today, hms) = now_local_date_hms();
    let d = match date {
        Some(s) if !s.trim().is_empty() => CivilDate::parse_iso(s)
            .ok_or_else(|| VaultError::InvalidPath(format!("invalid date: {s}")))?,
        _ => today,
    };
    Ok((d, hms))
}

/// Refuse a periodic verb whose cadence is switched off, the same rule the GUI
/// applies (`isPeriodicEnabled` in `ui/periodic_notes.js`): daily needs the
/// `daily-notes` core plugin, the others `periodic-notes`, and each cadence
/// its own `periodic_<period>_enabled` toggle.
pub fn ensure_period_enabled(
    cfg: &PeriodicNotesConfig,
    core_plugins: &BTreeMap<String, bool>,
    period: Period,
) -> Result<(), VaultError> {
    let plugin = if period == Period::Daily {
        "daily-notes"
    } else {
        "periodic-notes"
    };
    let plugin_on = core_plugins.get(plugin) != Some(&false);
    if plugin_on && cfg.for_period(period).enabled {
        Ok(())
    } else {
        Err(VaultError::InvalidPath(format!(
            "{} notes are disabled in this vault",
            period.as_str()
        )))
    }
}

/// Echo-suppression paths for periodic write ops (ancestor dirs + note file).
pub fn periodic_op_paths(
    cfg: &PeriodicNotesConfig,
    first_day: u32,
    op: &VaultOp,
) -> Result<Vec<String>, VaultError> {
    let VaultOp::PeriodicInsert { period, date, .. } = op else {
        return Ok(Vec::new());
    };
    let (d, _) = target_date_and_hms(date.as_deref())?;
    let (rel, _) = resolve_rel_path(cfg.for_period(*period), *period, d, first_day)?;
    let mut paths = ancestor_folders(&rel);
    paths.push(rel);
    Ok(paths)
}

/// Execute a periodic CLI verb against `root`.
pub fn execute_periodic_op(
    root: &Path,
    cfg: &PeriodicNotesConfig,
    tpl: &TemplateCfg,
    first_day: u32,
    op: &VaultOp,
) -> Result<OpResult, VaultError> {
    let mut out = OpResult::default();
    match op {
        VaultOp::PeriodicPath { period, date } => {
            let (d, _) = target_date_and_hms(date.as_deref())?;
            let (rel, _) = resolve_rel_path(cfg.for_period(*period), *period, d, first_day)?;
            out.message = rel;
        }
        VaultOp::PeriodicRead { period, date } => {
            let (d, _) = target_date_and_hms(date.as_deref())?;
            let (rel, _) = resolve_rel_path(cfg.for_period(*period), *period, d, first_day)?;
            out.message = fsio::read_file_at(root, &rel)?;
        }
        VaultOp::PeriodicInsert {
            period,
            date,
            content,
            heading,
            raw,
            prepend,
        } => {
            let pcfg = cfg.for_period(*period);
            let (d, hms) = target_date_and_hms(date.as_deref())?;
            let (rel, title) = resolve_rel_path(pcfg, *period, d, first_day)?;
            let exists = security::resolve_in_vault(root, &rel).is_ok_and(|p| p.is_file());
            if exists {
                let text = fsio::read_file_at(root, &rel)?;
                let updated = insert_text(&text, content, heading.as_deref(), *raw, *prepend)?;
                fsio::write_file_at(root, &rel, &updated, None)?;
            } else {
                let mut seed = String::new();
                if !pcfg.template.is_empty() {
                    if let Ok(raw_tpl) = fsio::read_file_at(root, &pcfg.template) {
                        let date_fmt = if tpl.date_fmt.is_empty() {
                            "YYYY-MM-DD"
                        } else {
                            &tpl.date_fmt
                        };
                        let time_fmt = if tpl.time_fmt.is_empty() {
                            "HH:mm"
                        } else {
                            &tpl.time_fmt
                        };
                        seed = substitute_template_vars_for_date(
                            &raw_tpl, &title, d, hms, date_fmt, time_fmt, first_day,
                        );
                    }
                }
                let updated = insert_text(&seed, content, heading.as_deref(), *raw, *prepend)?;
                ensure_ancestor_folders(root, &rel)?;
                fsio::create_note_at(root, &rel, &updated, None)?;
            }
            out.message = format!(
                "{} {rel}",
                if *prepend {
                    "prepended to"
                } else {
                    "appended to"
                }
            );
            out.written.push(rel);
        }
        _ => {
            return Err(VaultError::InvalidPath(
                "not a periodic CLI operation".into(),
            ))
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::ops::parse_op;
    use serde_json::{Map, Value};
    use std::fs;
    use tempfile::tempdir;

    fn toks(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_and_execute_periodic_cli_verbs() {
        assert_eq!(
            parse_op(&toks(&["weekly:path", "date=2026-12-09"])),
            Some(VaultOp::PeriodicPath {
                period: Period::Weekly,
                date: Some("2026-12-09".into()),
            })
        );
        assert_eq!(
            parse_op(&toks(&[
                "quarterly:append",
                "date=2026-12-09",
                "content=- item"
            ])),
            Some(VaultOp::PeriodicInsert {
                period: Period::Quarterly,
                date: Some("2026-12-09".into()),
                content: "- item".into(),
                heading: None,
                raw: false,
                prepend: false,
            })
        );

        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("Templates")).unwrap();
        fs::write(root.join("Templates/Q.md"), "# {{title}}\n\n## Goals\n").unwrap();

        let mut map = Map::new();
        map.insert(
            "periodic_quarterly_folder".into(),
            Value::String("Reviews".into()),
        );
        map.insert(
            "periodic_quarterly_template".into(),
            Value::String("Templates/Q.md".into()),
        );
        let cfg = PeriodicNotesConfig::from_vault_config(&map);
        let tpl = TemplateCfg::default();

        let path_res = execute_periodic_op(
            &root,
            &cfg,
            &tpl,
            1,
            &VaultOp::PeriodicPath {
                period: Period::Quarterly,
                date: Some("2026-12-09".into()),
            },
        )
        .unwrap();
        assert_eq!(path_res.message, "Reviews/2026-Q4.md");

        let ins_res = execute_periodic_op(
            &root,
            &cfg,
            &tpl,
            1,
            &VaultOp::PeriodicInsert {
                period: Period::Quarterly,
                date: Some("2026-12-09".into()),
                content: "- Ship periodic notes".into(),
                heading: Some("Goals".into()),
                raw: false,
                prepend: false,
            },
        )
        .unwrap();
        assert_eq!(ins_res.written, vec!["Reviews/2026-Q4.md"]);

        let read_res = execute_periodic_op(
            &root,
            &cfg,
            &tpl,
            1,
            &VaultOp::PeriodicRead {
                period: Period::Quarterly,
                date: Some("2026-12-09".into()),
            },
        )
        .unwrap();
        assert!(read_res.message.contains("# 2026-Q4"));
        assert!(read_res.message.contains("- Ship periodic notes"));
    }

    #[test]
    fn disabled_cadence_or_core_plugin_is_refused() {
        let mut map = Map::new();
        map.insert("periodic_weekly_enabled".into(), Value::Bool(false));
        let cfg = PeriodicNotesConfig::from_vault_config(&map);
        let mut core = BTreeMap::new();
        assert!(ensure_period_enabled(&cfg, &core, Period::Daily).is_ok());
        assert!(ensure_period_enabled(&cfg, &core, Period::Weekly).is_err());
        core.insert("daily-notes".to_owned(), false);
        assert!(ensure_period_enabled(&cfg, &core, Period::Daily).is_err());
        assert!(ensure_period_enabled(&cfg, &core, Period::Monthly).is_ok());
        core.insert("periodic-notes".to_owned(), false);
        assert!(ensure_period_enabled(&cfg, &core, Period::Monthly).is_err());
    }
}
