//! Timestamp handling for the import engine.
//!
//! Hand-rolled civil-date math (no calendar dependency): every source format
//! carries its own epoch (Unix seconds, Unix millis, Core Data seconds,
//! ISO 8601 strings with optional offsets). We normalize everything to
//! **Unix epoch milliseconds** internally and render back to ISO 8601 when a
//! note's frontmatter needs a date.

/// Birth and modification times attached to a file, in Unix epoch ms.
/// `None` when the host cannot provide them (zip entries, in-memory data).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileTimes {
    pub created_ms: Option<i64>,
    pub modified_ms: Option<i64>,
}

impl FileTimes {
    pub fn from_millis(created_ms: Option<i64>, modified_ms: Option<i64>) -> Self {
        Self {
            created_ms,
            modified_ms,
        }
    }
}

/// Days from 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (m + 9) % 12; // Mar=0
    let doy = (153 * mp as i64 + 2) / 5 + d as i64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Civil date for a count of days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Format Unix epoch milliseconds as an ISO 8601 UTC timestamp, e.g.
/// `2024-01-31T12:34:56.789Z`. Fractional seconds are omitted when zero.
pub fn iso8601_from_unix_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    if millis == 0 {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
    } else {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
    }
}

/// Format a Unix epoch millisecond instant with a fixed UTC offset in
/// seconds (as some exports store local wall-clock times). The offset is
/// rendered as `+HH:MM` / `-HH:MM` / `Z`.
pub fn iso8601_with_offset_ms(ms: i64, offset_secs: i64) -> String {
    // Both inputs come from source data; saturate rather than overflow.
    let local_ms = ms.saturating_add(offset_secs.saturating_mul(1000));
    let secs = local_ms.div_euclid(1000);
    let millis = local_ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    let suffix = if offset_secs == 0 {
        "Z".to_string()
    } else {
        let sign = if offset_secs < 0 { '-' } else { '+' };
        // `abs()` overflows on i64::MIN.
        let off = offset_secs.unsigned_abs();
        format!("{sign}{:02}:{:02}", off / 3600, (off % 3600) / 60)
    };
    if millis == 0 {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}{suffix}")
    } else {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}{suffix}")
    }
}

/// Parse an ISO 8601 date-time string into Unix epoch milliseconds.
///
/// Accepts the shapes foreign exports actually use: `YYYY-MM-DD`,
/// `YYYY-MM-DDTHH:MM:SS(.fff...)` with optional `Z`, `+HH:MM`, `-HHMM`,
/// `+HH` offsets, and space separators instead of `T`. Returns `None` when
/// the string is not parseable; callers treat that as "no date".
pub fn unix_ms_from_iso8601(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    if bytes[4] != b'-' && bytes[4] != b'/' {
        return None;
    }
    let mo: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }

    let mut rest = &s[10..];
    let mut hour = 0i64;
    let mut min = 0i64;
    let mut sec = 0i64;
    let mut frac_ms = 0i64;

    if !rest.is_empty() {
        let first = rest.as_bytes()[0];
        if first != b'T' && first != b't' && first != b' ' {
            // Date-only with trailing junk is not accepted.
            return None;
        }
        rest = &rest[1..];
        if rest.len() < 8 || rest.as_bytes()[2] != b':' {
            return None;
        }
        hour = rest.get(0..2)?.parse().ok()?;
        min = rest.get(3..5)?.parse().ok()?;
        sec = rest.get(6..8)?.parse().ok()?;
        if hour > 24 || min > 59 || sec > 60 {
            return None;
        }
        rest = &rest[8..];
        if let Some(stripped) = rest.strip_prefix('.') {
            let digits: String = stripped
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if digits.is_empty() {
                return None;
            }
            rest = &rest[1 + digits.len()..];
            // Pad/truncate to milliseconds.
            let scaled = match digits.len() {
                0..=2 => format!("{digits:0<3}").parse::<i64>().ok()?,
                3 => digits.parse::<i64>().ok()?,
                _ => digits[..3].parse::<i64>().ok()?,
            };
            frac_ms = scaled;
        }
    }

    // Optional timezone.
    let mut offset_secs = 0i64;
    if !rest.is_empty() {
        match rest.as_bytes()[0] {
            b'Z' | b'z' => rest = &rest[1..],
            b'+' | b'-' => {
                let sign = if rest.as_bytes()[0] == b'-' { -1 } else { 1 };
                let tz = &rest[1..];
                let digits: String = tz.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.is_empty() {
                    return None;
                }
                let (oh, om) = match digits.len() {
                    2 => (digits.parse::<i64>().ok()?, 0),
                    4 => (
                        digits[..2].parse::<i64>().ok()?,
                        digits[2..].parse::<i64>().ok()?,
                    ),
                    _ => return None,
                };
                offset_secs = sign * (oh * 3600 + om * 60);
                rest = "";
            }
            _ => return None,
        }
    }
    if !rest.is_empty() {
        return None;
    }

    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + hour * 3600 + min * 60 + sec - offset_secs;
    Some(secs * 1000 + frac_ms)
}

