//! Cut the part of a note named by `#Heading` or `#^block-id`.

/// The section or block of `markdown` that `subpath` (without the leading `#`)
/// names, or an empty string when it is not there.
pub fn slice_subpath(markdown: &str, subpath: &str) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    match subpath.strip_prefix('^') {
        Some(id) => block(&lines, id),
        None => section(&lines, subpath),
    }
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && rest.starts_with([' ', '\t'])).then(|| (level, rest.trim()))
}

fn section(lines: &[&str], subpath: &str) -> String {
    // `#A#B` names heading B; only the last part is matched.
    let want = subpath
        .rsplit('#')
        .next()
        .unwrap_or(subpath)
        .trim()
        .to_lowercase();
    let mut fenced = false;
    let mut start: Option<(usize, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
        }
        let Some((level, text)) = heading(line).filter(|_| !fenced) else {
            continue;
        };
        match start {
            Some((from, top)) if level <= top => return lines[from..i].join("\n"),
            None if text.to_lowercase() == want => start = Some((i, level)),
            _ => {}
        }
    }
    start.map_or_else(String::new, |(from, _)| lines[from..].join("\n"))
}

fn is_list_item(line: &str) -> bool {
    let t = line.trim_start();
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    ["- ", "* ", "+ "].iter().any(|m| t.starts_with(m))
        || (digits > 0 && t[digits..].starts_with(". "))
}

fn block(lines: &[&str], id: &str) -> String {
    let marker = format!("^{id}");
    let Some(at) = lines.iter().position(|l| {
        let l = l.trim_end();
        l == marker || l.ends_with(&format!(" {marker}"))
    }) else {
        return String::new();
    };
    let own_line = lines[at].trim() == marker;
    if !own_line && is_list_item(lines[at]) {
        return lines[at]
            .trim()
            .trim_end_matches(&marker)
            .trim_end()
            .to_owned();
    }
    // A marker alone on a line labels the block above it (tables, quotes).
    let mut end = at + 1;
    if own_line {
        end = at;
        while end > 0 && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
    }
    let mut from = end;
    while from > 0 && !lines[from - 1].trim().is_empty() && heading(lines[from - 1]).is_none() {
        from -= 1;
    }
    let text = lines[from..end].join("\n");
    text.trim_end()
        .strip_suffix(&marker)
        .map_or_else(|| text.clone(), |s| s.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::slice_subpath;

    const MD: &str = "# A\nintro\n\n## B\nfirst line\nsecond ^p1\n\n- one\n- two ^li\n\n| x |\n| - |\n\n^tbl\n## C\nend";

    #[test]
    fn cuts_sections_and_blocks() {
        assert!(slice_subpath(MD, "B").starts_with("## B\nfirst"));
        assert!(!slice_subpath(MD, "b").contains("## C"));
        assert_eq!(slice_subpath(MD, "^p1"), "first line\nsecond");
        assert_eq!(slice_subpath(MD, "^li"), "- two");
        assert_eq!(slice_subpath(MD, "^tbl"), "| x |\n| - |");
        assert_eq!(slice_subpath(MD, "nope"), "");
    }
}
