//! Jasper design tokens, typography scale, and WCAG 2.2 AA/AAA contrast verification.
//!
//! Ensures high visual clarity ("visibility" pillar) directly in Rust without
//! relying on fragile CSS cascade overrides.

mod palettes;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as u8,
            g: ((hex >> 8) & 0xff) as u8,
            b: (hex & 0xff) as u8,
            a: 0xff,
        }
    }

    /// Parses `#rgb`, `#rrggbb`, or `#rrggbbaa`.
    pub fn from_hex_str(s: &str) -> Option<Self> {
        let hex = s.trim().strip_prefix('#')?;
        // Input may be untrusted (synced vault config). Byte slicing below
        // panics on non-ASCII, and `from_str_radix` would accept a `+` sign.
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Self::new(r, g, b, 0xff))
            }
            6 => {
                let v = u32::from_str_radix(hex, 16).ok()?;
                Some(Self::from_hex(v))
            }
            8 => {
                let v = u32::from_str_radix(hex, 16).ok()?;
                Some(Self::new(
                    ((v >> 24) & 0xff) as u8,
                    ((v >> 16) & 0xff) as u8,
                    ((v >> 8) & 0xff) as u8,
                    (v & 0xff) as u8,
                ))
            }
            _ => None,
        }
    }

    pub const fn to_u32_rgb(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Packs `0xRRGGBBAA` for `gpui::rgba()`.
    pub const fn to_u32_rgba(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (self.a as u32)
    }

    /// Alpha-composites `self` over an opaque background `bg` in sRGB.
    pub fn composite_over(self, bg: Self) -> Self {
        if self.a == 0xff {
            return self;
        }
        let alpha = (self.a as f64) / 255.0;
        let inv = 1.0 - alpha;
        let mix = |fg_c: u8, bg_c: u8| -> u8 {
            ((fg_c as f64) * alpha + (bg_c as f64) * inv)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self::new(
            mix(self.r, bg.r),
            mix(self.g, bg.g),
            mix(self.b, bg.b),
            0xff,
        )
    }

    pub fn lerp(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| -> u8 {
            ((a as f64) + ((b as f64) - (a as f64)) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self::new(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
            mix(self.a, other.a),
        )
    }

    pub fn relative_luminance(self) -> f64 {
        fn lin(channel: u8) -> f64 {
            let c = (channel as f64) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    pub fn contrast_ratio(self, other: Self) -> f64 {
        let fg = if self.a < 0xff {
            self.composite_over(other)
        } else {
            self
        };
        let l1 = fg.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeId {
    #[default]
    JasperDark,
    JasperLight,
    SlateDark,
    SlateLight,
    ObsidianDark,
    ObsidianLight,
    ShadcnDark,
    ShadcnLight,
}

impl ThemeId {
    pub const ALL: [Self; 8] = [
        Self::JasperDark,
        Self::JasperLight,
        Self::SlateDark,
        Self::SlateLight,
        Self::ObsidianDark,
        Self::ObsidianLight,
        Self::ShadcnDark,
        Self::ShadcnLight,
    ];

    pub fn is_dark(self) -> bool {
        matches!(
            self,
            Self::JasperDark | Self::SlateDark | Self::ObsidianDark | Self::ShadcnDark
        )
    }

    /// Built-in family names, matching `BUILTIN_THEMES` in `src/js/core/themes.js`.
    pub const BUILTIN_FAMILIES: [&'static str; 4] = ["jasper", "slate", "obsidian", "shadcn"];

    pub fn is_builtin_family(name: &str) -> bool {
        Self::BUILTIN_FAMILIES.contains(&name)
    }

    /// Theme for a family name and scheme; unknown names fall back to Jasper.
    pub fn from_family(name: &str, dark: bool) -> Self {
        match (name, dark) {
            ("slate", true) => Self::SlateDark,
            ("slate", false) => Self::SlateLight,
            ("obsidian", true) => Self::ObsidianDark,
            ("obsidian", false) => Self::ObsidianLight,
            ("shadcn", true) => Self::ShadcnDark,
            ("shadcn", false) => Self::ShadcnLight,
            (_, true) => Self::JasperDark,
            (_, false) => Self::JasperLight,
        }
    }

    pub fn family_name(self) -> &'static str {
        match self {
            Self::JasperDark | Self::JasperLight => "jasper",
            Self::SlateDark | Self::SlateLight => "slate",
            Self::ObsidianDark | Self::ObsidianLight => "obsidian",
            Self::ShadcnDark | Self::ShadcnLight => "shadcn",
        }
    }

    pub fn toggle_scheme(self) -> Self {
        match self {
            Self::JasperDark => Self::JasperLight,
            Self::JasperLight => Self::JasperDark,
            Self::SlateDark => Self::SlateLight,
            Self::SlateLight => Self::SlateDark,
            Self::ObsidianDark => Self::ObsidianLight,
            Self::ObsidianLight => Self::ObsidianDark,
            Self::ShadcnDark => Self::ShadcnLight,
            Self::ShadcnLight => Self::ShadcnDark,
        }
    }

    pub fn next_family(self) -> Self {
        match (self.family_name(), self.is_dark()) {
            ("jasper", true) => Self::SlateDark,
            ("jasper", false) => Self::SlateLight,
            ("slate", true) => Self::ObsidianDark,
            ("slate", false) => Self::ObsidianLight,
            ("obsidian", true) => Self::ShadcnDark,
            ("obsidian", false) => Self::ShadcnLight,
            (_, true) => Self::JasperDark,
            (_, false) => Self::JasperLight,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::JasperDark => "Jasper Dark (Warm Basalt)",
            Self::JasperLight => "Jasper Light (Warm Alabaster)",
            Self::SlateDark => "Slate Dark",
            Self::SlateLight => "Slate Light",
            Self::ObsidianDark => "Obsidian Dark",
            Self::ObsidianLight => "Obsidian Light",
            Self::ShadcnDark => "Shadcn Dark",
            Self::ShadcnLight => "Shadcn Light",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ContrastMode {
    #[default]
    Standard,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TypographyMetrics {
    pub ui_size_px: f32,
    pub editor_size_px: f32,
    pub line_height_ui: f32,
    pub line_height_prose: f32,
    pub max_measure_px: f32,
    pub focus_ring_px: f32,
}

impl Default for TypographyMetrics {
    fn default() -> Self {
        Self {
            ui_size_px: 14.0,
            editor_size_px: 16.0,
            line_height_ui: 1.4,
            line_height_prose: 1.68,
            max_measure_px: 680.0,
            focus_ring_px: 2.0,
        }
    }
}

impl TypographyMetrics {
    /// Clamps font size to Jasper's validated range (`8..=72`, matching `vault_config`).
    pub fn with_editor_size(mut self, px: f32) -> Self {
        self.editor_size_px = px.clamp(8.0, 72.0);
        self
    }

    pub fn editor_line_height_px(self) -> f32 {
        self.editor_size_px * self.line_height_prose
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub id: ThemeId,
    pub contrast: ContrastMode,
    pub bg: Rgba,
    pub sidebar_bg: Rgba,
    pub panel_bg: Rgba,
    pub active_bg: Rgba,
    pub border: Rgba,
    pub border_subtle: Rgba,
    pub overlay_bg: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub link: Rgba,
    pub destructive: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
    pub info: Rgba,
    pub ring: Rgba,
    pub highlight_red: Rgba,
    pub highlight_orange: Rgba,
    pub highlight_yellow: Rgba,
    pub highlight_green: Rgba,
    pub highlight_blue: Rgba,
    pub highlight_purple: Rgba,
}

impl ThemePalette {
    /// Resolves a theme palette matching Jasper's `src/styles/themes.css` colors.
    pub fn for_theme(id: ThemeId, contrast: ContrastMode) -> Self {
        palettes::build_palette(id, contrast)
    }

    /// Applies a per-vault custom accent color while guaranteeing WCAG contrast
    /// (`>= 4.5:1` AA, or `>= 7.0:1` AAA in `ContrastMode::High`) for `accent_text`.
    pub fn with_accent(mut self, accent: Rgba) -> Self {
        self.accent = Rgba::new(accent.r, accent.g, accent.b, 0xff);
        let min_ratio = match self.contrast {
            ContrastMode::Standard => 4.5,
            ContrastMode::High => 7.0,
        };
        let target_ink = if self.id.is_dark() {
            Rgba::from_hex(0xffffff)
        } else {
            Rgba::from_hex(0x000000)
        };
        let mut blend = if self.id.is_dark() { 0.48 } else { 0.18 };
        let mut candidate = self.accent.lerp(target_ink, blend);
        for _ in 0..20 {
            let ok_bg = candidate.contrast_ratio(self.bg) >= min_ratio;
            let ok_panel = candidate.contrast_ratio(self.panel_bg) >= min_ratio;
            let ok_sidebar = candidate.contrast_ratio(self.sidebar_bg) >= min_ratio;
            if ok_bg && ok_panel && ok_sidebar {
                break;
            }
            blend = (blend + 0.05).min(1.0);
            candidate = self.accent.lerp(target_ink, blend);
        }
        self.accent_text = candidate;
        self
    }

    /// Resolves a highlight background token by optional color name (`"red"`, etc.).
    pub fn highlight_bg(&self, color: Option<&str>) -> Rgba {
        match color {
            Some("red") => self.highlight_red,
            Some("orange") => self.highlight_orange,
            Some("green") => self.highlight_green,
            Some("blue") => self.highlight_blue,
            Some("purple") => self.highlight_purple,
            _ => self.highlight_yellow,
        }
    }
}
