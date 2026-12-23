//! Core Periodic Notes logic: Daily, Weekly, Monthly, and Quarterly cadences.
//!
//! Pure date math (ISO 8601 weeks, locale weeks, quarters), Moment-style token
//! formatting and round-trip parsing, vault-relative path resolution, listing
//! existing periodic notes, and previous/next existing-note navigation.

pub mod clock;
pub mod format;

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::fsio;

pub use clock::now_local_date_hms;
pub use format::{
    format_date, format_template_datetime, is_valid_periodic_format, parse_periodic_date,
    resolve_rel_path,
};

/// Supported periodic note cadences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    Daily,
    Weekly,
    Monthly,
    Quarterly,
}

impl Period {
    pub fn as_str(self) -> &'static str {
        match self {
            Period::Daily => "daily",
            Period::Weekly => "weekly",
            Period::Monthly => "monthly",
            Period::Quarterly => "quarterly",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "daily" => Some(Period::Daily),
            "weekly" => Some(Period::Weekly),
            "monthly" => Some(Period::Monthly),
            "quarterly" => Some(Period::Quarterly),
            _ => None,
        }
    }

    pub fn all() -> [Self; 4] {
        [
            Period::Daily,
            Period::Weekly,
            Period::Monthly,
            Period::Quarterly,
        ]
    }

    pub fn default_format(self) -> &'static str {
        match self {
            Period::Daily => "YYYY-MM-DD",
            Period::Weekly => "GGGG-[W]WW",
            Period::Monthly => "YYYY-MM",
            Period::Quarterly => "YYYY-[Q]Q",
        }
    }
}

/// Per-cadence configuration stored in `.jasper/app.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodConfig {
    pub enabled: bool,
    pub format: String,
    pub folder: String,
    pub template: String,
}

impl PeriodConfig {
    pub fn default_for(period: Period) -> Self {
        Self {
            enabled: true,
            format: period.default_format().to_owned(),
            folder: String::new(),
            template: String::new(),
        }
    }
}

/// Complete set of periodic note settings for a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicNotesConfig {
    pub daily: PeriodConfig,
    pub weekly: PeriodConfig,
    pub monthly: PeriodConfig,
    pub quarterly: PeriodConfig,
}

impl PeriodicNotesConfig {
    pub fn for_period(&self, period: Period) -> &PeriodConfig {
        match period {
            Period::Daily => &self.daily,
            Period::Weekly => &self.weekly,
            Period::Monthly => &self.monthly,
            Period::Quarterly => &self.quarterly,
        }
    }

