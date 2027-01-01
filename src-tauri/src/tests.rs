use super::*;
use crate::commands::now_ms;
use crate::protocol::{
    build_vault_response, mime_for_ext, parse_byte_range, percent_decode_path, vault_uri_rel_path,
    ByteRange,
};
use std::fs;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::http::header;
use tauri::http::Response;

// Unique temp dir, no external crates. Caller removes it.
fn unique_dir(tag: &str) -> PathBuf {
    // Atomic counter, not just the clock: cargo runs tests in parallel on
    // one pid, and SystemTime nanos can repeat within a tick — two fixtures
    // colliding on one dir made the suite flaky. The counter guarantees
    // every call is unique in-process.
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let uniq = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "jasper_{}_{}_{}_{}",
        tag,
        std::process::id(),
        uniq,
        n
    ))
}

// Build a small vault fixture; returns its CANONICAL root.
fn fixture() -> PathBuf {
    let dir = unique_dir("vault");
    fs::create_dir_all(dir.join("Notes")).unwrap();
    fs::write(dir.join("Notes/Welcome.md"), "# hi").unwrap();
    fs::write(dir.join("root.md"), "x").unwrap();
    fs::create_dir_all(dir.join(".hidden")).unwrap();
    fs::write(dir.join(".hidden/secret.md"), "x").unwrap();
    fs::write(dir.join(".dotfile"), "x").unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn read_tree_matches_disk_and_skips_hidden() {
    let root = fixture();
    let nodes = read_tree(&root).unwrap();

    // Notes (folder), Notes/Welcome.md, root.md — dotfiles excluded.
    let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    assert!(names.contains(&"Notes"));
    assert!(names.contains(&"Welcome.md"));
    assert!(names.contains(&"root.md"));
    assert!(!names.iter().any(|n| n.starts_with('.')));
    assert_eq!(nodes.len(), 3, "got {:?}", names);

    let notes = nodes.iter().find(|n| n.name == "Notes").unwrap();
    assert_eq!(notes.kind, "folder");
    assert_eq!(notes.depth, 0);
    assert_eq!(notes.rel_path, "Notes");

    let welcome = nodes.iter().find(|n| n.name == "Welcome.md").unwrap();
    assert_eq!(welcome.kind, "file");
    assert_eq!(welcome.depth, 1);
    assert_eq!(welcome.rel_path, "Notes/Welcome.md");

    fs::remove_dir_all(&root).ok();
}

#[test]
fn resolve_rejects_absolute_path() {
    let root = fixture();
    let abs = root.join("root.md");
    let r = resolve_in_vault(&root, abs.to_str().unwrap());
    assert!(matches!(r, Err(VaultError::InvalidPath(_))), "got {:?}", r);
    fs::remove_dir_all(&root).ok();
}

#[test]
fn resolve_rejects_parent_traversal() {
    let root = fixture();
    let r = resolve_in_vault(&root, "../escape.md");
    assert!(matches!(r, Err(VaultError::InvalidPath(_))), "got {:?}", r);
    // also the sneaky in-the-middle form
    let r2 = resolve_in_vault(&root, "Notes/../../escape.md");
    assert!(
        matches!(r2, Err(VaultError::InvalidPath(_))),
        "got {:?}",
        r2
    );
    fs::remove_dir_all(&root).ok();
}

#[test]
fn resolve_accepts_normal_in_vault_path() {
    let root = fixture();
    let p = resolve_in_vault(&root, "Notes/Welcome.md").unwrap();
    assert!(p.starts_with(&root));
    assert!(p.ends_with("Welcome.md"));
    fs::remove_dir_all(&root).ok();
}

#[cfg(unix)]
#[test]
fn resolve_rejects_symlink_escaping_vault() {
    let root = fixture();
    let outside = unique_dir("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("loot.md"), "secret").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

    let r = resolve_in_vault(&root, "link/loot.md");
    assert!(matches!(r, Err(VaultError::OutsideVault)), "got {:?}", r);

    fs::remove_dir_all(&root).ok();
    fs::remove_dir_all(&outside).ok();
}

// ── FS mutations ──
#[test]
fn create_note_then_read_roundtrips() {
    let root = fixture();
    let node = create_note_at(&root, "new.md", "hello world", None).unwrap();
    assert_eq!(node.rel_path, "new.md");
    assert_eq!(node.kind, "file");
    assert_eq!(read_file_at(&root, "new.md").unwrap(), "hello world");
    fs::remove_dir_all(&root).ok();
}

#[test]
fn create_note_on_existing_path_errs() {
    let root = fixture(); // root.md already exists in the fixture
    let r = create_note_at(&root, "root.md", "x", None);
    assert!(matches!(r, Err(VaultError::AlreadyExists)), "got {:?}", r);
    fs::remove_dir_all(&root).ok();
}

#[test]
fn create_folder_makes_dir() {
    let root = fixture();
    let node = create_folder_at(&root, "Inbox").unwrap();
    assert_eq!(node.kind, "folder");
    assert!(root.join("Inbox").is_dir());
    fs::remove_dir_all(&root).ok();
}

#[test]
fn rename_moves_file_on_disk() {
    let root = fixture();
    let res = rename_at(&root, "root.md", "renamed.md").unwrap();
    assert_eq!(res.old_rel, "root.md");
    assert_eq!(res.new_rel, "renamed.md");
    assert!(root.join("renamed.md").exists());
    assert!(!root.join("root.md").exists());
    fs::remove_dir_all(&root).ok();
}

#[test]
fn rename_onto_existing_errs() {
    let root = fixture();
    fs::write(root.join("taken.md"), "x").unwrap();
    let r = rename_at(&root, "root.md", "taken.md");
    assert!(matches!(r, Err(VaultError::AlreadyExists)), "got {:?}", r);
    fs::remove_dir_all(&root).ok();
}

#[test]
fn delete_permanent_removes() {
    let root = fixture();
    delete_at(&root, "root.md", "permanent").unwrap();
    assert!(!root.join("root.md").exists());
    fs::remove_dir_all(&root).ok();
}

#[test]
fn delete_trash_moves_under_dot_trash() {
    let root = fixture();
    delete_at(&root, "root.md", "trash").unwrap();
    assert!(!root.join("root.md").exists());
    assert!(root.join(".trash/root.md").exists());
    let names: Vec<String> = read_tree(&root)
        .unwrap()
        .into_iter()
        .map(|n| n.name)
        .collect();
    assert!(!names.iter().any(|n| n == "root.md"));
    fs::remove_dir_all(&root).ok();
}

#[test]
fn write_file_requires_existing_and_rejects_escape() {
    let root = fixture();
    assert!(matches!(
        write_file_at(&root, "nope.md", "x", None),
        Err(VaultError::NotFound)
    ));
    assert!(matches!(
        delete_at(&root, "../etc/passwd", "permanent"),
        Err(VaultError::InvalidPath(_))
    ));
    fs::remove_dir_all(&root).ok();
}

// ── mtime preservation on save (EH-0009 applyWriteOptions parity) ──
#[test]
fn write_with_some_mtime_restores_it() {
    let root = fixture();
    // root.md exists in the fixture. Pin an unmistakable fixed mtime.
    let pinned = 1_600_000_000_000u128; // 2020-09-17 in ms
    write_file_at(&root, "root.md", "pinned", Some(pinned)).unwrap();
    let st = fsio::stat_at(&root, "root.md").unwrap();
    assert_eq!(st.mtime_ms, pinned, "mtime should be the pinned value");
    fs::remove_dir_all(&root).ok();
}

#[test]
fn write_with_none_mtime_uses_now() {
    let root = fixture();
    let before = now_ms() as u128;
    write_file_at(&root, "root.md", "fresh", None).unwrap();
    let st = fsio::stat_at(&root, "root.md").unwrap();
    // Filesystem mtime resolution can truncate a few ms below the wall
    // clock read `before` took right before the write; a small tolerance
    // absorbs that without masking an actually-stale mtime.
    assert!(
        st.mtime_ms + 50 >= before,
        "None mtime should be ~now: before={before}, got {st:?}"
    );
    fs::remove_dir_all(&root).ok();
}

#[test]
fn create_note_with_some_mtime_restores_it() {
    let root = fixture();
    let pinned = 1_500_000_000_000u128; // 2017-07-14 in ms
    create_note_at(&root, "pinned.md", "x", Some(pinned)).unwrap();
    let st = fsio::stat_at(&root, "pinned.md").unwrap();
    assert_eq!(st.mtime_ms, pinned);
    fs::remove_dir_all(&root).ok();
}

// The plugin adapter's stat() tells a folder from a file by this flag,
// including dot-folders the frontend's file list never holds.
#[test]
fn stat_reports_whether_the_path_is_a_folder() {
    let root = fixture();
    fs::create_dir_all(root.join(".obsidian/icons")).unwrap();
    assert!(!fsio::stat_at(&root, "root.md").unwrap().is_dir);
    assert!(fsio::stat_at(&root, ".obsidian/icons").unwrap().is_dir);
    fs::remove_dir_all(&root).ok();
}

// ── case-insensitivity probe (EH-0009 testInsensitive parity) ──
#[test]
fn probe_case_insensitive_cleans_up_and_returns_platform_value() {
    let root = fixture();
    let result = fsio::probe_case_insensitive(&root);
    // macOS/Windows are case-insensitive; Linux (typical ext4) is not.
    // The contract we assert: the probe file is always removed and the
    // call never panics, returning the platform-expected value.
    #[cfg(target_os = "macos")]
    assert!(result, "macOS APFS should be case-insensitive");
    #[cfg(all(unix, not(target_os = "macos")))]
    assert!(!result, "Linux ext4 should be case-sensitive");
    #[cfg(windows)]
    assert!(result, "Windows NTFS should be case-insensitive");

    // No probe file left behind (it starts with .JASPERCASETEST-).
    let leftover: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".JASPERCASETEST-")
        })
        .collect();
    assert!(
        leftover.is_empty(),
        "probe file not cleaned up: {leftover:?}"
    );
    fs::remove_dir_all(&root).ok();
}

