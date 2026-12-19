//! Platform-gated filesystem birthtime (creation time) write.
//!
//! No portable Rust std API sets birthtime on every platform (only
//! `modified()`/`accessed()` are cross-platform via `File::set_modified`).
//! Windows exposes a *stable std* API since Rust 1.75
//! (`std::os::windows::fs::FileTimesExt`) — no FFI, no new dependency. macOS
//! has no stable std API, so we call the `setattrlist(2)` syscall directly;
//! libSystem is always linked on macOS, so declaring its C signature here
//! needs no new `Cargo.toml` entry either. Every other platform (Linux/ext4
//! etc.) has no birthtime-write syscall exposed to userspace, so `set_birthtime`
//! is a no-op there — mirroring the read path's fallback-to-mtime behavior in
//! `fsio::read::stat_at`.
use std::path::Path;
use std::time::SystemTime;

/// Set `target`'s filesystem birthtime to `time`. Best-effort by design: a
/// platform/filesystem without a birthtime-write path returns `Ok(())`
/// without touching the file rather than failing the caller's save.
#[cfg(target_os = "windows")]
pub(super) fn set_birthtime(target: &Path, time: SystemTime) -> std::io::Result<()> {
    use std::os::windows::fs::FileTimesExt;
    // Requires a write-access handle — same Windows gotcha as `set_modified`
    // (see `write::write_via_tmp`'s mtime-restore block).
    let file = std::fs::OpenOptions::new().write(true).open(target)?;
    let times = std::fs::FileTimes::new().set_created(time);
    file.set_times(times)
}

#[cfg(target_os = "macos")]
pub(super) fn set_birthtime(target: &Path, time: SystemTime) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    // `setattrlist(2)` with `ATTR_CMN_CRTIME` sets the creation ("birth")
    // time. Constants and struct layout below mirror `<sys/attr.h>`.
    #[repr(C)]
    struct AttrList {
        bitmapcount: u16,
        reserved: u16,
        commonattr: u32,
        volattr: u32,
        dirattr: u32,
        fileattr: u32,
        forkattr: u32,
    }
    #[repr(C)]
    struct TimeSpec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    const ATTR_BIT_MAP_COUNT: u16 = 5;
    const ATTR_CMN_CRTIME: u32 = 0x0000_0200;
    const FSOPT_NOFOLLOW: u32 = 0x0000_0001;

    extern "C" {
        fn setattrlist(
            path: *const std::os::raw::c_char,
            attr_list: *mut AttrList,
            attr_buf: *mut std::os::raw::c_void,
            attr_buf_size: usize,
            options: u32,
        ) -> std::os::raw::c_int;
    }

    let duration = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let mut attrs = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_CRTIME,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut ts = TimeSpec {
        tv_sec: duration.as_secs() as i64,
        tv_nsec: i64::from(duration.subsec_nanos()),
    };

    let c_path = CString::new(target.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;

    // Safety: `c_path` is a valid NUL-terminated C string kept alive for the
    // duration of the call; `attrs`/`ts` are valid, correctly-sized local
    // buffers matching the `attr_buf_size` we pass. `FSOPT_NOFOLLOW` prevents
    // following a symlink if the target was swapped after creation.
    let ret = unsafe {
        setattrlist(
            c_path.as_ptr(),
            &mut attrs,
            std::ptr::from_mut(&mut ts).cast::<std::os::raw::c_void>(),
            std::mem::size_of::<TimeSpec>(),
            FSOPT_NOFOLLOW,
        )
    };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(super) fn set_birthtime(_target: &Path, _time: SystemTime) -> std::io::Result<()> {
    // No portable birthtime-write syscall (e.g. Linux/ext4 exposes no
    // userspace API for this even on filesystems that track btime
    // internally). Matches the read path's graceful fallback-to-mtime rather
    // than erroring out the caller's save.
    Ok(())
}

// Only compiled where `set_birthtime` actually does something — on Linux/etc.
// it's an intentional no-op, so a round-trip assertion there would be
// asserting nothing (or worse, silently passing for the wrong reason).
#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
mod tests {
    use super::set_birthtime;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn set_birthtime_survives_read_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("btime-roundtrip.txt");
        std::fs::write(&path, b"hello").expect("write fixture file");

        // A day past the epoch: unambiguously different from "now" (the
        // file's actual creation time), so a no-op `set_birthtime` would
        // fail this assertion rather than pass by coincidence.
        let target = UNIX_EPOCH + Duration::from_secs(24 * 60 * 60);
        set_birthtime(&path, target).expect("set_birthtime should succeed");

        let meta = std::fs::metadata(&path).expect("stat roundtrip file");
        let created = meta.created().expect("created() should be supported");
        let delta = created
            .duration_since(target)
            .unwrap_or_else(|_| target.duration_since(created).unwrap());
        // Filesystem timestamp granularity slack.
        assert!(
            delta <= Duration::from_secs(1),
            "birthtime mismatch: wrote {target:?}, read back {created:?}"
        );
    }
}
