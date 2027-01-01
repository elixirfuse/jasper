//! macOS: `NSWorkspace`, one request per content type. Since macOS 26.4 the
//! system asks the user about each one.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_uniform_type_identifiers::UTType;

use super::Method;

/// How long the system's question may stay unanswered. The state is read again
/// afterwards, so a later answer is only shown late, never lost.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) fn method() -> Method {
    let bundle = NSBundle::mainBundle();
    let path = bundle.bundlePath().to_string();
    if bundle.bundleIdentifier().is_none() || !path.ends_with(".app") {
        Method::NotInstalled
    } else if path.contains("/AppTranslocation/") {
        Method::MoveApp
    } else {
        Method::Direct
    }
}

/// Compared by bundle id, as the system stores it: two copies of Jasper count
/// as the same app.
pub(super) fn is_default(extension: &str) -> Option<bool> {
    let ours = NSBundle::mainBundle().bundleIdentifier()?;
    let kind = UTType::typeWithFilenameExtension(&NSString::from_str(extension))?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenContentType(&kind);
    let theirs = app
        .and_then(|url| NSBundle::bundleWithURL(&url))
        .and_then(|bundle| bundle.bundleIdentifier());
    Some(theirs.is_some_and(|id| id == ours))
}

pub(super) fn make_default(extensions: &[&str]) -> Result<(), String> {
    let app = NSBundle::mainBundle().bundleURL();
    let mut asked = Vec::new();
    for extension in extensions {
        // The type the system gives this extension right now: with Obsidian
        // installed `.canvas` is `md.obsidian.canvas`, else Jasper's own type.
        let Some(kind) = UTType::typeWithFilenameExtension(&NSString::from_str(extension)) else {
            continue;
        };
        // `.md` and `.markdown` are one type: ask once.
        let id = kind.identifier().to_string();
        if asked.contains(&id) {
            continue;
        }
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |err: *mut NSError| {
            // SAFETY: null, or an error that lives as long as this call.
            let err = unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string());
            let _ = tx.send(err);
        });
        NSWorkspace::sharedWorkspace()
            .setDefaultApplicationAtURL_toOpenContentType_completionHandler(
                &app,
                &kind,
                Some(&done),
            );
        match rx.recv_timeout(ANSWER_TIMEOUT) {
            Ok(None) => {}
            // Also how "keep the other app" arrives. The next type is a
            // question of its own, so go on.
            Ok(Some(err)) => eprintln!("[default_app] {id} not changed: {err}"),
            Err(_) => return Ok(()),
        }
        asked.push(id);
    }
    Ok(())
}