/// Parse an ISO 8601 string, returning the instant **and** the encoded UTC
/// offset in seconds (0 for `Z`/absent). Some formats need the original
/// offset to preserve local wall-clock time in output dates.
pub fn unix_ms_and_offset_from_iso8601(s: &str) -> Option<(i64, i64)> {
    // Reuse the single-string parser but recover the offset by re-scanning
    // the tail; keep both helpers cheap and side-effect free.
    let ms = unix_ms_from_iso8601(s)?;
    let offset = scan_offset(s).unwrap_or(0);
    Some((ms, offset))
}

fn scan_offset(s: &str) -> Option<i64> {
    // Trim like the parser does: the byte-10 fallback is only the end of the
    // date on the trimmed string, and on untrimmed input it can land inside
    // a multi-byte whitespace character.
    let s = s.trim();
    let t = s.find('T').or_else(|| s.find('t')).unwrap_or(10);
    let rest = s.get(t.min(s.len())..)?;
    for (i, b) in rest.bytes().enumerate() {
        if b == b'+' || (b == b'-' && i > 8) {
            let sign = if b == b'-' { -1 } else { 1 };
            let tz = &rest[i + 1..];
            let digits: String = tz.chars().filter(|c| c.is_ascii_digit()).collect();
            let (oh, om) = match digits.len() {
                2 => (digits.parse::<i64>().ok()?, 0),
                4 => (
                    digits[..2].parse::<i64>().ok()?,
                    digits[2..].parse::<i64>().ok()?,
                ),
                _ => return None,
            };
            return Some(sign * (oh * 3600 + om * 60));
        }
    }
    Some(0)
}

/// Core Data (Apple) epoch: seconds since 2001-01-01T00:00:00Z.
pub const CORE_DATA_EPOCH_OFFSET_MS: i64 = 978_307_200_000;

/// Convert Core Data timestamp seconds to Unix epoch milliseconds.
pub fn unix_ms_from_core_data(secs: f64) -> i64 {
    // `as i64` saturates on huge/infinite input; the add must too.
    ((secs * 1000.0).round() as i64).saturating_add(CORE_DATA_EPOCH_OFFSET_MS)
}