// ── Markdown parse module ──
#[test]
fn parse_extract_links_and_tags() {
    let md = "# Heading\n\nSome text [[Welcome]] and [[Notes/Other|Other]]\n\nA list:\n- item #tag1\n- another #tag2\n\n`[[not-a-link]]` #not-a-tag-in-code\n\n[[Unfinished";
    let meta = parse::extract(md);
    assert!(
        meta.wikilinks.contains(&"Welcome".to_owned()),
        "expected Welcome in wikilinks; got {:?}",
        meta.wikilinks
    );
    assert!(
        meta.wikilinks.contains(&"Notes/Other".to_owned()),
        "expected Notes/Other in wikilinks; got {:?}",
        meta.wikilinks
    );
    assert!(
        meta.tags.contains(&"tag1".to_owned()),
        "expected tag1 in tags; got {:?}",
        meta.tags
    );
    assert!(
        meta.tags.contains(&"tag2".to_owned()),
        "expected tag2 in tags; got {:?}",
        meta.tags
    );
}

#[test]
fn parse_extract_rejects_loose_tags() {
    // #18: `#` must be at a word boundary and the tag must have a non-digit.
    let md = "ok #real and mid-word abc#nope and url http://x.com#frag and numeric #123 end";
    let meta = parse::extract(md);
    assert!(meta.tags.contains(&"real".to_owned()), "{:?}", meta.tags);
    assert!(
        !meta.tags.iter().any(|t| t == "nope"),
        "mid-word tag leaked: {:?}",
        meta.tags
    );
    assert!(
        !meta.tags.iter().any(|t| t == "frag"),
        "url fragment became a tag: {:?}",
        meta.tags
    );
    assert!(
        !meta.tags.iter().any(|t| t == "123"),
        "numeric-only tag leaked: {:?}",
        meta.tags
    );
}

