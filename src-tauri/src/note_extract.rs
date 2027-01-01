//! Note Composer "extract": move a selection or heading section into a
//! target note, optionally applying a template, leaving a link/embed/empty
//! replacement, and retargeting subpath wikilinks across source, target, and
//! the rest of the vault.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use jasper_core::link_resolver::LinkIndex;
use jasper_core::vault_io::collect_all_files;

use crate::metadata::{rebased, rewrite_links_matcher, rewrite_targets, LinkTarget};
use crate::note_merge::{
    apply_composer_template_file, merge_body_text, merge_single_text, target_text, write_target,
};
use crate::{fsio, VaultError};

/// Input payload for extracting a selection from `source` into `target`.
#[derive(Debug, Clone)]
pub struct ExtractRequest {
    pub source: String,
    pub target: String,
    pub create_target: bool,
    pub start_utf16: usize,
    pub end_utf16: usize,
    pub prepend: bool,
    pub replacement_mode: String,
    pub template: Option<String>,
    pub use_wikilinks: bool,
    pub date_format: String,
    pub time_format: String,
    pub local_ymd_hms: Option<(i64, u32, u32, u32, u32, u32)>,
}

/// Outcome of an extract operation.
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct ExtractReport {
    pub source: String,
    pub target: String,
    pub created: bool,
    pub replacement: String,
    pub new_source_content: String,
    pub links_rewritten: usize,
    #[serde(skip)]
    pub touched: Vec<String>,
}

/// Convert a UTF-16 code-unit offset (CodeMirror 6 coordinate) into a UTF-8
/// byte offset into `text`. Returns `None` if out of bounds or mid-surrogate.
///
/// The editor holds every line break as ONE unit, so the `\r` of a `\r\n` on
/// disk counts for nothing (and an offset at the break lands before it).
pub fn utf16_to_byte_offset(text: &str, utf16_offset: usize) -> Option<usize> {
    if utf16_offset == 0 {
        return Some(0);
    }
    let mut acc = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if acc == utf16_offset {
            return Some(byte_idx);
        }
        if ch == '\r' && text[byte_idx + 1..].starts_with('\n') {
            continue;
        }
        acc += ch.len_utf16();
        if acc > utf16_offset {
            return None; // inside surrogate pair
        }
    }
    if acc == utf16_offset {
        Some(text.len())
    } else {
        None
    }
}

fn strip_md_ext(rel: &str) -> &str {
    // `split_at_checked`: a byte count can fall inside a character.
    match rel.split_at_checked(rel.len().saturating_sub(3)) {
        Some((stem, ext)) if ext.eq_ignore_ascii_case(".md") => stem,
        _ => rel,
    }
}

fn file_stem_str(rel: &str) -> &str {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    strip_md_ext(base)
}

fn parent_dir(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// Collect lowercased `#heading` and `#^blockid` / `^blockid` subpaths defined
/// outside fenced code blocks in `text`.
fn collect_subpaths(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut in_fence = false;
    let mut fence_char = '\0';

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim_start();
        if in_fence {
            if trimmed.starts_with(&fence_char.to_string().repeat(3)) {
                in_fence = false;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence_char = trimmed.chars().next().unwrap_or('`');
            in_fence = true;
            continue;
        }
        if let Some(rest) = parse_heading_text(trimmed) {
            out.insert(format!("#{}", rest.to_lowercase()));
        }
        if let Some(bid) = parse_block_id(line) {
            let low = bid.to_lowercase();
            out.insert(format!("#^{low}"));
            out.insert(format!("^{low}"));
        }
    }
    out
}

fn parse_heading_text(trimmed_line: &str) -> Option<&str> {
    let hashes = trimmed_line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &trimmed_line[hashes..];
    if !after.starts_with([' ', '\t']) {
        return None;
    }
    let text = after.trim();
    (!text.is_empty()).then_some(text)
}

fn parse_block_id(line: &str) -> Option<&str> {
    let trimmed = line.trim_end();
    let idx = trimmed.rfind('^')?;
    if idx > 0 && !trimmed[..idx].ends_with([' ', '\t']) {
        return None;
    }
    let id = &trimmed[idx + 1..];
    if !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(id)
    } else {
        None
    }
}

fn subpath_key(subpath: &str) -> String {
    subpath.trim().to_lowercase()
}

