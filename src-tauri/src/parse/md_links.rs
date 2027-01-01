//! Markdown links (`[text](dest)`) that lead into the vault.

use jasper_core::link_path::{local_target, percent_decode};
pub(crate) use jasper_export::md_links::MdLink;

/// Images nest without limit (`![![![`…). Every level repeats the text of the
/// ones inside it, so a planted note could turn 10 MB into gigabytes.
const MAX_NESTING: usize = 4;

/// A Markdown link to a file of the vault, with its destination decoded.
pub(crate) struct LocalLink {
    pub link: MdLink,
    /// Decoded path, without the fragment. May be relative to the note.
    pub path: String,
    /// The fragment as written, without its `#`.
    pub fragment: Option<String>,
}

impl LocalLink {
    /// Path and fragment in wikilink form: `My Note#Part A`.
    pub fn target(&self) -> String {
        match &self.fragment {
            Some(f) => format!("{}#{}", self.path, percent_decode(f)),
            None => self.path.clone(),
        }
    }
}

/// Every inline Markdown link and image in `body` that names a vault file, in
/// text order. URLs, `#heading` links and links inside code are left out.
pub(crate) fn local_links(body: &str) -> Vec<LocalLink> {
    // Most notes hold none, and the Markdown parser costs more than the scanner.
    if !body.contains("](") {
        return Vec::new();
    }
    let mut out: Vec<LocalLink> = jasper_export::md_links::inline_links(body)
        .into_iter()
        .filter_map(|link| {
            let (path, fragment) = local_target(&link.url)?;
            let fragment = fragment.map(str::to_owned);
            Some(LocalLink {
                link,
                path,
                fragment,
            })
        })
        .collect();
    // An image inside a link ends, and is reported, before the link does.
    out.sort_by_key(|l| l.link.range.start);
    let mut open_ends: Vec<usize> = Vec::new();
    out.retain(|l| {
        while open_ends
            .last()
            .is_some_and(|&end| end <= l.link.range.start)
        {
            open_ends.pop();
        }
        open_ends.push(l.link.range.end);
        open_ends.len() <= MAX_NESTING
    });
    out
}