#[test]
fn parse_extract_nested_tags() {
    // #57: `/` is allowed for nested tags matching Obsidian (EH-0019).
    let md = "#todo/high and #status/active/wip";
    let meta = parse::extract(md);
    assert!(
        meta.tags.contains(&"todo/high".to_owned()),
        "nested tag todo/high missing: {:?}",
        meta.tags
    );
    assert!(
        meta.tags.contains(&"status/active/wip".to_owned()),
        "deeply nested tag missing: {:?}",
        meta.tags
    );
    // #123/abc has a letter, so it IS a valid nested tag.
    let mixed = "#123/abc";
    let meta2 = parse::extract(mixed);
    assert!(
        meta2.tags.contains(&"123/abc".to_owned()),
        "mixed nested tag should be valid: {:?}",
        meta2.tags
    );
    // #123/456 is all digits and slashes — no letter/hyphen/underscore.
    let numbers = "#123/456";
    let meta3 = parse::extract(numbers);
    assert!(
        meta3.tags.is_empty(),
        "numeric-only nested tag should be rejected: {:?}",
        meta3.tags
    );
}

#[test]
fn extract_frontmatter_requires_exact_fences() {
    // #23: a `----` thematic break must NOT be read as a frontmatter fence.
    let real = "---\nstatus: active\n---\nbody";
    assert_eq!(
        crate::parse::extract_frontmatter(real).and_then(|m| m.get("status").cloned()),
        Some("active".to_owned())
    );
    // Opener is a thematic break, not `---`.
    assert!(crate::parse::extract_frontmatter("----\nstatus: active\n----\nbody").is_none());
    // No closing `---` line at all.
    assert!(crate::parse::extract_frontmatter("---\nstatus: active\nbody").is_none());
}

#[test]
fn skip_frontmatter_closes_only_on_an_exact_fence_line() {
    use crate::parse::skip_frontmatter as skip;
    // A line that merely starts with `---` / `...` is not the fence.
    assert_eq!(skip("---\na: 1\n---x\n...y\nb: 2\n---\nbody\n"), "body\n");
    // `----` does not close it either, so this is not frontmatter at all,
    // matching `extract_frontmatter` (see the test above).
    let md = "---\nstatus: active\n----\nbody\n";
    assert_eq!(skip(md), md);
    // Both closing fences, LF and CRLF, still work.
    assert_eq!(skip("---\na: 1\n...\nbody"), "body");
    assert_eq!(skip("---\r\na: 1\r\n---\r\nbody"), "body");
    assert_eq!(skip("---\na: 1\n---"), "");
}

#[test]
fn extract_frontmatter_list_tags_flow_style() {
    // #57: YAML flow-style list `tags: [one, two]`.
    let fm = crate::parse::extract_frontmatter("---\ntags: [active, todo/high, draft]\n---\n")
        .expect("should parse");
    let tags = fm.get("tags").expect("tags key missing");
    assert!(tags.contains("active"), "{tags}");
    assert!(tags.contains("todo/high"), "{tags}");
    assert!(tags.contains("draft"), "{tags}");
}

#[test]
fn extract_frontmatter_list_tags_block_style() {
    // #57: YAML block-style list for tags.
    let md = "---\ntitle: Test\ntags:\n  - active\n  - todo/high\n  - draft\n---\n";
    let fm = crate::parse::extract_frontmatter(md).expect("should parse");
    assert_eq!(fm.get("title"), Some(&"Test".to_owned()));
    let tags = fm.get("tags").expect("tags key missing");
    assert!(tags.contains("active"), "{tags}");
    assert!(tags.contains("todo/high"), "{tags}");
    assert!(tags.contains("draft"), "{tags}");
}

#[test]
fn extract_frontmatter_list_aliases() {
    // #57: aliases key parsed as list.
    let fm = crate::parse::extract_frontmatter(
        "---\ntitle: Note\naliases: [Alias One, Alias Two]\n---\n",
    )
    .expect("should parse");
    let aliases = fm.get("aliases").expect("aliases missing");
    assert!(aliases.contains("Alias One"));
    assert!(aliases.contains("Alias Two"));
}

#[test]
fn parse_render_heading_list_wikilink() {
    let md = "# Hello\n\n- item one\n- item two\n\n[[Welcome]]";
    let html = parse::render(md, |target| {
        if target == "Welcome" {
            Some("Notes/Welcome.md".to_owned())
        } else {
            None
        }
    });
    assert!(html.contains("<h1>"), "expected <h1>; got: {}", html);
    assert!(html.contains("<li>"), "expected <li>; got: {}", html);
    assert!(
        html.contains("href=\"Notes/Welcome.md\""),
        "expected resolved wikilink href; got: {}",
        html
    );
}

#[test]
fn parse_render_unresolved_wikilink() {
    let md = "[[Nonexistent]]";
    let html = parse::render(md, |_| None);
    assert!(
        html.contains("data-wikilink=\"Nonexistent\""),
        "expected data-wikilink attr for unresolved link; got: {}",
        html
    );
    assert!(
        html.contains("wikilink-unresolved"),
        "expected wikilink-unresolved class; got: {}",
        html
    );
}

// ── XSS sanitization (§8): ammonia must strip raw HTML / handlers / dangerous
//    URIs from pulldown-cmark output while keeping the wikilink markup the
//    frontend depends on. Defense-in-depth — DOMPurify also runs frontend-side.

#[test]
fn parse_render_strips_script_tag() {
    // pulldown-cmark passes raw HTML through per CommonMark; ammonia must drop it.
    let md = "Hello\n\n<script>alert(1)</script>\n\nworld";
    let html = parse::render(md, |_| None);
    assert!(
        !html.contains("<script"),
        "<script> tag survived sanitization; got: {}",
        html
    );
    assert!(
        !html.contains("alert(1)"),
        "script body survived sanitization; got: {}",
        html
    );
    assert!(
        html.contains("Hello") && html.contains("world"),
        "surrounding markdown text was dropped; got: {}",
        html
    );
}

// ── MathJax lazy-load hook (§8): pulldown-cmark's ENABLE_MATH must be on so
//    `$...$`/`$$...$$` become `<span class="math math-inline/-display">TEX</span>`
//    (delimiters stripped) instead of passing `$` through as plain text — that
//    span is the frontend mathjax.js postprocessor's lazy-load selector gate.
//    The `class` attribute survives ammonia unstripped (see render()'s doc
//    comment: `class` is a generic allowed attribute with no value allowlist).

