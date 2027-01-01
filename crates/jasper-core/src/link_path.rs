//! Link destinations read from the note they stand in.
//!
//! [`LinkIndex::resolve`] knows a target but not its note, which is enough for
//! `[[Note]]`. `[[../Sub/Note]]` and `[x](../Sub/My%20Note.md)`, the forms the
//! app writes with relative links or with wikilinks off, also need the folder
//! of the note they were written in.

use crate::link_resolver::{norm, strip_link_suffix, LinkIndex};

/// The folder of a vault path, `""` for the vault root.
pub fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Is this target written from the note's folder (`./x`, `../x`)?
pub fn is_relative(target: &str) -> bool {
    target.starts_with("./") || target.starts_with("../")
}

/// Join `path` onto `dir`, resolving `.` and `..`. A leading `/` starts at the
/// vault root. `None` when it leaves the vault or names nothing.
pub fn join_relative(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = if path.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Path from the folder `from_dir` to `to_path`.
pub fn relative_posix_path(from_dir: &str, to_path: &str) -> String {
    let from: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let to: Vec<&str> = to_path.split('/').filter(|s| !s.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out = vec![".."; from.len() - common];
    out.extend(&to[common..]);
    if out.is_empty() {
        to_path.to_string()
    } else {
        out.join("/")
    }
}

/// Percent-encode a `/`-separated path for a link destination.
pub fn percent_encode_href(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decode `%XX`. Invalid escapes stay as they are, and so does the whole input
/// when the result is not UTF-8.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let hex = |at: usize| {
        let digit = (*bytes.get(at)? as char).to_digit(16)?;
        u8::try_from(digit).ok()
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let (b'%', Some(hi), Some(lo)) = (bytes[i], hex(i + 1), hex(i + 2)) {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Split the destination of a Markdown link into its decoded path and its raw
/// fragment. Split first: an encoded `#` is part of the file name.
/// `None` for anything but a path in the vault: URLs, `//host`, `#heading`.
pub fn local_target(url: &str) -> Option<(String, Option<&str>)> {
    let (path, fragment) = match url.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (url, None),
    };
    let scheme_end = path.find([':', '/', '?']);
    if path.trim().is_empty()
        || path.starts_with("//")
        || scheme_end.is_some_and(|i| path.as_bytes()[i] == b':')
    {
        return None;
    }
    Some((percent_decode(path), fragment))
}

impl LinkIndex<'_> {
    /// [`resolve`](LinkIndex::resolve) for a wikilink in the note `source`.
    /// Only `./` and `../` look at the note's folder, and nowhere else.
    pub fn resolve_from(&self, raw_target: &str, source: &str) -> Option<String> {
        let target = strip_link_suffix(raw_target);
        if is_relative(target) {
            return self.in_folder(target, source);
        }
        self.resolve(target)
    }

    /// Resolve the decoded path of a Markdown link in the note `source`: from
    /// the note's folder, as every Markdown reader does, and then like a
    /// wikilink, for the absolute and shortest-path forms. `#`, `^` and `|`
    /// are part of the name here ([`local_target`] has cut the fragment).
    pub fn resolve_path_from(&self, path: &str, source: &str) -> Option<String> {
        let path = path.trim();
        self.in_folder(path, source).or_else(|| {
            (!is_relative(path))
                .then(|| self.resolve_normed(&norm(path.trim_start_matches('/'))))
                .flatten()
        })
    }

    fn in_folder(&self, path: &str, source: &str) -> Option<String> {
        let joined = norm(&join_relative(parent_dir(source), path)?);
        self.exact(&joined)
            .or_else(|| self.exact(&format!("{joined}.md")))
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &[&str] = &[
        "README.md",
        "A/README.md",
        "A/Index.md",
        "A/My Note.md",
        "A/Deep/Spec.md",
        "B/C# notes.md",
        "B/C.md",
        "B/pic.png",
        "B/Cafe\u{301}.md",
    ];

    #[test]
    fn relative_wikilinks_start_at_the_note() {
        let index = LinkIndex::new(FILES);
        let hit = |t: &str| index.resolve_from(t, "A/Index.md");
        assert_eq!(hit("../B/C#Part|see").as_deref(), Some("B/C.md"));
        assert_eq!(hit("../B/pic.png").as_deref(), Some("B/pic.png"));
        assert_eq!(hit("../b/CAF\u{c9}").as_deref(), Some("B/Cafe\u{301}.md"));
        assert_eq!(hit("./Deep/Spec").as_deref(), Some("A/Deep/Spec.md"));
        // Written for one folder, so it is not looked for in another.
        assert_eq!(hit("./Spec"), None);
        assert_eq!(hit("../../README"), None, "outside the vault");
        // Every other form reads the same from every note.
        assert_eq!(hit("README").as_deref(), Some("README.md"));
        for t in ["Spec", "Deep/Spec", "B/C", "pic.png", "Missing"] {
            assert_eq!(hit(t), index.resolve(t), "{t}");
        }
    }

    #[test]
    fn markdown_paths_try_the_folder_then_the_vault() {
        let index = LinkIndex::new(FILES);
        let hit = |p: &str| index.resolve_path_from(p, "A/Index.md");
        assert_eq!(hit("README.md").as_deref(), Some("A/README.md"));
        assert_eq!(hit("../README.md").as_deref(), Some("README.md"));
        assert_eq!(hit("/README.md").as_deref(), Some("README.md"));
        assert_eq!(hit("B/C.md").as_deref(), Some("B/C.md"));
        assert_eq!(hit("Spec.md").as_deref(), Some("A/Deep/Spec.md"));
        assert_eq!(hit("../B/C# notes.md").as_deref(), Some("B/C# notes.md"));
        assert_eq!(hit("C# notes.md").as_deref(), Some("B/C# notes.md"));
        assert_eq!(hit("../Spec.md"), None);
        assert_eq!(hit("../../README.md"), None);
    }

    #[test]
    fn local_target_keeps_vault_paths_only() {
        assert_eq!(
            local_target("My%20Note.md#A%20b"),
            Some(("My Note.md".into(), Some("A%20b")))
        );
        assert_eq!(
            local_target("C%23.md").map(|t| t.0).as_deref(),
            Some("C#.md")
        );
        for url in [
            "https://a.b/c.md",
            "mailto:x@y.z",
            "java\tscript:alert(1)",
            "//host/a.md",
            "#Heading",
            "",
            " ",
        ] {
            assert_eq!(local_target(url), None, "{url}");
        }
    }

    #[test]
    fn relative_paths_lead_back() {
        for (from, to) in [("", "A/b.md"), ("A", "A/b.md"), ("A/B", "C/d.md")] {
            let rel = relative_posix_path(from, to);
            assert_eq!(join_relative(from, &rel).as_deref(), Some(to), "{rel}");
        }
    }
}