/// Extract a selection from `req.source` into `req.target` inside `root`.
pub fn extract_section_at(root: &Path, req: &ExtractRequest) -> Result<ExtractReport, VaultError> {
    let is_md = |p: &str| p.to_ascii_lowercase().ends_with(".md");
    if !is_md(&req.source)
        || !is_md(&req.target)
        || fsio::is_same_file(root, &req.source, &req.target)
    {
        return Err(VaultError::InvalidPath(
            "source and target must be distinct .md notes".into(),
        ));
    }
    if !matches!(req.replacement_mode.as_str(), "link" | "embed" | "none") {
        return Err(VaultError::InvalidPath(format!(
            "unknown replacement mode: {}",
            req.replacement_mode
        )));
    }
    let source_text = fsio::read_file_at(root, &req.source)?;
    let start_b = utf16_to_byte_offset(&source_text, req.start_utf16)
        .ok_or_else(|| VaultError::InvalidPath("invalid selection start offset".into()))?;
    let end_b = utf16_to_byte_offset(&source_text, req.end_utf16)
        .ok_or_else(|| VaultError::InvalidPath("invalid selection end offset".into()))?;
    if start_b >= end_b || end_b > source_text.len() {
        return Err(VaultError::InvalidPath(
            "empty or out-of-range selection".into(),
        ));
    }

    let raw_slice = &source_text[start_b..end_b];
    let before = &source_text[..start_b];
    let after = &source_text[end_b..];

    let moved = collect_subpaths(raw_slice);
    let mut stayed = collect_subpaths(before);
    stayed.extend(collect_subpaths(after));

    let source_stem = file_stem_str(&req.source);
    let source_path_no_ext = strip_md_ext(&req.source);
    let target_stem = file_stem_str(&req.target);
    let target_no_ext = strip_md_ext(&req.target);
    let same_dir = parent_dir(&req.source) == parent_dir(&req.target);
    let source_link = if same_dir {
        source_stem
    } else {
        source_path_no_ext
    };
    let target_link = if same_dir { target_stem } else { target_no_ext };

    // The vault as it will be, so the link to a new target is checked too.
    let mut files = collect_all_files(root);
    if req.create_target {
        files.push(req.target.clone());
    }
    let index = LinkIndex::new(&files);
    let source_l = req.source.to_lowercase();
    // Does this link of the note `rel` lead to a part that moves?
    let to_moved = |link: &LinkTarget, rel: &str| {
        moved.contains(&subpath_key(link.sub))
            && link
                .resolve(&index, rel)
                .is_some_and(|hit| hit.to_lowercase() == source_l)
    };

    let dest_slice = rewrite_targets(raw_slice, |link| {
        if link.path.is_empty() {
            let sub = subpath_key(link.sub);
            return (!moved.contains(&sub) && stayed.contains(&sub))
                .then(|| source_link.to_owned());
        }
        if to_moved(link, &req.source) {
            return Some(String::new());
        }
        rebased(link, &index, &req.source, &req.target)
    })
    .0;
    let incoming = apply_composer_template_file(
        root,
        req.template.as_deref(),
        &dest_slice,
        &req.source,
        &req.target,
        &req.date_format,
        &req.time_format,
        req.local_ymd_hms,
    )?;

    let base_target = target_text(root, &req.target, req.create_target)?;
    // Only the top of a note, or a template around the selection, can bring
    // frontmatter. Further down a `---` line is a rule.
    let cut = dest_slice.trim();
    let is_body =
        !before.trim().is_empty() && cut.contains('\n') && incoming.trim_start().starts_with(cut);
    let merge = if is_body {
        merge_body_text
    } else {
        merge_single_text
    };
    let merged_target = merge(&base_target, &incoming, req.prepend);
    write_target(root, &req.target, &merged_target, req.create_target)?;

    let replacement = match req.replacement_mode.as_str() {
        "none" => String::new(),
        "embed" => format!("![[{target_link}]]"),
        _ if req.use_wikilinks => format!("[[{target_link}]]"),
        _ => format!("[{target_stem}]({}.md)", target_no_ext.replace(' ', "%20")),
    };

    let to_target = |link: &LinkTarget, rel: &str| {
        to_moved(link, rel).then(|| link.lead_to(&index, (&req.source, rel), (&req.target, rel)))
    };
    let rewrite_remaining = |seg: &str| {
        rewrite_targets(seg, |link| {
            if link.path.is_empty() {
                return moved
                    .contains(&subpath_key(link.sub))
                    .then(|| target_link.to_owned());
            }
            to_target(link, &req.source)
        })
        .0
    };
    let new_source_content = format!(
        "{}{}{}",
        rewrite_remaining(before),
        replacement,
        rewrite_remaining(after)
    );
    fsio::write_file_at(root, &req.source, &new_source_content, None)?;

    // Retarget external notes referencing moved headings/blocks on `source`.
    let mut links_rewritten = 0usize;
    let mut touched = Vec::new();
    if !moved.is_empty() {
        let rep = rewrite_links_matcher(root, &[&req.source, &req.target], to_target);
        links_rewritten = rep.links_touched;
        touched = rep.touched_files;
    }

    Ok(ExtractReport {
        source: req.source.clone(),
        target: req.target.clone(),
        created: req.create_target,
        replacement,
        new_source_content,
        links_rewritten,
        touched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_vault() -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().canonicalize().unwrap();
        (d, r)
    }

    #[test]
    fn utf16_offset_handles_emoji_and_cjk() {
        let s = "Hi 😀 中文!";
        // "Hi " = 3, "😀" = 2 UTF-16 units (4 bytes), " " = 1 -> offset 6 = "中文!"
        assert_eq!(utf16_to_byte_offset(s, 3), Some(3));
        assert_eq!(utf16_to_byte_offset(s, 4), None); // mid-surrogate
        assert_eq!(utf16_to_byte_offset(s, 5), Some(7));
        assert_eq!(utf16_to_byte_offset(s, 9), Some(s.len()));
    }

    fn request(source: &str, target: &str, range: (usize, usize)) -> ExtractRequest {
        ExtractRequest {
            source: source.into(),
            target: target.into(),
            create_target: false,
            start_utf16: range.0,
            end_utf16: range.1,
            prepend: false,
            replacement_mode: "none".into(),
            template: None,
            use_wikilinks: true,
            date_format: "YYYY-MM-DD".into(),
            time_format: "HH:mm".into(),
            local_ymd_hms: None,
        }
    }

    #[test]
    fn extracting_into_another_folder_keeps_every_link() {
        let (_d, root) = tmp_vault();
        let cut = "## Part\n[d](Detail.md) [[./Detail]] [[#Part]] [[#Stay]] [p](Src.md#Part)\n";
        let source = format!("## Stay\n[p](Src.md#Part) [[#Part]]\n{cut}");
        for (rel, text) in [
            ("a/Src.md", source.as_str()),
            ("a/Detail.md", ""),
            ("b/Detail.md", ""),
            ("b/Target.md", "T\n"),
            (
                "c/Far.md",
                "[x](../a/Src.md#Part) [[../a/Src#Part|y]] [[Src#Part]] [z](../a/Src.md#Stay)",
            ),
        ] {
            fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            fs::write(root.join(rel), text).unwrap();
        }
        let range = (source.len() - cut.len(), source.len());
        extract_section_at(&root, &request("a/Src.md", "b/Target.md", range)).unwrap();
        let read = |rel: &str| fs::read_to_string(root.join(rel)).unwrap();
        let target = read("b/Target.md");
        let want = "[d](../a/Detail.md) [[../a/Detail]] [[#Part]] [[a/Src#Stay]] [p](#Part)";
        assert!(target.contains(want), "{target}");
        let source = read("a/Src.md");
        assert!(
            source.contains("[p](../b/Target.md#Part) [[b/Target#Part]]"),
            "{source}"
        );
        assert_eq!(
            read("c/Far.md"),
            "[x](../b/Target.md#Part) [[../b/Target#Part|y]] [[Target#Part]] [z](../a/Src.md#Stay)"
        );
    }

    /// The editor counts every line break as one, whatever is on disk.
    #[test]
    fn extract_from_a_crlf_note_cuts_the_selected_text() {
        let (_d, root) = tmp_vault();
        fs::write(root.join("S.md"), "one\r\ntwo\r\nCUT\r\nend\r\n").unwrap();
        fs::write(root.join("T.md"), "").unwrap();
        extract_section_at(&root, &request("S.md", "T.md", (8, 11))).unwrap();
        assert_eq!(fs::read_to_string(root.join("T.md")).unwrap(), "CUT\n");
        assert_eq!(
            fs::read_to_string(root.join("S.md")).unwrap(),
            "one\r\ntwo\r\n\r\nend\r\n"
        );
    }

    #[test]
    fn extract_into_the_same_file_under_another_spelling_is_refused() {
        let (_d, root) = tmp_vault();
        fs::write(root.join("Note.md"), "one two").unwrap();
        assert!(extract_section_at(&root, &request("Note.md", "./Note.md", (0, 3))).is_err());
        // On a case-insensitive disk this names the same file; elsewhere it is missing.
        assert!(extract_section_at(&root, &request("Note.md", "note.md", (0, 3))).is_err());
        assert_eq!(fs::read_to_string(root.join("Note.md")).unwrap(), "one two");
    }

    /// A selection further down the note that starts at a `---` rule is text.
    /// It was read as frontmatter, dropped, and cut from the source.
    #[test]
    fn extract_between_two_rules_keeps_the_text() {
        let (_d, root) = tmp_vault();
        fs::write(root.join("Tpl.md"), "---\nfrom: x\n---\n{{content}}").unwrap();
        fs::write(root.join("Foot.md"), "{{content}}\n\n---\nEnd: 1").unwrap();
        for cut in [
            "---\nMeeting with Ann went well.\n\n---\n\nNext section",
            "---\nTodo: buy milk\n\n---\n\nNext section",
            "---\nTodo: buy milk",
        ] {
            let range = (7, 7 + cut.len());
            let tagged = "---\ntags: [a]\n---\nT\n";
            for (target, template, want) in [
                (None, None, format!("{cut}\n")),
                (Some(tagged), None, format!("{tagged}\n{cut}\n")),
                (None, Some("Tpl"), format!("---\nfrom: x\n---\n{cut}\n")),
                (None, Some("Foot"), format!("{cut}\n\n---\nEnd: 1\n")),
            ] {
                fs::write(root.join("S.md"), format!("Intro\n\n{cut}\n")).unwrap();
                let _ = fs::remove_file(root.join("T.md"));
                if let Some(t) = target {
                    fs::write(root.join("T.md"), t).unwrap();
                }
                let mut req = request("S.md", "T.md", range);
                req.create_target = target.is_none();
                req.template = template.map(str::to_owned);
                extract_section_at(&root, &req).unwrap();
                let got = fs::read_to_string(root.join("T.md")).unwrap();
                assert_eq!(got, want, "{cut:?} {template:?}");
            }
        }

        // From the top of the note it is that note's frontmatter.
        let top = "---\ntags: [b]\n---\nBody\n";
        fs::write(root.join("S.md"), top).unwrap();
        fs::write(root.join("T.md"), "---\ntags: [a]\n---\nT\n").unwrap();
        extract_section_at(&root, &request("S.md", "T.md", (0, top.len()))).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("T.md")).unwrap(),
            "---\ntags: [a, b]\n---\nT\n\nBody\n"
        );
    }

    #[test]
    fn extract_that_would_outgrow_the_read_cap_writes_nothing() {
        let (_d, root) = tmp_vault();
        let big = "x".repeat(6 * 1024 * 1024);
        fs::write(root.join("S.md"), &big).unwrap();
        fs::write(root.join("T.md"), &big).unwrap();
        assert!(extract_section_at(&root, &request("S.md", "T.md", (0, big.len()))).is_err());
        for f in ["S.md", "T.md"] {
            assert_eq!(fs::read(root.join(f)).unwrap().len(), big.len(), "{f}");
        }
    }

    #[test]
    fn extract_rewrites_subpath_links_and_leaves_embed() {
        let (_d, root) = tmp_vault();
        let src_text = "Intro [[#Moved]] and [[#Stayed]]\n\n## Moved\nSee [[#Stayed]] and [[Source#Moved]] ^b1\n\n## Stayed\nKeep\n";
        fs::write(root.join("Source.md"), src_text).unwrap();
        fs::write(
            root.join("Other.md"),
            "Ref [[Source#Moved]] & [[Source#Stayed]]",
        )
        .unwrap();

        let start = "## Moved\nSee [[#Stayed]] and [[Source#Moved]] ^b1"
            .encode_utf16()
            .count();
        let prefix = "Intro [[#Moved]] and [[#Stayed]]\n\n"
            .encode_utf16()
            .count();
        let rep = extract_section_at(
            &root,
            &ExtractRequest {
                source: "Source.md".into(),
                target: "Moved.md".into(),
                create_target: true,
                start_utf16: prefix,
                end_utf16: prefix + start,
                prepend: false,
                replacement_mode: "embed".into(),
                template: None,
                use_wikilinks: true,
                date_format: "YYYY-MM-DD".into(),
                time_format: "HH:mm".into(),
                local_ymd_hms: None,
            },
        )
        .unwrap();

        assert_eq!(rep.replacement, "![[Moved]]");
        let new_src = fs::read_to_string(root.join("Source.md")).unwrap();
        assert!(new_src.contains("Intro [[Moved#Moved]] and [[#Stayed]]"));
        assert!(new_src.contains("![[Moved]]"));

        let dst = fs::read_to_string(root.join("Moved.md")).unwrap();
        assert!(dst.contains("See [[Source#Stayed]] and [[#Moved]] ^b1"));

        let other = fs::read_to_string(root.join("Other.md")).unwrap();
        assert_eq!(other, "Ref [[Moved#Moved]] & [[Source#Stayed]]");
    }
}