#[test]
fn parse_render_math_inline_emits_span_with_class() {
    let html = parse::render("Energy is $E=mc^2$ today.", |_| None);
    assert!(
        html.contains(r#"class="math math-inline""#),
        "inline math span/class missing; got: {}",
        html
    );
    assert!(
        html.contains("E=mc^2"),
        "raw TeX source missing from span; got: {}",
        html
    );
    // The `$` delimiters themselves are stripped by pulldown-cmark's emitter.
    assert!(
        !html.contains('$'),
        "`$` delimiter leaked into rendered HTML; got: {}",
        html
    );
}

#[test]
fn parse_render_math_display_emits_span_with_class() {
    let html = parse::render("$$\\sum_{i=0}^n i$$", |_| None);
    assert!(
        html.contains(r#"class="math math-display""#),
        "display math span/class missing; got: {}",
        html
    );
}

#[test]
fn parse_render_no_math_emits_no_math_span() {
    // Lazy-load gate sanity: a note with a literal `$` but no paired math
    // delimiter must NOT emit a `.math` span, or the frontend postprocessor's
    // selector-based lazy-load would fire (and load mathjax.min.js) for every
    // note mentioning a price.
    let html = parse::render("This costs $5, not math.", |_| None);
    assert!(
        !html.contains("class=\"math"),
        "unpaired `$` incorrectly produced a math span; got: {}",
        html
    );
}

#[test]
fn parse_render_strips_event_handler_attribute() {
    // An <img> with an onerror handler is the classic markdown-XSS payload.
    let md = "![x](y)\n\n<img src=x onerror=alert(1)>";
    let html = parse::render(md, |_| None);
    assert!(
        !html.contains("onerror"),
        "onerror handler survived sanitization; got: {}",
        html
    );
    assert!(
        !html.contains("alert(1)"),
        "handler body survived sanitization; got: {}",
        html
    );
}

#[test]
fn parse_render_keeps_wikilink_markup_through_sanitizer() {
    // Regression guard: the frontend styles broken links via the unresolved
    // anchor's class + data attr — the sanitizer must not strip them.
    let md = "[[Missing]]";
    let html = parse::render(md, |_| None);
    assert!(
        html.contains("class=\"wikilink-unresolved\""),
        "sanitizer stripped wikilink-unresolved class; got: {}",
        html
    );
    assert!(
        html.contains("data-wikilink=\"Missing\""),
        "sanitizer stripped data-wikilink attr; got: {}",
        html
    );
}

// ── Media embeds (§3/§8): `![[Target]]` resolves to `<img>` via the same
//    resolver wikilinks use; unresolved targets render a styled placeholder;
//    code blocks are skipped; and the ammonia config must let `audio`/`video`/
//    `source` tags + the `jasper-vault` scheme survive sanitization.

#[test]
fn parse_render_resolves_embed_to_img() {
    // `![[Welcome]]` with a resolver returning a vault-relative path should
    // produce an `<img>` whose `src` is that path (the frontend rewrites it to
    // `jasper-vault://…` after sanitization).
    let md = "before\n\n![[Welcome]]\n\nafter";
    let html = parse::render(md, |target| {
        if target == "Welcome" {
            Some("Notes/Welcome.md".to_owned())
        } else {
            None
        }
    });
    assert!(
        html.contains("<img"),
        "expected an <img> for the resolved embed; got: {}",
        html
    );
    assert!(
        html.contains("src=\"Notes/Welcome.md\""),
        "expected vault-relative src on the embed img; got: {}",
        html
    );
    assert!(
        !html.contains("![["),
        "embed syntax leaked through to output; got: {}",
        html
    );
}

#[test]
fn parse_render_resolves_embed_with_alias_as_alt() {
    // `![[Target|Alt]]` — the alias becomes the markdown image's alt text.
    let md = "![[photo|a nice photo]]";
    let html = parse::render(md, |_| Some("photo.png".to_owned()));
    assert!(
        html.contains("alt=\"a nice photo\""),
        "expected alias as alt text; got: {}",
        html
    );
    assert!(
        html.contains("src=\"photo.png\""),
        "expected resolved src; got: {}",
        html
    );
}

#[test]
fn parse_render_unresolved_embed_placeholder() {
    // `![[Missing]]` with no resolution should emit the styled placeholder,
    // NOT an `<img>` (so a broken embed doesn't render as a broken image icon).
    let md = "![[Missing]]";
    let html = parse::render(md, |_| None);
    assert!(
        !html.contains("<img"),
        "unresolved embed rendered an <img>; got: {}",
        html
    );
    assert!(
        html.contains("class=\"embed-unresolved\""),
        "expected embed-unresolved class; got: {}",
        html
    );
    assert!(
        html.contains("data-embed=\"Missing\""),
        "expected data-embed attr; got: {}",
        html
    );
}

#[test]
fn parse_render_embed_in_code_block_untouched() {
    // A `![[foo]]` inside a fenced code block must stay literal — the state
    // machine skips fenced blocks. Same for inline code spans.
    let md = "before\n\n```\n![[foo]]\n```\n\nafter `![[bar]]` baz";
    let html = parse::render(md, |t| Some(format!("{}.png", t)));
    assert!(
        !html.contains("<img"),
        "embed inside code block was rewritten to <img>; got: {}",
        html
    );
    // The literal text must survive (pulldown-cmark emits code verbatim).
    assert!(
        html.contains("![[foo]]"),
        "code-block embed text was dropped; got: {}",
        html
    );
    assert!(
        html.contains("![[bar]]"),
        "inline-code embed text was dropped; got: {}",
        html
    );
}

#[test]
fn parse_render_resolves_path_with_spaces() {
    // Regression: a resolved path containing a space must still produce an
    // <img>/<a> with the raw path in src/href. Markdown link syntax couldn't
    // carry a space without <…> bracketing (which pulldown then percent-encodes,
    // colliding with the frontend's own encode), so resolved links are emitted
    // as raw HTML instead. Spaces are the common case (downloaded media, multi-
    // word note titles), so this was a broken-for-most-files bug.
    let embed = parse::render("![[My Photo]]", |_| Some("Notes/My Photo.png".to_owned()));
    assert!(
        embed.contains("<img") && embed.contains("src=\"Notes/My Photo.png\""),
        "spaced embed path did not resolve to <img>; got: {}",
        embed
    );
    let link = parse::render("[[My Note]]", |_| Some("Notes/My Note.md".to_owned()));
    assert!(
        link.contains("<a") && link.contains("href=\"Notes/My Note.md\""),
        "spaced wikilink path did not resolve to <a>; got: {}",
        link
    );
}

#[test]
fn parse_render_alias_cannot_inject_destination() {
    // Security regression: a crafted alias must NOT be able to break out of the
    // generated markup and inject an attacker-chosen image/link destination.
    // `![[real.png|x](https://evil/track.png)]]` previously produced an <img>
    // whose src was the evil URL. With html-escaped raw-HTML emission the alias
    // is inert text and the src stays the resolved vault path.
    let html = parse::render("![[real.png|x](https://evil.example/track.png)]]", |_| {
        Some("Notes/real.png".to_owned())
    });
    // The evil URL may appear as inert alt text, but must NEVER be a live
    // src/href destination.
    assert!(
        !html.contains("src=\"https://evil") && !html.contains("href=\"https://evil"),
        "alias injected a live external destination; got: {}",
        html
    );
    assert!(
        html.contains("src=\"Notes/real.png\""),
        "embed did not keep the resolved vault src; got: {}",
        html
    );
}

#[test]
fn parse_render_inline_triple_backtick_does_not_swallow_later_links() {
    // Regression: an inline ```code``` (triple backticks mid-line) must NOT be
    // treated as a block-fence opener. Previously it wedged the scanner into
    // fenced mode with no same-line close, so every wikilink/embed after it
    // silently stopped resolving. A block fence is only recognized at a line
    // start now.
    let md = "Use ```code``` inline.\n\n[[MyNote]]";
    let html = parse::render(md, |_| Some("Notes/MyNote.md".to_owned()));
    assert!(
        html.contains("href=\"Notes/MyNote.md\""),
        "wikilink after an inline triple-backtick failed to resolve; got: {}",
        html
    );
}

#[test]
fn parse_render_audio_video_tags_survive_sanitizer() {
    // Raw `<audio>`/`<video>`/`<source>` in a markdown note must survive the
    // ammonia sanitize pass (they are NOT in ammonia's default tag set). Also
    // verifies the `jasper-vault` URL scheme survives — defensive insurance
    // for any raw-HTML `<img src="jasper-vault://…">` block a note contains.
    let md = "<audio src=\"song.mp3\" controls></audio>\n\
              <video src=\"clip.mp4\" controls></video>\n\
              <source src=\"clip.webm\">";
    let html = parse::render(md, |_| None);
    assert!(
        html.contains("<audio"),
        "audio tag was stripped by sanitizer; got: {}",
        html
    );
    assert!(
        html.contains("<video"),
        "video tag was stripped by sanitizer; got: {}",
        html
    );
    assert!(
        html.contains("<source"),
        "source tag was stripped by sanitizer; got: {}",
        html
    );
    assert!(
        html.contains("src=\"song.mp3\""),
        "audio src was stripped; got: {}",
        html
    );
    // The jasper-vault scheme must survive on any raw img src that uses it.
    let md2 = "<img src=\"jasper-vault://tok/photo.png\">";
    let html2 = parse::render(md2, |_| None);
    assert!(
        html2.contains("jasper-vault://tok/photo.png"),
        "jasper-vault scheme was stripped from img src; got: {}",
        html2
    );
}

#[test]
fn parse_render_keeps_deep_link_hrefs_but_not_javascript() {
    let html = parse::render(
        "[a](jasper://open?file=A) [b](obsidian://open?vault=V&file=B) [c](javascript:alert(1))",
        |_| None,
    );
    assert!(html.contains("href=\"jasper://open?file=A\""), "{html}");
    assert!(
        html.contains("href=\"obsidian://open?vault=V&amp;file=B\""),
        "{html}"
    );
    assert!(!html.contains("javascript:"), "{html}");
}

#[test]
fn parse_render_embeds_and_wikilinks_coexist() {
    // Guards the embed-before-wikilink ordering: a note with both an embed and
    // a wikilink to the same target resolves each correctly (embed → `<img>`,
    // wikilink → `<a>`). If wikilinks ran first, the embed's `![[X]]` would be
    // left as `!` + a resolved link, mangling it.
    let md = "![[photo.png]] and [[photo.png]]";
    let html = parse::render(md, |t| {
        if t == "photo.png" {
            Some("photo.png".to_owned())
        } else {
            None
        }
    });
    assert!(
        html.contains("<img") && html.contains("src=\"photo.png\""),
        "embed did not resolve to <img>; got: {}",
        html
    );
    assert!(
        html.contains("<a") && html.contains("href=\"photo.png\""),
        "wikilink did not resolve to <a>; got: {}",
        html
    );
}

// ── Watcher batch filtering ──
#[test]
fn coalescing_suppresses_echo_paths_in_batch() {
    let now = Instant::now();

    let expired_time = now
        .checked_sub(ECHO_WINDOW + Duration::from_millis(100))
        .unwrap_or(now);
    let recently_written = vec![
        ("Notes/app-written.md".to_owned(), now),
        ("Notes/expired.md".to_owned(), expired_time),
    ];

    let batch: Vec<(&'static str, String)> = vec![
        ("modified", "Notes/app-written.md".to_owned()),
        ("modified", "Notes/app-written.md".to_owned()),
        ("modified", "Notes/external.md".to_owned()),
        ("created", ".jasper-tmp-abc".to_owned()),
        ("modified", "Notes/expired.md".to_owned()),
    ];

    let emitted = filter_watcher_batch(&batch, &recently_written, now);

    assert!(
        emitted.iter().all(|(_, p)| p != "Notes/app-written.md"),
        "fresh echo path should be fully suppressed; got {:?}",
        emitted
    );
    let ext_count = emitted
        .iter()
        .filter(|(_, p)| p == "Notes/external.md")
        .count();
    assert_eq!(
        ext_count, 1,
        "external.md should emit once; got {:?}",
        emitted
    );
    assert!(
        emitted.iter().all(|(_, p)| !p.starts_with('.')),
        "hidden path should be dropped; got {:?}",
        emitted
    );
    let expired_count = emitted
        .iter()
        .filter(|(_, p)| p == "Notes/expired.md")
        .count();
    assert_eq!(
        expired_count, 1,
        "expired echo entry should pass through; got {:?}",
        emitted
    );
}

// ── Settings serialisation ──
#[test]
fn settings_serialize_round_trip() {
    let original = Settings {
        insider: true,
        vault_path: "/tmp/my_vault".to_owned(),
        ..Default::default()
    };
    let json = serde_json::to_string(&original).expect("serialize");
    assert!(json.contains("/tmp/my_vault"), "vault_path present: {json}");
    assert!(json.contains("insider"), "insider flag present: {json}");
    // Appearance is per-vault now — it must not appear in the global file.
    assert!(!json.contains("accent_color"), "no appearance: {json}");

    let parsed: Settings = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed, original);
}

#[test]
fn settings_forward_compat_missing_key() {
    let partial = r##"{"insider": true}"##;
    let s: Settings = serde_json::from_str(partial).expect("deserialize partial");
    assert!(s.insider);
    assert!(!s.update_disabled);
    assert_eq!(s.vault_path, "");
}

#[test]
fn settings_save_load_with_tempfile() {
    let dir = unique_dir("settings");
    std::fs::create_dir_all(&dir).unwrap();
    let settings_file = dir.join("settings.json");

    let settings = Settings {
        disable_gpu: true,
        vault_path: "/Users/test/vault".to_owned(),
        ..Default::default()
    };
    let json = serde_json::to_string_pretty(&settings).unwrap();
    let tmp = settings_file.with_extension("json.tmp");
    std::fs::write(&tmp, &json).unwrap();
    std::fs::rename(&tmp, &settings_file).unwrap();

    let raw = std::fs::read_to_string(&settings_file).unwrap();
    let loaded: Settings = serde_json::from_str(&raw).unwrap();
    assert_eq!(loaded, settings);

    std::fs::remove_dir_all(&dir).ok();
}

// ── Per-vault config file classifier (hot-reload, EH-0015 §2) ──
#[test]
fn is_config_file_matches_exact_config_paths() {
    assert!(is_config_file(".jasper/app.json"));
    assert!(is_config_file(".jasper/appearance.json"));
}

#[test]
fn is_config_file_rejects_non_config_paths() {
    // Other .jasper files and plugin data are NOT hot-reload targets.
    assert!(!is_config_file(".jasper/workspace.json"));
    assert!(!is_config_file(".jasper/community-plugins.json"));
    assert!(!is_config_file(".jasper/plugins/dataview/data.json"));
    assert!(!is_config_file(".jasper/snippets/dark.css"));
    // hotkeys.json is excluded too: vault_config::load doesn't read it yet,
    // so treating it as hot-reload-triggering would be a pure no-op.
    assert!(!is_config_file(".jasper/hotkeys.json"));
    // Regular vault files.
    assert!(!is_config_file("Notes/Welcome.md"));
    assert!(!is_config_file("app.json")); // not under .jasper/
    assert!(!is_config_file(""));
}

// ═════════════════════════════════════════════════════════════════
// jasper-vault:// protocol handler (EH-0003)
// ═════════════════════════════════════════════════════════════════
//
// The handler's resolution logic lives in [`build_vault_response`], a pure
// fn of (uri, range, token, root) → Response, so it tests without a Tauri
// runtime. These cover the TODO §3 acceptance matrix: token gate,
// CVE-2023-2110 path-traversal guardrail, 404, and HTTP Range/206.

const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef";

// Small helper: a canonical temp vault with one image + one text file.
fn vault_with_image() -> PathBuf {
    let root = unique_dir("vault_uri");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("pic.png"),
        b"PNG_BODY_100_BYTES_______________________________",
    )
    .unwrap();
    fs::write(root.join("note.md"), b"# hello").unwrap();
    // canonicalize so resolve_in_vault's prefix check passes.
    root.canonicalize().unwrap()
}

