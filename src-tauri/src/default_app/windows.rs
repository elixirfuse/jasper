//! Windows: an app may not set defaults itself (the `UserChoice` registry keys
//! are protected on purpose, never write or delete them), so the button opens
//! the system's page. The installer registers the extensions, which is what
//! puts Jasper in the list the user picks from there.

use std::path::{Path, PathBuf};
use std::ptr::null;

use super::Method;

// Hand-declared like the registry calls in `cli_server/win_path.rs`.
#[link(name = "shlwapi")]
extern "system" {
    fn AssocQueryStringW(
        flags: u32,
        kind: i32,
        assoc: *const u16,
        extra: *const u16,
        out: *mut u16,
        len: *mut u32,
    ) -> i32;
}

/// Answer "nothing" for an unknown type, not the "Open with" dialog.
const ASSOCF_INIT_IGNOREUNKNOWN: u32 = 0x400;
const ASSOCSTR_EXECUTABLE: i32 = 2;

/// The program that opens `.extension` files. `None` also for a Store app,
/// which has no program path, so it is never Jasper either.
fn program_for(extension: &str) -> Option<PathBuf> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (assoc, verb) = (wide(&format!(".{extension}")), wide("open"));
    let mut out = [0u16; 1024];
    let mut len = out.len() as u32;
    // SAFETY: both strings are NUL-terminated, and `len` is the size of `out`
    // in characters, which the call never writes past.
    let code = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_EXECUTABLE,
            assoc.as_ptr(),
            verb.as_ptr(),
            out.as_mut_ptr(),
            &mut len,
        )
    };
    if code != 0 {
        return None;
    }
    let end = out.iter().position(|unit| *unit == 0)?;
    Some(PathBuf::from(String::from_utf16_lossy(&out[..end])))
}

pub(super) fn method() -> Method {
    Method::SystemSettings
}

pub(super) fn is_default(extension: &str) -> Option<bool> {
    let ours = std::env::current_exe().ok()?.canonicalize().ok()?;
    let same = |program: &Path| program.canonicalize().is_ok_and(|p| p == ours);
    Some(program_for(extension).is_some_and(|program| same(&program)))
}

pub(super) fn make_default(_extensions: &[&str]) -> Result<(), String> {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            window: isize,
            verb: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    // A constant, so this is not a way around `nav_policy`.
    let page: Vec<u16> = "ms-settings:defaultapps\0".encode_utf16().collect();
    // SAFETY: `page` is NUL-terminated and every other pointer may be null.
    let code = unsafe { ShellExecuteW(0, null(), page.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    // Above 32 is success.
    if code > 32 {
        Ok(())
    } else {
        Err(format!("could not open Windows Settings (code {code})"))
    }
}
