//! Links as they are written in a note: change where one leads and keep the
//! rest of it (alias, heading, title, encoding) as the author wrote it.

use std::ops::Range;

use jasper_core::link_path::{
    is_relative, join_relative, parent_dir, percent_decode, percent_encode_href,
    relative_posix_path,
};
use jasper_core::link_resolver::{basename, norm, strip_link_suffix, without_ext, LinkIndex};

use crate::parse::md_links::{local_links, LocalLink};
use crate::parse::scanner::{scan, split_alias, Span};

/// The target of a `[[wikilink]]` or of a `[text](path)` link.
pub(crate) struct LinkTarget<'a> {
    /// The path alone, decoded. Empty in `[[#Heading]]`.
    pub path: &'a str,
    /// What follows it: `#heading`, `^block` or nothing.
    pub sub: &'a str,
    pub markdown: bool,
}

impl LinkTarget<'_> {
    /// The file this link opens from the note `source`.
    pub fn resolve(&self, index: &LinkIndex, source: &str) -> Option<String> {
        if self.path.is_empty() {
            None
        } else if self.markdown {
            index.resolve_path_from(self.path, source)
        } else {
            index.resolve_from(self.path, source)
        }
    }

    /// How to write this link in the note `source` so that it opens `want`.
    /// It opened `hit` from `old_source`. The form stays (by name, by path or
    /// relative; with or without the extension) unless it would open another
    /// file, in which case a longer one is used.
    pub fn lead_to(
        &self,
        index: &LinkIndex,
        (hit, old_source): (&str, &str),
        (want, source): (&str, &str),
    ) -> String {
        let path = self.path;
        let short = if norm(basename(path)) == norm(basename(hit)) {
            want
        } else {
            without_ext(want)
        };
        let full = if path.starts_with('/') {
            format!("/{short}")
        } else {
            short.to_owned()
        };
        // `Sub/Note.md` may be read from the note's folder or from the vault's.
        let from_folder = || {
            let joined = join_relative(parent_dir(old_source), path).map(|p| norm(&p));
            joined.is_some_and(|p| p == norm(hit) || p == norm(without_ext(hit)))
        };
        let relative = is_relative(path) || (self.markdown && from_folder());
        let first = if relative && !path.starts_with('/') {
            self.relative(source, short)
        } else if path.contains('/') {
            full.clone()
        } else {
            basename(short).to_owned()
        };
        [first, full]
            .into_iter()
            .find(|form| {
                let link = LinkTarget {
                    path: form,
                    ..*self
                };
                link.resolve(index, source).as_deref() == Some(want)
            })
            .unwrap_or_else(|| {
                if self.markdown {
                    self.relative(source, want)
                } else {
                    want.to_owned()
                }
            })
    }

    fn relative(&self, source: &str, to: &str) -> String {
        let rel = relative_posix_path(parent_dir(source), to);
        // Without the dot a wikilink is looked for in the whole vault.
        let dot = !rel.starts_with("../") && (!self.markdown || self.path.starts_with("./"));
        if dot {
            format!("./{rel}")
        } else {
            rel
        }
    }
}

/// Ask `decide` about every link of `text`. `Some(path)` replaces the path of
/// that link; everything else is copied as it stands. Code is skipped. Returns
/// the new text and how many links changed.
pub(crate) fn rewrite_targets(
    text: &str,
    mut decide: impl FnMut(&LinkTarget) -> Option<String>,
) -> (String, usize) {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    scan(text, |span| {
        let Span::Link(link) = span else { return };
        let target = split_alias(link.inner).0;
        let bare = strip_link_suffix(target);
        // Both are slices of `text`, so their addresses give exact offsets.
        let at = |s: &str| s.as_ptr() as usize - text.as_ptr() as usize;
        let end = at(bare) + bare.len();
        let found = LinkTarget {
            path: bare,
            sub: &text[end..at(target) + target.len()],
            markdown: false,
        };
        if let Some(new) = decide(&found) {
            edits.push((at(target)..end, new));
        }
    });
    // A property is YAML, where brackets and parentheses are only text.
    let body = crate::parse::skip_frontmatter(text);
    let body_at = text.len() - body.len();
    for link in local_links(body) {
        let fragment = link.fragment.as_deref();
        let sub = fragment.map_or(String::new(), |f| format!("#{}", percent_decode(f)));
        let found = LinkTarget {
            path: link.path.trim(),
            sub: &sub,
            markdown: true,
        };
        if let Some(new) = decide(&found) {
            let dest = link.link.dest.clone();
            let written = write_dest(&body[dest.clone()], &new, &link);
            edits.push((body_at + dest.start..body_at + dest.end, written));
        }
    }
    edits.sort_by_key(|(range, _)| range.start);

    let mut out = String::with_capacity(text.len());
    let (mut at, mut count) = (0, 0);
    for (range, new) in edits {
        // `[x]([[Note]].md)` can be read as either kind. The first one wins.
        if range.start < at {
            continue;
        }
        out.push_str(&text[at..range.start]);
        out.push_str(&new);
        at = range.end;
        count += 1;
    }
    out.push_str(&text[at..]);
    (out, count)
}

/// Write `path` as a Markdown destination in place of `raw`, keeping its `<…>`,
/// its fragment, and letters such as `é` unencoded when they were before.
fn write_dest(raw: &str, path: &str, link: &LocalLink) -> String {
    let angled = raw.starts_with('<');
    let mut out = String::with_capacity(raw.len() + path.len());
    for c in path.chars() {
        let keep = match c {
            '%' | '#' | '<' | '>' | '\\' | ':' | '?' | '&' | '\0'..='\x1f' => false,
            _ if c.is_ascii() => angled,
            _ => angled || !raw.is_ascii(),
        };
        if keep {
            out.push(c);
        } else {
            out.push_str(&percent_encode_href(c.encode_utf8(&mut [0; 4])));
        }
    }
    if let Some(fragment) = &link.fragment {
        out.push('#');
        let written = raw.trim_matches(['<', '>']).split_once('#');
        match written {
            Some((_, f)) if !raw.contains(['\\', '&']) => out.push_str(f),
            _ => out.push_str(&percent_encode_href(&percent_decode(fragment))),
        }
    }
    if angled {
        format!("<{out}>")
    } else {
        out
    }
}

/// `text` written in the note `from`, ready to stand in the note `to`: links
/// that would open another file from there, or none, are rewritten.
pub(crate) fn rebase_links(text: &str, index: &LinkIndex, from: &str, to: &str) -> String {
    if parent_dir(from) == parent_dir(to) {
        return text.to_owned();
    }
    rewrite_targets(text, |link| rebased(link, index, from, to)).0
}

/// The path for `link` when its text goes from the note `from` to `to`, `None`
/// when it can stay as it is.
pub(crate) fn rebased(
    link: &LinkTarget,
    index: &LinkIndex,
    from: &str,
    to: &str,
) -> Option<String> {
    let hit = link.resolve(index, from)?;
    if link.resolve(index, to).as_ref() == Some(&hit) {
        return None;
    }
    Some(link.lead_to(index, (&hit, from), (&hit, to)))
}