fn status(res: &Response<Vec<u8>>) -> u16 {
    res.status().as_u16()
}

#[test]
fn vault_uri_rel_path_parses_token_and_decodes_path() {
    let (token, path) = vault_uri_rel_path("jasper-vault://abc/Notes/a%20b.png?mtime=123").unwrap();
    assert_eq!(token, "abc");
    assert_eq!(path, "Notes/a b.png"); // %20 decoded, query dropped
}

#[test]
fn vault_uri_rel_path_drops_fragment() {
    let (token, path) = vault_uri_rel_path("jasper-vault://tok/x.md#frag").unwrap();
    assert_eq!(token, "tok");
    assert_eq!(path, "x.md");
}

#[test]
fn vault_uri_rel_path_rejects_no_path() {
    // Token but no trailing path segment.
    assert!(vault_uri_rel_path("jasper-vault://tok").is_none());
}

#[test]
fn vault_uri_rel_path_rejects_wrong_scheme() {
    assert!(vault_uri_rel_path("http://tok/x.png").is_none());
}

#[test]
fn build_response_serves_file_on_valid_token() {
    let root = vault_with_image();
    let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png");
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 200);
    assert_eq!(
        res.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    // Security headers always present.
    assert_eq!(
        res.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        "tauri://localhost"
    );
    assert_eq!(res.headers().get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
    assert_eq!(res.headers().get(header::ACCEPT_RANGES).unwrap(), "bytes");
    // #33: CSP sandbox + nosniff on every response.
    assert_eq!(
        res.headers().get("Content-Security-Policy").unwrap(),
        "sandbox"
    );
    assert_eq!(
        res.headers().get("X-Content-Type-Options").unwrap(),
        "nosniff"
    );
    assert!(!res.body().is_empty());
}

#[test]
fn build_response_rejects_wrong_token_with_403() {
    let root = vault_with_image();
    let uri = "jasper-vault://WRONGTOKEN/pic.png".to_string();
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 403);
    // 403 must NOT leak the body / confirm the file exists.
    assert!(res.body().is_empty());
}

