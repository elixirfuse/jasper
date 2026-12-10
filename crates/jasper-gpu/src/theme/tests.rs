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
        // Every token both sides define. A missing or unparseable variable
        // fails: skipping it let the check pass without checking anything.
        // `--accent-text` is a `color-mix()` in CSS and is not compared.
        for (var_name, expected) in [
            ("--background", p.bg),
            ("--foreground", p.text),
            ("--muted-foreground", p.text_muted),
            ("--sidebar", p.sidebar_bg),
            ("--card", p.panel_bg),
            ("--active-bg", p.active_bg),
            ("--border", p.border),
            ("--border-subtle", p.border_subtle),
            ("--overlay-bg", p.overlay_bg),
            ("--link", p.link),
            ("--destructive", p.destructive),
            ("--success", p.success),
            ("--warning-amber", p.warning),
            ("--info", p.info),
            ("--ring", p.ring),
            ("--highlight-red", p.highlight_red),
            ("--highlight-orange", p.highlight_orange),
            ("--highlight-yellow", p.highlight_yellow),
            ("--highlight-green", p.highlight_green),
            ("--highlight-blue", p.highlight_blue),
            ("--highlight-purple", p.highlight_purple),
        ] {
            let raw_val = extract_css_var(block, var_name)
                .unwrap_or_else(|| panic!("{theme:?}: {var_name} missing from themes.css"));
            let css = parse_css_color(raw_val)
                .unwrap_or_else(|| panic!("{theme:?}: {var_name} = {raw_val} not parseable"));
            // CSS writes alpha (and oklch) as decimals: allow one step.
            let close = |x: u8, y: u8| x.abs_diff(y) <= 1;
            assert!(
                close(css.r, expected.r)
                    && close(css.g, expected.g)
                    && close(css.b, expected.b)
                    && close(css.a, expected.a),
                "{theme:?} {var_name} drifted from themes.css: css {css:?}, palette {expected:?}"
            );
        }
    }
}

/// `#rgb`/`#rrggbb`/`#rrggbbaa`, `rgba(r, g, b, a)` with `a` in 0..=1, or
/// `oklch(L C H [/ a])` (L as 0..=1 or a percentage).
fn parse_css_color(raw: &str) -> Option<Rgba> {
    if let Some(c) = Rgba::from_hex_str(raw) {
        return Some(c);
    }
    if let Some(inner) = raw.strip_prefix("oklch(").and_then(|r| r.strip_suffix(')')) {
        return parse_oklch(inner);
    }
    let inner = raw.strip_prefix("rgba(")?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    let [r, g, b, a] = parts.as_slice() else {
        return None;
    };
    let alpha: f32 = a.parse().ok()?;
    Some(Rgba::new(
        r.parse().ok()?,
        g.parse().ok()?,
        b.parse().ok()?,
        (alpha * 255.0).round() as u8,
    ))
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

fn parse_oklch(inner: &str) -> Option<Rgba> {
    let (lch, alpha) = match inner.split_once('/') {
        Some((lch, a)) => (lch, parse_unit(a.trim())?),
        None => (inner, 1.0),
    };
    let parts: Vec<&str> = lch.split_whitespace().collect();
    let [l, c, h] = parts.as_slice() else {
        return None;
    };
    let (l, c, h) = (
        parse_unit(l)?,
        c.parse::<f64>().ok()?,
        h.parse::<f64>().ok()?,
    );
    // OKLCh -> OKLab -> linear sRGB (Ottosson's matrices) -> sRGB.
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    let lin = [
        4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
        -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701 * s_,
    ];
    let to_u8 = |x: f64| {
        let x = x.clamp(0.0, 1.0);
        let srgb = if x <= 0.003_130_8 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round() as u8
    };
    Some(Rgba::new(
        to_u8(lin[0]),
        to_u8(lin[1]),
        to_u8(lin[2]),
        (alpha * 255.0).round() as u8,
    ))
}

/// `0.5` or `50%` as 0.5.
fn parse_unit(s: &str) -> Option<f64> {
    match s.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|v| v / 100.0),
        None => s.parse().ok(),
    }
}
