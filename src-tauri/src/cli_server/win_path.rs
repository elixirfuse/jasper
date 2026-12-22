//! `register-cli` on Windows: add Jasper's folder to the user PATH
//! (`HKCU\Environment`, value `Path`).
//!
//! The value is read and written through the registry API, not `reg.exe`:
//! that tool prints in the console code page (non-ASCII folders came back
//! garbled and were then saved garbled), and a failed or unexpected output
//! was taken for an empty PATH, which was then replaced by Jasper's folder
//! alone. Here only "no such value" counts as empty; anything else that does
//! not read as a string stops before the write.
//!
//! The decision is free of `#[cfg(windows)]` so every platform tests it.
#![cfg_attr(not(windows), allow(dead_code))]

const REG_SZ: u32 = 1;
const REG_EXPAND_SZ: u32 = 2;

/// Whether `dir` is missing from `existing_path` (`;`-separated). Ignores case
/// and a trailing separator, as Windows does.
fn path_needs_entry(existing_path: &str, dir: &str) -> bool {
    let dir_norm = dir.trim_end_matches(['\\', '/']);
    !existing_path
        .split(';')
        .map(|entry| entry.trim().trim_end_matches(['\\', '/']))
        .any(|entry| entry.eq_ignore_ascii_case(dir_norm))
}

/// The value to store so that `dir` is on the PATH, or `None` when it already
/// is. `current` is the raw registry value (type, bytes), `None` when there is
/// none. Existing entries are kept unit for unit, and so is the value's type:
/// `REG_SZ` does not expand `%X%`, so changing it changes what entries mean.
fn path_with_dir(
    current: Option<(u32, &[u8])>,
    dir: &[u16],
) -> Result<Option<(u32, Vec<u16>)>, String> {
    let Some((kind, bytes)) = current else {
        return Ok(Some((REG_EXPAND_SZ, dir.to_vec())));
    };
    if !matches!(kind, REG_SZ | REG_EXPAND_SZ) || bytes.len() % 2 != 0 {
        return Err("your User PATH is not stored as text, so it was left unchanged".into());
    }
    let mut value: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    while value.last() == Some(&0) {
        value.pop();
    }
    if value.contains(&0) {
        return Err("your User PATH holds unexpected data, so it was left unchanged".into());
    }
    if !path_needs_entry(
        &String::from_utf16_lossy(&value),
        &String::from_utf16_lossy(dir),
    ) {
        return Ok(None);
    }
    if !value.is_empty() && value.last() != Some(&u16::from(b';')) {
        value.push(u16::from(b';'));
    }
    value.extend_from_slice(dir);
    Ok(Some((kind, value)))
}

/// Adds `exe`'s folder to the user PATH and tells running programs about it.
#[cfg(windows)]
pub(super) fn register(exe: &std::path::Path) -> Result<String, String> {
    use std::os::windows::ffi::OsStrExt as _;

    let dir = exe
        .parent()
        .ok_or_else(|| "executable has no parent directory".to_owned())?;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().collect();

    let env = registry::EnvironmentKey::open()?;
    let current = env.read_path()?;
    let current = current.as_ref().map(|(kind, bytes)| (*kind, &bytes[..]));
    let Some((kind, value)) = path_with_dir(current, &wide)? else {
        return Ok(format!("{} is already on your User PATH", dir.display()));
    };
    env.write_path(kind, &value)?;
    broadcast_environment_change();
    Ok(format!(
        "{} added to your User PATH. Open a new terminal window for it to take effect.",
        dir.display()
    ))
}