#[test]
fn build_response_rejects_traversal_with_400() {
    // CVE-2023-2110 guardrail: ../ must not escape the vault.
    let root = vault_with_image();
    let uri = format!("jasper-vault://{TEST_TOKEN}/../../../etc/passwd");
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 400);
}

#[test]
fn build_response_rejects_absolute_path_with_400() {
    let root = vault_with_image();
    // An absolute path is not a valid vault-relative component. `%2F`
    // percent-decodes to '/', so the rel-path becomes `/etc/passwd` — an
    // absolute path that resolve_in_vault refuses outright (before any FS
    // touch). This is the CVE-2023-2110 "app://local/<abs>" guardrail.
    let uri = format!("jasper-vault://{TEST_TOKEN}/%2Fetc%2Fpasswd");
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 400);
}

#[test]
fn build_response_404_for_missing_file() {
    let root = vault_with_image();
    let uri = format!("jasper-vault://{TEST_TOKEN}/nope.png");
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 404);
    assert!(res.body().is_empty());
}

#[test]
fn build_response_serves_partial_range_206() {
    // Make a deterministic 100-byte file so range math is exact.
    let root = unique_dir("vault_range");
    fs::create_dir_all(&root).unwrap();
    let body: Vec<u8> = (0..100u8).collect();
    fs::write(root.join("data.bin"), &body).unwrap();
    let root = root.canonicalize().unwrap();

    let uri = format!("jasper-vault://{TEST_TOKEN}/data.bin");
    let res = build_vault_response(&uri, Some("bytes=0-9"), TEST_TOKEN, &root);
    assert_eq!(status(&res), 206);
    assert_eq!(
        res.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 0-9/100"
    );
    assert_eq!(res.headers().get(header::CONTENT_LENGTH).unwrap(), "10");
    assert_eq!(res.body(), &(0..10u8).collect::<Vec<u8>>());
}