    pub fn from_vault_config(map: &Map<String, Value>) -> Self {
        let read = |p: Period| -> PeriodConfig {
            let k = |suffix: &str| format!("periodic_{}_{suffix}", p.as_str());
            let enabled = map
                .get(&k("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let raw_fmt = map.get(&k("format")).and_then(Value::as_str).unwrap_or("");
            let format = if is_valid_periodic_format(raw_fmt) {
                raw_fmt.trim().to_owned()
            } else {
                p.default_format().to_owned()
            };
            let folder = map
                .get(&k("folder"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_matches('/')
                .to_owned();
            let template = map
                .get(&k("template"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            PeriodConfig {
                enabled,
                format,
                folder,
                template,
            }
        };
        Self {
            daily: read(Period::Daily),
            weekly: read(Period::Weekly),
            monthly: read(Period::Monthly),
            quarterly: read(Period::Quarterly),
        }
    }
}

/// Proleptic Gregorian calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CivilDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl CivilDate {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let d = Self { year, month, day };
        let rt = Self::civil_from_days(Self::days_from_civil(year, month, day));
        (rt == d).then_some(d)
    }

    pub fn parse_iso(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.trim().split('-').collect();
        if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
            return None;
        }
        let year: i32 = parts[0].parse().ok()?;
        let month: u32 = parts[1].parse().ok()?;
        let day: u32 = parts[2].parse().ok()?;
        Self::new(year, month, day)
    }

    pub fn to_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn today_utc() -> Self {
        let (date, _) = now_utc_date_hms();
        date
    }

    /// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
    pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
        let y = y as i64 - i64::from(m <= 2);
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let m = m as u64;
        let d = d as u64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe as i64 - 719468
    }

    /// Howard Hinnant's days-to-civil algorithm.
    pub fn civil_from_days(z: i64) -> Self {
        let z = z + 719468;
        let era = if z >= 0 { z } else { z - 146096 } / 146097;
        let doe = (z - era * 146097) as u32;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        Self {
            year: y as i32,
            month: m,
            day: d,
        }
    }

    pub fn add_days(self, delta: i64) -> Self {
        Self::civil_from_days(Self::days_from_civil(self.year, self.month, self.day) + delta)
    }

    /// Day of week: 0 = Sunday .. 6 = Saturday (1970-01-01 was Thursday = 4).
    pub fn weekday(self) -> u32 {
        let days = Self::days_from_civil(self.year, self.month, self.day);
        (days + 4).rem_euclid(7) as u32
    }

    /// ISO weekday: 1 = Monday .. 7 = Sunday.
    pub fn iso_weekday(self) -> u32 {
        match self.weekday() {
            0 => 7,
            w => w,
        }
    }

    /// ISO 8601 `(week_year, week_number)` (week 1 contains Jan 4 / first Thu).
    pub fn iso_week_date(self) -> (i32, u32) {
        let thu = self.add_days(4 - i64::from(self.iso_weekday()));
        let week_year = thu.year;
        let doy = Self::days_from_civil(thu.year, thu.month, thu.day)
            - Self::days_from_civil(week_year, 1, 1);
        (week_year, (doy / 7 + 1) as u32)
    }

    /// Locale `(week_year, week_number)` using `first_day` (0=Sun, 1=Mon, 6=Sat).
    pub fn locale_week_date(self, first_day: u32) -> (i32, u32) {
        if first_day == 1 {
            return self.iso_week_date();
        }
        let dow = (self.weekday() + 7 - (first_day % 7)) % 7;
        let week_start = self.add_days(-i64::from(dow));
        let week_end = week_start.add_days(6);
        let year = if week_end.year > week_start.year {
            week_end.year
        } else {
            week_start.year
        };
        let jan1 = Self {
            year,
            month: 1,
            day: 1,
        };
        let jan1_dow = (jan1.weekday() + 7 - (first_day % 7)) % 7;
        let week1_start = jan1.add_days(-i64::from(jan1_dow));
        let days_diff = Self::days_from_civil(week_start.year, week_start.month, week_start.day)
            - Self::days_from_civil(week1_start.year, week1_start.month, week1_start.day);
        (year, (days_diff / 7 + 1) as u32)
    }

    pub fn quarter(self) -> u32 {
        (self.month - 1) / 3 + 1
    }

    pub fn period_start(self, period: Period, first_day: u32) -> Self {
        match period {
            Period::Daily => self,
            Period::Weekly => {
                let dow = (self.weekday() + 7 - (first_day % 7)) % 7;
                self.add_days(-i64::from(dow))
            }
            Period::Monthly => Self {
                year: self.year,
                month: self.month,
                day: 1,
            },
            Period::Quarterly => Self {
                year: self.year,
                month: (self.quarter() - 1) * 3 + 1,
                day: 1,
            },
        }
    }

    pub fn step(self, period: Period, delta: i32) -> Self {
        match period {
            Period::Daily => self.add_days(i64::from(delta)),
            Period::Weekly => self.add_days(i64::from(delta) * 7),
            Period::Monthly => add_months(self.year, self.month, delta),
            Period::Quarterly => add_months(self.year, (self.quarter() - 1) * 3 + 1, delta * 3),
        }
    }
}

fn add_months(year: i32, month: u32, delta: i32) -> CivilDate {
    let total = i64::from(year) * 12 + i64::from(month as i32 - 1) + i64::from(delta);
    CivilDate {
        year: total.div_euclid(12) as i32,
        month: (total.rem_euclid(12) + 1) as u32,
        day: 1,
    }
}

pub fn now_utc_date_hms() -> (CivilDate, (u32, u32, u32)) {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let days = (secs / 86400) as i64;
    let tod = (secs % 86400) as u32;
    (
        CivilDate::civil_from_days(days),
        (tod / 3600, (tod % 3600) / 60, tod % 60),
    )
}

pub fn first_day_from_str(s: &str) -> u32 {
    match s {
        "sunday" => 0,
        "saturday" => 6,
        _ => 1,
    }
}

/// List existing periodic notes for `period`, sorted newest first.
pub fn list_existing_notes(
    root: &Path,
    cfg: &PeriodConfig,
    period: Period,
    first_day: u32,
) -> Vec<(CivilDate, String, String)> {
    let folder = cfg.folder.trim_matches('/');
    let nodes = if folder.is_empty() {
        fsio::read_tree(root).unwrap_or_default()
    } else {
        fsio::read_tree_under(root, folder).unwrap_or_default()
    };
    let mut hits: Vec<(CivilDate, String, String)> = nodes
        .into_iter()
        .filter(|n| n.kind == "file" && n.name.ends_with(".md"))
        .filter_map(|n| {
            let d = parse_periodic_date(&n.rel_path, cfg, period, first_day)?;
            let title = n.name.strip_suffix(".md").unwrap_or(&n.name).to_owned();
            Some((d, n.rel_path, title))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    hits
}

/// Find the closest existing periodic note before (`forward=false`) or after (`forward=true`) `current_rel`.
pub fn find_adjacent_existing(
    root: &Path,
    all_cfg: &PeriodicNotesConfig,
    period_opt: Option<Period>,
    current_rel: &str,
    forward: bool,
    first_day: u32,
) -> Option<String> {
    let (period, current_date) = match period_opt {
        Some(p) => (
            p,
            parse_periodic_date(current_rel, all_cfg.for_period(p), p, first_day)?,
        ),
        None => Period::all()
            .into_iter()
            .filter(|&p| all_cfg.for_period(p).enabled)
            .find_map(|p| {
                parse_periodic_date(current_rel, all_cfg.for_period(p), p, first_day)
                    .map(|d| (p, d))
            })?,
    };
    let existing = list_existing_notes(root, all_cfg.for_period(period), period, first_day);
    if forward {
        existing
            .into_iter()
            .filter(|(d, _, _)| *d > current_date)
            .min_by_key(|(d, _, _)| *d)
            .map(|(_, path, _)| path)
    } else {
        existing
            .into_iter()
            .filter(|(d, _, _)| *d < current_date)
            .max_by_key(|(d, _, _)| *d)
            .map(|(_, path, _)| path)
    }
}

#[cfg(test)]
mod tests;