/// The four registry calls this needs, declared by hand like
/// `SendMessageTimeoutW` below: not worth a dependency.
#[cfg(windows)]
mod registry {
    use std::ptr::null_mut;

    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_MORE_DATA: i32 = 234;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            key: isize,
            sub_key: *const u16,
            options: u32,
            access: u32,
            result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            key: isize,
            name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            len: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            key: isize,
            name: *const u16,
            reserved: u32,
            kind: u32,
            data: *const u8,
            len: u32,
        ) -> i32;
        fn RegCloseKey(key: isize) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn failed(what: &str, code: i32) -> String {
        let err = std::io::Error::from_raw_os_error(code);
        format!("{what} your User PATH: {err}")
    }

    pub(super) struct EnvironmentKey(isize);

    impl EnvironmentKey {
        pub(super) fn open() -> Result<Self, String> {
            let name = wide("Environment");
            let mut key = 0;
            // SAFETY: `name` is NUL-terminated and `key` outlives the call.
            let code = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    name.as_ptr(),
                    0,
                    KEY_QUERY_VALUE | KEY_SET_VALUE,
                    &mut key,
                )
            };
            match code {
                ERROR_SUCCESS => Ok(Self(key)),
                _ => Err(failed("open", code)),
            }
        }

        /// Type and raw bytes, or `None` when the value does not exist.
        pub(super) fn read_path(&self) -> Result<Option<(u32, Vec<u8>)>, String> {
            let name = wide("Path");
            let mut data = vec![0u8; 4096];
            loop {
                let mut kind = 0;
                let mut len = u32::try_from(data.len()).map_err(|e| e.to_string())?;
                // SAFETY: `len` is the size of `data`, which the call fills at
                // most that far; all pointers outlive the call.
                let code = unsafe {
                    RegQueryValueExW(
                        self.0,
                        name.as_ptr(),
                        null_mut(),
                        &mut kind,
                        data.as_mut_ptr(),
                        &mut len,
                    )
                };
                match code {
                    ERROR_SUCCESS => {
                        data.truncate(len as usize);
                        return Ok(Some((kind, data)));
                    }
                    ERROR_FILE_NOT_FOUND => return Ok(None),
                    // `len` is now the size needed.
                    ERROR_MORE_DATA => data.resize((len as usize).max(data.len() * 2), 0),
                    _ => return Err(failed("read", code)),
                }
            }
        }

        pub(super) fn write_path(&self, kind: u32, value: &[u16]) -> Result<(), String> {
            let name = wide("Path");
            let data: Vec<u8> = value
                .iter()
                .chain(&[0])
                .flat_map(|unit| unit.to_le_bytes())
                .collect();
            let len = u32::try_from(data.len()).map_err(|e| e.to_string())?;
            // SAFETY: `len` is the size of `data`; both buffers outlive the call.
            let code =
                unsafe { RegSetValueExW(self.0, name.as_ptr(), 0, kind, data.as_ptr(), len) };
            match code {
                ERROR_SUCCESS => Ok(()),
                _ => Err(failed("save", code)),
            }
        }
    }

    impl Drop for EnvironmentKey {
        fn drop(&mut self) {
            // SAFETY: opened by `open`, closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Broadcasts `WM_SETTINGCHANGE` (lParam `"Environment"`) so already-running
/// processes that watch for it (Explorer, in particular) refresh their cached
/// environment block; new shells spawned after this call inherit the updated
/// PATH without requiring a full logout. Best-effort: a failure here just
/// means the user needs to log out/in for the PATH change to be picked up,
/// which is a pre-existing Windows limitation, not a bug in this call.
#[cfg(windows)]
fn broadcast_environment_change() {
    const HWND_BROADCAST: isize = 0xffff;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;

    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: *const u16,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }

    let param: Vec<u16> = "Environment\0".encode_utf16().collect();
    let mut result: usize = 0;
    // SAFETY: `param` is a live, NUL-terminated UTF-16 buffer for the
    // duration of the call; the call is fire-and-forget (return value and
    // `result` are intentionally unused) since this is a best-effort notify.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            param.as_ptr(),
            SMTO_ABORTIFHUNG,
            5000,
            &mut result,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// As the registry holds it: UTF-16LE with a terminating NUL.
    fn stored(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[test]
    fn path_needs_entry_detects_presence_and_absence() {
        let path = r"C:\Windows\System32;C:\Program Files\Jasper;C:\Users\me\bin";
        assert!(!path_needs_entry(path, r"C:\Program Files\Jasper"));
        assert!(!path_needs_entry(path, r"c:\program files\jasper"));
        assert!(!path_needs_entry(path, r"C:\Program Files\Jasper\"));
        assert!(!path_needs_entry(
            r"C:\Windows\System32;C:\Program Files\Jasper\",
            r"C:\Program Files\Jasper"
        ));
        assert!(path_needs_entry(path, r"C:\Program Files\OtherApp"));
        assert!(path_needs_entry("", r"C:\Program Files\Jasper"));
    }

    #[test]
    fn existing_entries_and_type_survive_the_update() {
        let dir = wide(r"C:\Jasper");
        for kind in [REG_SZ, REG_EXPAND_SZ] {
            let old = stored(r"C:\Users\Zoë\bin;%USERPROFILE%\工具");
            assert_eq!(
                path_with_dir(Some((kind, &old)), &dir).unwrap(),
                Some((kind, wide(r"C:\Users\Zoë\bin;%USERPROFILE%\工具;C:\Jasper")))
            );
        }
        assert_eq!(
            path_with_dir(Some((REG_SZ, &stored(r"C:\a;"))), &dir).unwrap(),
            Some((REG_SZ, wide(r"C:\a;C:\Jasper")))
        );
        assert_eq!(
            path_with_dir(Some((REG_SZ, &stored(r"C:\a;c:\jasper\"))), &dir).unwrap(),
            None
        );
    }

    #[test]
    fn only_a_missing_or_blank_value_counts_as_empty() {
        let dir = wide(r"C:\Jasper");
        assert_eq!(
            path_with_dir(None, &dir).unwrap(),
            Some((REG_EXPAND_SZ, dir.clone()))
        );
        assert_eq!(
            path_with_dir(Some((REG_SZ, &stored(""))), &dir).unwrap(),
            Some((REG_SZ, dir.clone()))
        );
        // A type that is not text, half a character, data after a NUL.
        assert!(path_with_dir(Some((3, &stored(r"C:\a"))), &dir).is_err());
        assert!(path_with_dir(Some((REG_SZ, b"abc")), &dir).is_err());
        assert!(path_with_dir(Some((REG_SZ, &stored("C:\\a\0C:\\b"))), &dir).is_err());
    }
}
