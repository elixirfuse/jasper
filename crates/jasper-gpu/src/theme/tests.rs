use std::path::PathBuf;

use super::*;

#[test]
fn all_themes_meet_wcag_aa_across_surfaces_and_high_contrast_meets_aaa() {
    for theme in ThemeId::ALL {
        let p = ThemePalette::for_theme(theme, ContrastMode::Standard);
        for (surface_name, surface) in [
            ("bg", p.bg),
            ("sidebar", p.sidebar_bg),
            ("panel", p.panel_bg),
        ] {
            assert!(
                p.text.contrast_ratio(surface) >= 4.5,
                "{:?} text on {surface_name}",
                theme
            );
            assert!(
                p.text_muted.contrast_ratio(surface) >= 4.5,
                "{:?} text_muted on {surface_name}",
                theme
            );
            assert!(
                p.accent_text.contrast_ratio(surface) >= 4.5,
                "{:?} accent_text on {surface_name}",
                theme
            );
            assert!(
                p.link.contrast_ratio(surface) >= 4.5,
                "{:?} link on {surface_name}",
                theme
            );
            assert!(
                p.destructive.contrast_ratio(surface) >= 4.5,
                "{:?} destructive on {surface_name}",
                theme
            );
        }

        // Selected/active items and tags render text/muted/accent_text on active_bg.
        assert!(
            p.text.contrast_ratio(p.active_bg) >= 4.5,
            "{:?} text on active_bg",
            theme
        );
        assert!(
            p.text_muted.contrast_ratio(p.active_bg) >= 4.5,
            "{:?} text_muted on active_bg",
            theme
        );
        assert!(
            p.accent_text.contrast_ratio(p.active_bg) >= 4.5,
            "{:?} accent_text on active_bg",
            theme
        );

        let hc = ThemePalette::for_theme(theme, ContrastMode::High);
        for (surface_name, surface) in [
            ("bg", hc.bg),
            ("sidebar", hc.sidebar_bg),
            ("panel", hc.panel_bg),
        ] {
            assert!(
                hc.text.contrast_ratio(surface) >= 7.0,
                "{:?} high-contrast text AAA on {surface_name}",
                theme
            );
            assert!(
                hc.text_muted.contrast_ratio(surface) >= 7.0,
                "{:?} high-contrast text_muted AAA on {surface_name}",
                theme
            );
            assert!(
                hc.link.contrast_ratio(surface) >= 7.0,
                "{:?} high-contrast link AAA on {surface_name}",
                theme
            );
            assert!(
                hc.accent_text.contrast_ratio(surface) >= 7.0,
                "{:?} high-contrast accent_text AAA on {surface_name}",
                theme
            );
        }
    }
}

#[test]
fn custom_accent_nudge_guarantees_wcag_contrast() {
    for accent_hex in ["#ff0000", "#2266dd", "#22aa44", "#eeee00", "#111111"] {
        let accent = Rgba::from_hex_str(accent_hex).unwrap();
        for theme in ThemeId::ALL {
            let p_aa = ThemePalette::for_theme(theme, ContrastMode::Standard).with_accent(accent);
            assert!(
                p_aa.accent_text.contrast_ratio(p_aa.bg) >= 4.5,
                "{theme:?} {accent_hex} AA"
            );
            let p_aaa = ThemePalette::for_theme(theme, ContrastMode::High).with_accent(accent);
            assert!(
                p_aaa.accent_text.contrast_ratio(p_aaa.bg) >= 7.0,
                "{theme:?} {accent_hex} AAA"
            );
        }
    }
}

#[test]
fn syncs_core_tokens_with_web_themes_css() {
    let css_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../src/styles/themes.css");
    let css = std::fs::read_to_string(&css_path).expect("read src/styles/themes.css");

    for theme in ThemeId::ALL {
        let scheme = if theme.is_dark() {
            "theme-dark"
        } else {
            "theme-light"
        };
        let selector = format!(":root[data-theme=\"{}\"].{scheme}", theme.family_name());
        let block_start = css
            .find(&selector)
            .unwrap_or_else(|| panic!("missing selector {selector} in themes.css"));
        let block_end = css[block_start..]
            .find('}')
            .map(|rel| block_start + rel)
            .expect("closing brace");
        let block = &css[block_start..block_end];

        let p = ThemePalette::for_theme(theme, ContrastMode::Standard);
        for (var_name, expected) in [
            ("--background", p.bg),
            ("--foreground", p.text),
            ("--sidebar", p.sidebar_bg),
            ("--card", p.panel_bg),
            ("--active-bg", p.active_bg),
            ("--link", p.link),
            ("--destructive", p.destructive),
        ] {
            if let Some(raw_val) = extract_css_var(block, var_name) {
                if let Some(css_rgba) = Rgba::from_hex_str(raw_val) {
                    assert_eq!(
                        css_rgba, expected,
                        "{theme:?} {var_name} drifted from themes.css"
                    );
                }
            }
        }
    }
}

fn extract_css_var<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    for line in block.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(name) {
            if let Some(after_colon) = rest.trim_start().strip_prefix(':') {
                let val = after_colon.trim().trim_end_matches(';').trim();
                return Some(val);
            }
        }
    }
    None
}

#[test]
fn from_hex_str_rejects_non_hex_without_panicking() {
    assert_eq!(Rgba::from_hex_str("#\u{20ac}"), None);
    assert_eq!(Rgba::from_hex_str("#+12345"), None);
    assert_eq!(Rgba::from_hex_str("#ggg"), None);
    assert_eq!(Rgba::from_hex_str("#12345"), None);
    assert_eq!(
        Rgba::from_hex_str("#abc"),
        Some(Rgba::new(0xaa, 0xbb, 0xcc, 0xff))
    );
    assert_eq!(
        Rgba::from_hex_str("#c04a27"),
        Some(Rgba::from_hex(0xc04a27))
    );
    assert_eq!(
        Rgba::from_hex_str("#c04a2780"),
        Some(Rgba::new(0xc0, 0x4a, 0x27, 0x80))
    );
}