#[test]
fn build_response_serves_open_ended_range_206() {
    let root = unique_dir("vault_range2");
    fs::create_dir_all(&root).unwrap();
    let body: Vec<u8> = (0..100u8).collect();
    fs::write(root.join("data.bin"), &body).unwrap();
    let root = root.canonicalize().unwrap();

    let uri = format!("jasper-vault://{TEST_TOKEN}/data.bin");
    let res = build_vault_response(&uri, Some("bytes=10-"), TEST_TOKEN, &root);
    assert_eq!(status(&res), 206);
    assert_eq!(
        res.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 10-99/100"
    );
    assert_eq!(res.body().len(), 90);
}

#[test]
fn build_response_serves_suffix_range_206() {
    let root = unique_dir("vault_range3");
    fs::create_dir_all(&root).unwrap();
    let body: Vec<u8> = (0..100u8).collect();
    fs::write(root.join("data.bin"), &body).unwrap();
    let root = root.canonicalize().unwrap();

    let uri = format!("jasper-vault://{TEST_TOKEN}/data.bin");
    // Last 5 bytes.
    let res = build_vault_response(&uri, Some("bytes=-5"), TEST_TOKEN, &root);
    assert_eq!(status(&res), 206);
    assert_eq!(
        res.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 95-99/100"
    );
    assert_eq!(res.body(), &(95..100u8).collect::<Vec<u8>>());
}

#[test]
fn build_response_malformed_range_is_416() {
    let root = vault_with_image();
    let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png");
    let res = build_vault_response(&uri, Some("bytes=abc"), TEST_TOKEN, &root);
    assert_eq!(status(&res), 416);
    assert!(res.body().is_empty());
}

#[test]
fn build_response_range_past_eof_is_416() {
    let root = vault_with_image();
    let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png");
    // Start beyond the (small) file.
    let res = build_vault_response(&uri, Some("bytes=999999-"), TEST_TOKEN, &root);
    assert_eq!(status(&res), 416);
}

#[test]
fn build_response_custom_uri_protocol_can_handle_spaces_in_path() {
    let root = unique_dir("vault_uri_space");
    fs::create_dir_all(root.join("Sub Folder")).unwrap();
    fs::write(
        root.join("Sub Folder/my pic.png"),
        b"PNG_BODY_100_BYTES_______________________________",
    )
    .unwrap();
    let root = root.canonicalize().unwrap();

    let uri = format!("jasper-vault://{TEST_TOKEN}/Sub%20Folder/my%20pic.png");
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 200);
    assert_eq!(
        res.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert!(!res.body().is_empty());
}

#[test]
fn build_response_strips_query_and_fragment_before_resolve() {
    let root = vault_with_image();
    let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png?mtime=42#x");
    let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
    assert_eq!(status(&res), 200);
}

#[test]
fn mime_for_ext_covers_common_embeds() {
    assert_eq!(mime_for_ext("a.png"), "image/png");
    assert_eq!(mime_for_ext("a.JPG"), "image/jpeg"); // case-insensitive
    assert_eq!(mime_for_ext("song.mp3"), "audio/mpeg");
    assert_eq!(mime_for_ext("clip.mp4"), "video/mp4");
    assert_eq!(mime_for_ext("doc.pdf"), "application/pdf");
    assert_eq!(mime_for_ext("note.md"), "text/markdown; charset=utf-8");
    assert_eq!(mime_for_ext("noext"), "application/octet-stream");
}

#[test]
fn mime_for_ext_dotless_name_matching_a_known_token_is_not_misidentified() {
    // A vault-root file with no extension at all must fall through to the
    // default, even if its bare name happens to equal a known token —
    // there's no dot, so there's no extension to match on.
    assert_eq!(mime_for_ext("pdf"), "application/octet-stream");
    assert_eq!(mime_for_ext("png"), "application/octet-stream");
    // A dot in a DIRECTORY segment (but not the filename) must not leak
    // through either.
    assert_eq!(mime_for_ext("notes.old/pdf"), "application/octet-stream");
    // A trailing dot with nothing after it has an empty extension.
    assert_eq!(mime_for_ext("file."), "application/octet-stream");
}

#[test]
fn parse_byte_range_closed_interval() {
    let r = parse_byte_range("bytes=0-9", 100).unwrap();
    assert_eq!(r, ByteRange { start: 0, end: 9 });
}

