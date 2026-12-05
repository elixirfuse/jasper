use super::*;

#[test]
fn global_parses_scheme_and_family_with_safe_fallbacks() {
    let g = parse_global(r#"{"theme":"light","css_theme":"slate","locale":"en"}"#);
    assert_eq!(g.scheme, SchemePreference::Light);
    assert_eq!(g.theme_id(true), ThemeId::SlateLight);

    let sys = parse_global(r#"{"theme":"system","css_theme":"obsidian"}"#);
    assert_eq!(sys.theme_id(true), ThemeId::ObsidianDark);
    assert_eq!(sys.theme_id(false), ThemeId::ObsidianLight);

    // Community theme (no CSS engine here) and junk fall back to Jasper/system.
    let community = parse_global(r#"{"theme":"dark","css_theme":"Minimal"}"#);
    assert_eq!(community.theme_id(false), ThemeId::JasperDark);
    assert_eq!(parse_global("not json"), GlobalAppearance::default());
    assert_eq!(parse_global("[1,2]").theme_id(true), ThemeId::JasperDark);
}

#[test]
fn vault_merges_app_over_appearance_and_validates_untrusted_values() {
    let v = parse_vault(
        Some(r##"{"accent_color":"#112233","font_size":20}"##),
        Some(r#"{"font_size":18}"#),
    );
    assert_eq!(v.accent, Rgba::from_hex(0x112233));
    assert_eq!(v.font_size_px, 18.0);

    for bad in [
        r#"{"accent_color":"red; background:url(x)","font_size":500}"#,
        r##"{"accent_color":"#€€€","font_size":-3}"##,
        r#"{"accent_color":42,"font_size":"16"}"#,
    ] {
        assert_eq!(
            parse_vault(Some(bad), None),
            VaultAppearance::default(),
            "{bad}"
        );
    }
    assert_eq!(parse_vault(None, None), VaultAppearance::default());
}

#[test]
fn hostile_vault_values_never_escape_validation() {
    let long_hex = format!("#{}", "a".repeat(10_000));
    let cases = [
        format!(r#"{{"accent_color":"{long_hex}"}}"#),
        r##"{"accent_color":"#+12345"}"##.to_string(),
        r##"{"accent_color":" #abc"}"##.to_string(),
        // 4 digits passes the web regex but is not a form `Rgba` renders.
        r##"{"accent_color":"#abcd"}"##.to_string(),
        r##"{"accent_color":"#12345\u202e"}"##.to_string(),
        r##"{"accent_color":{"$ref":"#abc"}}"##.to_string(),
        r#"{"font_size":7}"#.to_string(),
        r#"{"font_size":73}"#.to_string(),
        r#"{"font_size":16.5}"#.to_string(),
        r#"{"font_size":18446744073709551615}"#.to_string(),
        r#"{"font_size":1e400}"#.to_string(),
        // Deep, unterminated nesting: serde_json's recursion limit rejects it.
        "[".repeat(100_000),
        "\u{feff}garbage".to_string(),
    ];
    for json in &cases {
        let v = parse_vault(Some(json), None);
        let head: String = json.chars().take(60).collect();
        assert_eq!(v, VaultAppearance::default(), "{head}");
    }
    // Boundary values are accepted.
    assert_eq!(
        parse_vault(Some(r#"{"font_size":8}"#), None).font_size_px,
        8.0
    );
    assert_eq!(
        parse_vault(Some(r#"{"font_size":72}"#), None).font_size_px,
        72.0
    );
}

#[test]
fn load_vault_reads_dot_jasper_and_skips_oversized_files() {
    let root = std::env::temp_dir().join(format!(
        "jasper-gpu-appearance-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join(".jasper")).unwrap();
    std::fs::write(
        root.join(".jasper/appearance.json"),
        r##"{"accent_color":"#abc","font_size":22}"##,
    )
    .unwrap();
    let loaded = load_vault(&root);
    assert_eq!(loaded.accent, Rgba::new(0xaa, 0xbb, 0xcc, 0xff));
    assert_eq!(loaded.font_size_px, 22.0);

    let huge = format!(
        r#"{{"font_size":30,"pad":"{}"}}"#,
        "x".repeat(2 * 1024 * 1024)
    );
    std::fs::write(root.join(".jasper/app.json"), huge).unwrap();
    assert_eq!(
        load_vault(&root).font_size_px,
        22.0,
        "oversized app.json ignored"
    );

    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(load_vault(&root), VaultAppearance::default());
}

#[test]
fn global_config_path_uses_tauri_identifier() {
    if let Some(p) = global_config_path() {
        assert!(p.ends_with("com.whit3rabbit.jasper/jasper.json"));
    }
}