/// Render Unix epoch milliseconds as a date-only string (`YYYY-MM-DD`, UTC).
pub fn date_from_unix_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_epoch() {
        assert_eq!(iso8601_from_unix_ms(0), "1970-01-01T00:00:00Z");
        // 2024-01-31T12:34:56.789Z
        let ms = unix_ms_from_iso8601("2024-01-31T12:34:56.789Z").unwrap();
        assert_eq!(iso8601_from_unix_ms(ms), "2024-01-31T12:34:56.789Z");
    }

    #[test]
    fn parses_offsets() {
        let utc = unix_ms_from_iso8601("2024-01-31T12:00:00Z").unwrap();
        let plus = unix_ms_from_iso8601("2024-01-31T14:00:00+02:00").unwrap();
        let compact = unix_ms_from_iso8601("2024-01-31T14:00:00+0200").unwrap();
        assert_eq!(utc, plus);
        assert_eq!(utc, compact);
    }

    #[test]
    fn parses_date_only_and_space_separator() {
        assert_eq!(
            unix_ms_from_iso8601("2024-01-31"),
            unix_ms_from_iso8601("2024-01-31T00:00:00Z")
        );
        assert_eq!(
            unix_ms_from_iso8601("2024-01-31 08:15:00"),
            unix_ms_from_iso8601("2024-01-31T08:15:00Z")
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(unix_ms_from_iso8601("").is_none());
        assert!(unix_ms_from_iso8601("nope").is_none());
        assert!(unix_ms_from_iso8601("2024-13-40").is_none());
        assert!(unix_ms_from_iso8601("2024-01-31T99:00:00Z").is_none());
    }

    #[test]
    fn core_data_epoch() {
        // 0 in Core Data time is 2001-01-01T00:00:00Z.
        assert_eq!(
            unix_ms_from_core_data(0.0),
            unix_ms_from_iso8601("2001-01-01T00:00:00Z").unwrap()
        );
    }

    #[test]
    fn offset_rendering() {
        let ms = unix_ms_from_iso8601("2024-01-31T12:00:00Z").unwrap();
        assert_eq!(
            iso8601_with_offset_ms(ms, 2 * 3600),
            "2024-01-31T14:00:00+02:00"
        );
        assert_eq!(
            iso8601_with_offset_ms(ms, -5 * 3600),
            "2024-01-31T07:00:00-05:00"
        );
    }

    #[test]
    fn date_helper() {
        assert_eq!(date_from_unix_ms(0), "1970-01-01");
    }

    #[test]
    fn offset_scan_with_wide_leading_whitespace_does_not_panic() {
        // The parser trims, but the offset re-scan sliced the untrimmed
        // string at byte 10, inside the fourth U+3000 (bytes 9..12).
        let s = "\u{3000}\u{3000}\u{3000}\u{3000}2024-01-31";
        assert_eq!(
            unix_ms_and_offset_from_iso8601(s),
            Some((unix_ms_from_iso8601("2024-01-31").unwrap(), 0))
        );
        let s = "\u{3000}\u{3000}\u{3000}\u{3000}2024-01-31T10:00:00-05:00";
        assert_eq!(
            unix_ms_and_offset_from_iso8601(s),
            Some((
                unix_ms_from_iso8601("2024-01-31T15:00:00Z").unwrap(),
                -5 * 3600
            ))
        );
    }

    #[test]
    fn extreme_core_data_seconds_do_not_overflow() {
        // `as i64` saturates; adding the epoch offset then overflowed.
        for secs in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e300, -1e300] {
            let _ = unix_ms_from_core_data(secs);
        }
        assert_eq!(unix_ms_from_core_data(f64::INFINITY), i64::MAX);
    }

    #[test]
    fn extreme_instants_render_without_overflow() {
        for ms in [i64::MAX, i64::MIN, i64::MAX - 1, i64::MIN + 1] {
            let _ = iso8601_from_unix_ms(ms);
            let _ = date_from_unix_ms(ms);
            for offset in [i64::MAX, i64::MIN, 14 * 3600, -14 * 3600, 0] {
                let _ = iso8601_with_offset_ms(ms, offset);
            }
        }
    }

    #[test]
    fn hostile_iso_strings_do_not_panic() {
        for s in [
            "2024-01-31T",
            "2024-01-31T1",
            "2024-01-31T10:00",
            "2024-01-31T10:00:00.",
            "2024-01-31T10:00:00.\u{e9}",
            "2024-01-31T10:00:00+",
            "2024-01-31T10:00:00+\u{e9}",
            "2024-01-31\u{e9}",
            "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
            "2024-\u{e9}-01",
            "+999-01-01",
            "-999-01-01",
            "9999-12-31T24:00:00-99:99",
        ] {
            let _ = unix_ms_from_iso8601(s);
            let _ = unix_ms_and_offset_from_iso8601(s);
        }
    }

    #[test]
    fn fractions_are_truncated_to_milliseconds() {
        let base = unix_ms_from_iso8601("2024-01-31T00:00:00Z").unwrap();
        assert_eq!(
            unix_ms_from_iso8601("2024-01-31T00:00:00.5Z"),
            Some(base + 500)
        );
        assert_eq!(
            unix_ms_from_iso8601("2024-01-31T00:00:00.123456Z"),
            Some(base + 123)
        );
        for (fraction, ms) in [
            ("1", 100),
            ("12", 120),
            ("05", 50),
            ("123", 123),
            ("1234", 123),
        ] {
            assert_eq!(
                unix_ms_from_iso8601(&format!("2024-01-31T00:00:00.{fraction}Z")),
                Some(base + ms),
                ".{fraction}"
            );
        }
    }
}
