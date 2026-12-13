//! What a remote address must satisfy, checked where the user typed it
//! and again wherever a repository or a share is opened.
//! See [`super::state`] for the settings it belongs to.

use super::{StateError, GIT_ADDRESS_HELP, MAX_URL_LEN};

/// What no remote address may ever contain, typed or loaded.
pub(super) fn check_basics(url: &str) -> Result<(), StateError> {
    if url.is_empty() || url.len() > MAX_URL_LEN {
        return Err(StateError::Invalid(
            "the remote address is empty or too long".into(),
        ));
    }
    // Control characters would corrupt the log and any terminal the address
    // is printed to, and a leading dash makes `git` read the address as an
    // option.
    if url.starts_with('-') || url.chars().any(char::is_control) {
        return Err(StateError::Invalid(
            "the remote address starts with a dash or contains control characters".into(),
        ));
    }
    Ok(())
}

/// Parse an address with a scheme. `git` remotes may use `file://`, whose
/// normal form has no host.
pub(super) fn parse_url(url: &str, help: &str, git: bool) -> Result<tauri::Url, StateError> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(StateError::Invalid(help.into()));
    };
    // Spaces only break URL syntax; a local repository path may contain them.
    if url.contains(' ') {
        return Err(StateError::Invalid(
            "the remote address contains spaces".into(),
        ));
    }
    // `git://` and `http://` are cleartext; `ext::` and `fd::` run helper
    // commands.
    let allowed = if git {
        matches!(scheme, "https" | "ssh" | "file")
    } else {
        scheme == "https" || (scheme == "http" && is_loopback_str(url))
    };
    if !allowed {
        return Err(StateError::Invalid(help.into()));
    }
    let parsed = tauri::Url::parse(url)
        .map_err(|_| StateError::Invalid("the remote address is not a valid URL".into()))?;
    // `https:///name` is read as the host `name`.
    if !(git && scheme == "file")
        && (rest.starts_with('/') || parsed.host_str().is_none_or(str::is_empty))
    {
        return Err(StateError::Invalid(
            "the remote address needs a host".into(),
        ));
    }
    Ok(parsed)
}

pub(super) fn is_loopback(parsed: &tauri::Url) -> bool {
    matches!(
        parsed.host_str(),
        Some("localhost") | Some("127.0.0.1") | Some("[::1]")
    )
}

/// Loopback check for an address that has not parsed yet (host part only).
fn is_loopback_str(url: &str) -> bool {
    tauri::Url::parse(url).is_ok_and(|parsed| is_loopback(&parsed))
}

/// Everything a git address must satisfy, checked again wherever a repository
/// is opened and not only where the user typed it.
pub(crate) fn validate_git_address(url: &str) -> Result<(), StateError> {
    check_basics(url)?;
    if url.contains("://") {
        let parsed = parse_url(url, GIT_ADDRESS_HELP, true)?;
        // A password in the address would be saved in clear text. A user name
        // is part of every `git@host` address, so that stays allowed.
        if parsed.password().is_some() {
            return Err(StateError::Invalid(
                "remove the password from the address; git asks for it through your credential helper".into(),
            ));
        }
        return Ok(());
    }
    let invalid = || StateError::Invalid(GIT_ADDRESS_HELP.into());
    let bytes = url.as_bytes();
    let drive_path = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    match url.split_once(':') {
        // scp-like `git@github.com:owner/repo.git`. A bare `host:path` is
        // refused: it is indistinguishable from a Windows drive path.
        Some((user_host, _)) if user_host.contains('@') && !user_host.contains('/') => Ok(()),
        _ if drive_path => Ok(()),
        Some(_) => Err(invalid()),
        None if url.starts_with('/') => Ok(()),
        None => Err(invalid()),
    }
}

/// Mirrors `git check-ref-format` closely enough that a branch name can never
/// be mistaken for an option or a revision expression.
pub(crate) fn is_valid_branch_name(name: &str) -> bool {
    const FORBIDDEN: &[char] = &[
        ' ', '\t', '\n', '~', '^', ':', '?', '*', '[', '\\', '\x7f', '\0',
    ];
    !name.is_empty()
        && name != "@"
        && name.len() <= 200
        && !name.starts_with('-')
        && !name.starts_with('/')
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && !name.ends_with(".lock")
        && !name
            .chars()
            .any(|c| c.is_control() || FORBIDDEN.contains(&c))
}
