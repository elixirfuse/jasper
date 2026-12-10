//! Global date/time display preferences (Settings -> General): `date_format`,
//! `first_day_of_week`, `time_24h`. Stored in `jasper.json` next to `locale`
//! because they are locale-like, per-device presentation choices (Obsidian
//! keeps them app-wide too). They only affect DISPLAY: frontmatter values are
//! always written as ISO `YYYY-MM-DD` / `YYYY-MM-DDTHH:mm`.
//!
//! `jasper.json` lives in the app config dir, not a synced vault, but it is
//! still hand-editable and older/newer builds may write odd values, so
//! [`sanitize`] clamps every field to a known-good value at load and on save.

use super::types::GlobalConfig;

/// Default moment-style token string (matches the template engine default).
pub const DEFAULT_DATE_FORMAT: &str = "YYYY-MM-DD";
/// Upper bound on the format string, in chars. Generous for real formats
/// (`dddd, MMMM D, YYYY` is 18) while keeping the per-render formatter cheap.
pub const MAX_DATE_FORMAT_LEN: usize = 64;
/// Accepted `first_day_of_week` values. `auto` = derive from the locale.
pub const FIRST_DAY_VALUES: [&str; 4] = ["auto", "sunday", "monday", "saturday"];
/// Accepted `time_24h` values. `auto` = derive from the locale.
pub const TIME_24H_VALUES: [&str; 3] = ["auto", "on", "off"];
/// Accepted color-scheme (`theme`) values.
pub const THEME_VALUES: [&str; 3] = ["system", "light", "dark"];

pub(crate) fn default_date_format() -> String {
    DEFAULT_DATE_FORMAT.to_string()
}

pub(crate) fn default_auto() -> String {
    "auto".to_string()
}

/// True if `fmt` is an acceptable display format: non-blank, bounded length,
/// no control characters (a newline would be meaningless in a one-line cell).
pub fn is_valid_date_format(fmt: &str) -> bool {
    !fmt.trim().is_empty()
        && fmt.chars().count() <= MAX_DATE_FORMAT_LEN
        && !fmt.chars().any(char::is_control)
}

/// Replace any invalid date/time preference with its default. Idempotent.
pub fn sanitize(cfg: &mut GlobalConfig) {
    if !is_valid_date_format(&cfg.date_format) {
        cfg.date_format = default_date_format();
    }
    if !FIRST_DAY_VALUES.contains(&cfg.first_day_of_week.as_str()) {
        cfg.first_day_of_week = default_auto();
    }
    if !TIME_24H_VALUES.contains(&cfg.time_24h.as_str()) {
        cfg.time_24h = default_auto();
    }
    // Not date/time, but the same load/save chokepoint: repair the other
    // presentation strings the webview writes via `set_settings`.
    if !THEME_VALUES.contains(&cfg.theme.as_str()) {
        cfg.theme = "system".to_string();
    }
    // css_theme is open (community theme folder names), so only reject blank.
    if cfg.css_theme.trim().is_empty() {
        cfg.css_theme = "jasper".to_string();
    }
    if cfg.locale.trim().is_empty() {
        cfg.locale = default_auto();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_keys_get_field_specific_defaults() {
        // An older jasper.json without these keys must upgrade to the intended
        // defaults, not String::default() (""), per the serde-default rule.
        let cfg: GlobalConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.date_format, "YYYY-MM-DD");
        assert_eq!(cfg.first_day_of_week, "auto");
        assert_eq!(cfg.time_24h, "auto");
    }

    #[test]
    fn valid_values_round_trip() {
        let raw = r#"{"date_format":"DD.MM.YYYY","first_day_of_week":"monday","time_24h":"off"}"#;
        let mut cfg: GlobalConfig = serde_json::from_str(raw).unwrap();
        sanitize(&mut cfg);
        let back: GlobalConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.date_format, "DD.MM.YYYY");
        assert_eq!(back.first_day_of_week, "monday");
        assert_eq!(back.time_24h, "off");
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let long = "Y".repeat(MAX_DATE_FORMAT_LEN + 1);
        let raw =
            format!(r#"{{"date_format":"{long}","first_day_of_week":"friday","time_24h":"yes"}}"#);
        let mut cfg: GlobalConfig = serde_json::from_str(&raw).unwrap();
        sanitize(&mut cfg);
        assert_eq!(cfg.date_format, DEFAULT_DATE_FORMAT);
        assert_eq!(cfg.first_day_of_week, "auto");
        assert_eq!(cfg.time_24h, "auto");
    }

    #[test]
    fn blank_or_control_char_format_rejected() {
        assert!(!is_valid_date_format(""));
        assert!(!is_valid_date_format("   "));
        assert!(!is_valid_date_format("YYYY\nMM"));
        assert!(is_valid_date_format("YYYY年MM月DD日"));
        assert!(is_valid_date_format(&"D".repeat(MAX_DATE_FORMAT_LEN)));
    }

    #[test]
    fn derived_default_is_sanitized_to_real_defaults() {
        // GlobalConfig derives Default (strings = ""); load_global sanitizes,
        // so the no-file path must still surface the intended defaults.
        let mut cfg = GlobalConfig::default();
        sanitize(&mut cfg);
        assert_eq!(cfg.date_format, DEFAULT_DATE_FORMAT);
        assert_eq!(cfg.first_day_of_week, "auto");
        assert_eq!(cfg.time_24h, "auto");
    }
}