#[test]
fn parse_byte_range_clamps_end_past_eof() {
    // RFC 7233: end beyond total is served to EOF, not an error.
    let r = parse_byte_range("bytes=10-1000", 100).unwrap();
    assert_eq!(r, ByteRange { start: 10, end: 99 });
}

#[test]
fn parse_byte_range_suffix() {
    let r = parse_byte_range("bytes=-20", 100).unwrap();
    assert_eq!(r, ByteRange { start: 80, end: 99 });
}

#[test]
fn parse_byte_range_rejects_garbage() {
    assert!(parse_byte_range("bytes=abc", 100).is_none());
    assert!(parse_byte_range("bytes=-", 100).is_none());
    assert!(parse_byte_range("items=0-9", 100).is_none()); // wrong unit
                                                           // start > end
    assert!(parse_byte_range("bytes=50-40", 100).is_none());
}

#[test]
fn percent_decode_path_handles_spaces_and_unicode() {
    assert_eq!(percent_decode_path("a%20b.png"), "a b.png");
    assert_eq!(percent_decode_path("caf%C3%A9.md"), "café.md");
    // Non-% passes through unchanged.
    assert_eq!(percent_decode_path("plain/note.md"), "plain/note.md");
    // Incomplete escape is left literal (not an error).
    assert_eq!(percent_decode_path("a%2"), "a%2");
}

#[test]
fn new_session_token_is_32_lowercase_hex_and_unique() {
    let a = new_session_token();
    let b = new_session_token();
    assert_eq!(a.len(), 32, "token must be 32 hex chars");
    assert!(
        a.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "token must be lowercase hex: {a}"
    );
    assert_ne!(a, b, "consecutive tokens must differ (CSPRNG)");
}

#[test]
fn render_skips_frontmatter_wikilinks_and_strips_comments() {
    let md = "---\nrel: [[Hidden]]\n---\nbody [[Other]] %%secret%% end\n";
    let html = crate::parse::render(md, |_| Some("x.md".into()));
    assert!(!html.contains("href=\"x.md\">Hidden"));
    assert!(html.contains(">Other</a>"));
    assert!(!html.contains("secret"));
    // `%%%%` must not swallow the document.
    let html = crate::parse::render("a %%%% b [[Other]]\n", |_| Some("x.md".into()));
    assert!(html.contains(">Other</a>"));
    // Odd `%%` inside inline code must not prevent stripping real `%%comment%%`.
    let html = crate::parse::render("`%%` and %%hidden%% visible\n", |_| None);
    assert!(html.contains("<code>%%</code>"), "{html}");
    assert!(!html.contains("hidden"), "{html}");
    assert!(html.contains("visible"), "{html}");
}

#[test]
fn render_image_width_footnote_and_invert() {
    let html = crate::parse::render(
        "![[a.png|200]] ![[b.png#invert]]\n\n![200](https://x/y.png)\n\nt[^1]\n\n[^1]: note\n",
        |t| Some(t.to_string()),
    );
    assert!(html.contains("width=\"200\""));
    assert!(html.contains("img-invert"));
    assert!(html.contains("footnote"));
}

#[test]
fn render_invert_strips_hint_and_coexists_with_width() {
    use std::cell::RefCell;
    let seen = RefCell::new(Vec::<String>::new());
    let html = crate::parse::render(
        "![[a.png#invert|300]] ![[b.png#invert]] ![[c.png]]\n",
        |t| {
            seen.borrow_mut().push(t.to_string());
            Some(format!("img/{t}"))
        },
    );
    // The resolver never sees the display hint.
    assert_eq!(*seen.borrow(), vec!["a.png", "b.png", "c.png"]);
    assert!(
        html.contains(r#"src="img/a.png" alt="" class="img-invert" width="300""#),
        "{html}"
    );
    assert!(
        html.contains(r#"src="img/b.png" alt="b.png" class="img-invert""#),
        "{html}"
    );
    assert!(!html.contains("#invert"), "{html}");
    assert_eq!(html.matches("img-invert").count(), 2, "{html}");
    // Non-image targets keep `#invert` as a heading anchor (no class).
    let html = crate::parse::render("![[Note#invert]]\n", |t| Some(t.to_string()));
    assert!(!html.contains("img-invert"), "{html}");
}

#[test]
fn unclosed_fence_does_not_hide_later_links() {
    let doc = crate::parse::extract("```\nnot closed\n[[Later]] #tag\n");
    assert_eq!(doc.wikilinks, vec!["Later".to_string()]);
}

#[test]
fn search_is_accent_and_translit_insensitive() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "Visit Łódź for a café\nStraße\n").unwrap();
    let q = crate::search::parse_query("lodz cafe");
    assert_eq!(
        crate::search::search_vault(dir.path(), &q, &[], &|| false).total,
        1
    );
    let q = crate::search::parse_query("strasse");
    assert_eq!(
        crate::search::search_vault(dir.path(), &q, &[], &|| false).total,
        1
    );
    // Letters with two marks.
    std::fs::write(dir.path().join("b.md"), "Phở Việt Nam tiệm\n").unwrap();
    let q = crate::search::parse_query("pho Viet tiem");
    assert_eq!(
        crate::search::search_vault(dir.path(), &q, &[], &|| false).total,
        1
    );
}

#[test]
fn resolver_matches_nfd_filename_with_nfc_link() {
    let files = ["caf\u{65}\u{301}.md"];
    assert_eq!(
        crate::metadata::resolve_target("caf\u{e9}", &files),
        Some(files[0].to_string())
    );
    let files = ["Vie\u{323}\u{302}t.md"];
    assert_eq!(
        crate::metadata::resolve_target("Việt", &files),
        Some(files[0].to_string())
    );
}

#[test]
fn canvas_links_reach_backlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("B.md"), "hi\n").unwrap();
    std::fs::write(
        root.join("c.canvas"),
        r#"{"nodes":[{"id":"1","type":"file","file":"B.md"},{"id":"2","type":"text","text":"see [[B]]"}]}"#,
    )
    .unwrap();
    let cache = crate::metadata::MetadataCache::build(&root).unwrap();
    assert!(cache
        .backlinks("B.md")
        .iter()
        .any(|b| b.source_path == "c.canvas"));
}
