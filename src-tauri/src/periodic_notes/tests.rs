use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn iso_week_year_boundaries() {
    assert_eq!(
        CivilDate::new(2020, 12, 31).unwrap().iso_week_date(),
        (2020, 53)
    );
    assert_eq!(
        CivilDate::new(2021, 1, 1).unwrap().iso_week_date(),
        (2020, 53)
    );
    assert_eq!(
        CivilDate::new(2024, 12, 30).unwrap().iso_week_date(),
        (2025, 1)
    );
    assert_eq!(
        CivilDate::new(2026, 12, 9).unwrap().iso_week_date(),
        (2026, 50)
    );
}

#[test]
fn locale_week_sunday_vs_monday() {
    let d = CivilDate::new(2026, 1, 4).unwrap();
    assert_eq!(d.locale_week_date(0), (2026, 2));
    assert_eq!(d.locale_week_date(1), (2026, 1));
}

#[test]
fn quarter_and_step_math() {
    let q1 = CivilDate::new(2026, 2, 15).unwrap();
    assert_eq!(q1.quarter(), 1);
    assert_eq!(
        q1.period_start(Period::Quarterly, 1),
        CivilDate::new(2026, 1, 1).unwrap()
    );
    assert_eq!(
        q1.step(Period::Quarterly, -1),
        CivilDate::new(2025, 10, 1).unwrap()
    );
    assert_eq!(
        q1.step(Period::Monthly, -2),
        CivilDate::new(2025, 12, 1).unwrap()
    );
    assert_eq!(
        q1.step(Period::Weekly, 2),
        CivilDate::new(2026, 3, 1).unwrap()
    );
    assert_eq!(
        q1.step(Period::Daily, -15),
        CivilDate::new(2026, 1, 31).unwrap()
    );
}

#[test]
fn format_and_parse_all_periods() {
    let d = CivilDate::new(2026, 12, 9).unwrap();
    let daily_cfg = PeriodConfig::default_for(Period::Daily);
    let weekly_cfg = PeriodConfig::default_for(Period::Weekly);
    let monthly_cfg = PeriodConfig::default_for(Period::Monthly);
    let quarterly_cfg = PeriodConfig::default_for(Period::Quarterly);

    assert_eq!(format_date(d, &daily_cfg.format, 1), "2026-12-09");
    assert_eq!(format_date(d, &weekly_cfg.format, 1), "2026-W50");
    assert_eq!(format_date(d, &monthly_cfg.format, 1), "2026-12");
    assert_eq!(format_date(d, &quarterly_cfg.format, 1), "2026-Q4");

    assert_eq!(
        parse_periodic_date("2026-12-09.md", &daily_cfg, Period::Daily, 1),
        Some(d)
    );
    assert_eq!(
        parse_periodic_date("2026-W50.md", &weekly_cfg, Period::Weekly, 1),
        Some(CivilDate::new(2026, 12, 7).unwrap())
    );
    assert_eq!(
        parse_periodic_date("2026-12.md", &monthly_cfg, Period::Monthly, 1),
        Some(CivilDate::new(2026, 12, 1).unwrap())
    );
    assert_eq!(
        parse_periodic_date("2026-Q4.md", &quarterly_cfg, Period::Quarterly, 1),
        Some(CivilDate::new(2026, 10, 1).unwrap())
    );
    assert_eq!(
        parse_periodic_date("2026-W53.md", &weekly_cfg, Period::Weekly, 1),
        Some(CivilDate::new(2026, 12, 28).unwrap())
    );
    assert_eq!(
        parse_periodic_date("2025-W53.md", &weekly_cfg, Period::Weekly, 1),
        None
    );
}

#[test]
fn format_nested_slashes_and_utf8() {
    let d = CivilDate::new(2026, 3, 5).unwrap();
    let cfg = PeriodConfig {
        enabled: true,
        format: "YYYY/MM/YYYY-MM-DD".into(),
        folder: "Journal".into(),
        template: String::new(),
    };
    let (rel, title) = resolve_rel_path(&cfg, Period::Daily, d, 1).unwrap();
    assert_eq!(rel, "Journal/2026/03/2026-03-05.md");
    assert_eq!(title, "2026-03-05");
    assert_eq!(parse_periodic_date(&rel, &cfg, Period::Daily, 1), Some(d));

    let jp = format_date(d, "YYYY年M月D日", 1);
    assert_eq!(jp, "2026年3月5日");
}

#[test]
fn validation_rejects_traversal_and_invalid_chars() {
    assert!(is_valid_periodic_format("YYYY-MM-DD"));
    assert!(is_valid_periodic_format("GGGG-[W]WW"));
    assert!(is_valid_periodic_format("YYYY/MM/DD"));
    assert!(!is_valid_periodic_format(""));
    assert!(!is_valid_periodic_format("   "));
    assert!(!is_valid_periodic_format("../YYYY-MM-DD"));
    assert!(!is_valid_periodic_format("/YYYY-MM-DD"));
    assert!(!is_valid_periodic_format("YYYY\\MM\\DD"));
    assert!(!is_valid_periodic_format("YYYY:MM:DD"));
    assert!(!is_valid_periodic_format(&"Y".repeat(65)));
    // Hidden folders (`.jasper/plugins/...`) are refused, literal or escaped.
    assert!(!is_valid_periodic_format(".jasper/YYYY-MM-DD"));
    assert!(!is_valid_periodic_format("[.jasper]/YYYY-MM-DD"));
    assert!(!is_valid_periodic_format("YYYY/.hidden"));
    assert!(is_valid_periodic_format("YYYY.MM.DD"));
}

#[test]
fn list_and_adjacent_navigation() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("Periodic/Weekly")).unwrap();
    fs::write(root.join("Periodic/Weekly/2026-W48.md"), "").unwrap();
    fs::write(root.join("Periodic/Weekly/2026-W50.md"), "").unwrap();
    fs::write(root.join("Periodic/Weekly/2026-W52.md"), "").unwrap();
    fs::write(root.join("Periodic/Weekly/Notes.md"), "").unwrap();

    let mut cfg = PeriodicNotesConfig::from_vault_config(&Map::new());
    cfg.weekly.folder = "Periodic/Weekly".into();

    let list = list_existing_notes(&root, &cfg.weekly, Period::Weekly, 1);
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].2, "2026-W52");
    assert_eq!(list[2].2, "2026-W48");

    assert_eq!(
        find_adjacent_existing(&root, &cfg, None, "Periodic/Weekly/2026-W50.md", false, 1),
        Some("Periodic/Weekly/2026-W48.md".into())
    );
    assert_eq!(
        find_adjacent_existing(&root, &cfg, None, "Periodic/Weekly/2026-W50.md", true, 1),
        Some("Periodic/Weekly/2026-W52.md".into())
    );
    assert_eq!(
        find_adjacent_existing(&root, &cfg, None, "Periodic/Weekly/2026-W48.md", false, 1),
        None
    );
}
