//! Local wall-clock date and time without a date crate.
//!
//! "Today" for a daily note is the user's local day: the GUI computes it in
//! the webview from `new Date()`, so Rust must agree or a CLI `daily:*` verb
//! (or any dateless call) run in the evening west of UTC lands on tomorrow's
//! note. The OS calls are hand-declared, like the birthtime write in `fsio`,
//! because libc and kernel32 are always linked and no crate is needed.

use super::{now_utc_date_hms, CivilDate};

/// Current local `(date, (h, m, s))`, falling back to UTC if the OS call fails.
pub fn now_local_date_hms() -> (CivilDate, (u32, u32, u32)) {
    imp::now().unwrap_or_else(now_utc_date_hms)
}

#[cfg(unix)]
mod imp {
    use super::CivilDate;
    use std::ffi::{c_int, c_long};

    /// `struct tm`. Only the first six fields are read. The tail is
    /// over-allocated so platform-specific trailing fields (`tm_gmtoff`,
    /// `tm_zone` on macOS, glibc and musl) always fit.
    #[repr(C)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        _wday: c_int,
        _yday: c_int,
        _isdst: c_int,
        _tail: [u64; 6],
    }

    extern "C" {
        fn tzset();
        fn localtime_r(t: *const c_long, out: *mut Tm) -> *mut Tm;
    }

    pub(super) fn now() -> Option<(CivilDate, (u32, u32, u32))> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        // `time_t` is `long` on every Unix target Jasper builds for.
        let t = c_long::try_from(secs).ok()?;
        // SAFETY: `Tm` is zeroed plain data at least as large as the C
        // `struct tm`; `localtime_r` writes only into it and returns null on
        // failure. `tzset` has no arguments and only loads TZ rules.
        let tm = unsafe {
            tzset();
            let mut tm: Tm = std::mem::zeroed();
            if localtime_r(&t, &mut tm).is_null() {
                return None;
            }
            tm
        };
        let date = CivilDate::new(
            tm.year + 1900,
            u32::try_from(tm.mon + 1).ok()?,
            u32::try_from(tm.mday).ok()?,
        )?;
        // tm_sec can be 60 on a leap second; clamp so `ss` stays two digits.
        let hms = (
            u32::try_from(tm.hour).ok()?.min(23),
            u32::try_from(tm.min).ok()?.min(59),
            u32::try_from(tm.sec).ok()?.min(59),
        );
        Some((date, hms))
    }
}

#[cfg(windows)]
mod imp {
    use super::CivilDate;

    /// Win32 `SYSTEMTIME`.
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        _day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        _milliseconds: u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(out: *mut SystemTime);
    }

    pub(super) fn now() -> Option<(CivilDate, (u32, u32, u32))> {
        // SAFETY: `GetLocalTime` fills the caller-owned struct and cannot fail.
        let st = unsafe {
            let mut st: SystemTime = std::mem::zeroed();
            GetLocalTime(&mut st);
            st
        };
        let date = CivilDate::new(i32::from(st.year), u32::from(st.month), u32::from(st.day))?;
        let hms = (
            u32::from(st.hour).min(23),
            u32::from(st.minute).min(59),
            u32::from(st.second).min(59),
        );
        Some((date, hms))
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::CivilDate;

    pub(super) fn now() -> Option<(CivilDate, (u32, u32, u32))> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_date_is_within_a_day_of_utc() {
        let (utc, _) = now_utc_date_hms();
        let (local, (h, m, s)) = now_local_date_hms();
        let diff = CivilDate::days_from_civil(local.year, local.month, local.day)
            - CivilDate::days_from_civil(utc.year, utc.month, utc.day);
        assert!((-1..=1).contains(&diff), "local {local:?} vs utc {utc:?}");
        assert!(h < 24 && m < 60 && s < 60);
    }

    #[cfg(unix)]
    #[test]
    fn unix_localtime_call_succeeds() {
        // The fallback would hide a broken FFI declaration; call it directly.
        assert!(imp::now().is_some());
    }
}
