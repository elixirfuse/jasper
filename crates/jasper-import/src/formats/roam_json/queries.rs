//! Roam query conversion (port of `roam/queries.ts`).
//!
//! A Roam query — `{{query: {and: [[A]] [[B]]}}}` — becomes a query code
//! block the destination vault can evaluate: the clause groups map to
//! space-separated terms, `or` becomes `OR`, and `not` becomes an
//! exclusion. A clause the vault cannot express (say, a `{between:}`) is
//! left exactly as Roam wrote it, or dropped entirely when the import is
//! told to drop queries. Queries inside inline code are examples, not
//! queries, and stay as written.

use super::codescope::outside_code_spans;

/// `{{(?:\[\[query\]\]|query)\s*:` — the head of a query component,
/// case-insensitive. Returns the byte length of the matched head.
fn query_head_len(text: &str) -> Option<usize> {
    if !text.starts_with("{{") {
        return None;
    }
    let rest = &text[2..];
    let after = if rest
        .get(..9)
        .is_some_and(|head| head.eq_ignore_ascii_case("[[query]]"))
    {
        9
    } else if rest
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("query"))
    {
        5
    } else {
        return None;
    };
    let rest = &rest[after..];
    let ws = rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
    let rest = &rest[ws..];
    if rest.starts_with(':') {
        Some(2 + after + ws + 1)
    } else {
        None
    }
}

/// Deepest `{and:}`/`{or:}`/`{not:}` nesting translated.
const MAX_GROUP_DEPTH: usize = 32;

/// The matching `}` for the `{` at `from`, counting depth
/// (`matchingBrace`). Byte index of the closer, or `None`.
fn matching_brace(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    for (at, b) in bytes[from..].iter().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(from + at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Convert every query in the text (`convertRoamQueries`). Inline code
/// spans are left alone.
#[cfg(test)]
pub(crate) fn convert_roam_queries(block_text: &str, drop: bool) -> String {
    convert_roam_queries_beside(block_text, drop, (false, false))
}

/// [`convert_roam_queries`] for a slice of a block: `beside` says whether
/// inline code stands before and after it on the same line.
pub(crate) fn convert_roam_queries_beside(
    block_text: &str,
    drop: bool,
    beside: (bool, bool),
) -> String {
    outside_code_spans(block_text, |segment| rewrite_queries(segment, drop, beside))
}

fn rewrite_queries(text: &str, drop: bool, beside: (bool, bool)) -> String {
    let mut result = String::new();
    let mut rest = text;

    loop {
        let Some(opens_at) = find_query_head(rest) else {
            result.push_str(rest);
            return result;
        };
        let Some(closes_at) = matching_brace(rest, opens_at) else {
            result.push_str(rest);
            return result;
        };
        let whole = &rest[opens_at..closes_at + 1];
        // `{{query: ...}}` minus the outer braces; the clause follows the
        // first `:`.
        let Some(named) = whole.strip_prefix("{{").and_then(|s| s.strip_suffix("}}")) else {
            result.push_str(&rest[..closes_at + 1]);
            rest = &rest[closes_at + 1..];
            continue;
        };
        let search = if drop {
            None
        } else {
            match named.find(':') {
                Some(colon) => translate_clause(&named[colon + 1..]),
                None => None,
            }
        };
        if let Some(search) = search {
            result.push_str(&rest[..opens_at]);
            // A fence only opens at the start of a line and only closes
            // alone on one.
            let line = result.trim_end_matches([' ', '\t']).len();
            let after_text = match result[..line].chars().next_back() {
                Some(c) => c != '\n',
                None => beside.0,
            };
            if after_text {
                result.truncate(line);
                result.push('\n');
            }
            result.push_str("```query\n");
            result.push_str(&search);
            result.push_str("\n```");
            let tail = rest[closes_at + 1..].trim_start_matches([' ', '\t']);
            let before_text = match tail.chars().next() {
                Some(c) => c != '\n',
                None => beside.1,
            };
            if before_text {
                result.push('\n');
                rest = tail;
                continue;
            }
        } else if drop {
            result.push_str(&rest[..opens_at]);
        } else {
            result.push_str(&rest[..closes_at + 1]);
        }
        rest = &rest[closes_at + 1..];
    }
}

/// Byte index of the first query head in `text`.
fn find_query_head(text: &str) -> Option<usize> {
    let mut probe = 0usize;
    while probe < text.len() {
        if query_head_len(&text[probe..]).is_some() {
            return Some(probe);
        }
        probe += text[probe..].chars().next().map_or(1, |c| c.len_utf8());
    }
    None
}

/// The clause becomes `block:(...)` when it translates; `None` otherwise
/// (`translateClause`).
fn translate_clause(clause: &str) -> Option<String> {
    let translated = translate_group(clause.trim(), 0)?;
    Some(format!("block:({translated})"))
}

/// `{and: ...}` / `{or: ...}` / `{not: ...}` groups translate to a
/// space-separated, `OR`-joined, or `-`-prefixed term list
/// (`translateGroup`, matching `^\{\s*(and|or|not)\s*:([\s\S]*)\}$` on
/// the trimmed group). Any other shape fails.
fn translate_group(group: &str, depth: usize) -> Option<String> {
    // Each nested group recurses once (and rescans its body for braces):
    // a hostile query nested thousands deep overflowed the stack, an
    // uncatchable abort. Past the cap the query is left as written, like
    // any clause the vault cannot express.
    if depth >= MAX_GROUP_DEPTH {
        return None;
    }
    let trimmed = group.trim();
    if !trimmed.ends_with('}') {
        return None;
    }
    let rest = trimmed.strip_prefix('{')?;
    let rest = rest.trim_start();
    // The operator word.
    let word_len: usize = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .map(char::len_utf8)
        .sum();
    if word_len == 0 {
        return None;
    }
    let word = &rest[..word_len];
    if !matches!(word.to_ascii_lowercase().as_str(), "and" | "or" | "not") {
        return None;
    }
    let rest = rest[word_len..].trim_start();
    let after_colon = rest.strip_prefix(':')?;
    // `([\s\S]*)\}` — the body runs to the group's final `}`, which the
    // `ends_with` check above guarantees is the trimmed string's last byte.
    let body = &after_colon[..after_colon.len() - 1];
    let terms = split_terms(body)?;
    if terms.is_empty() {
        return None;
    }
    let mut translated = Vec::with_capacity(terms.len());
    for term in terms {
        if !term.starts_with('{') {
            translated.push(term.to_string());
            continue;
        }
        let nested = translate_group(term, depth + 1)?;
        translated.push(format!("({nested})"));
    }
    match word.to_ascii_lowercase().as_str() {
        "and" => Some(translated.join(" ")),
        "or" => Some(translated.join(" OR ")),
        _ => Some(
            translated
                .iter()
                .map(|term| format!("-{term}"))
                .collect::<Vec<_>>()
                .join(" "),
        ),
    }
}

/// `{...}` groups, `[[page]]` references, `((block))` references, and
/// `#tags` are terms; anything else fails (`splitTerms`).
fn split_terms(body: &str) -> Option<Vec<&str>> {
    let mut terms = Vec::new();
    let mut at = 0usize;

    while at < body.len() {
        let c = body[at..].chars().next().unwrap();
        if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        }
        if c == '{' {
            let closes = matching_brace(body, at)?;
            terms.push(&body[at..closes + 1]);
            at = closes + 1;
            continue;
        }
        let pair = if body[at..].starts_with("[[") {
            Some("]]")
        } else if body[at..].starts_with("((") {
            Some("))")
        } else {
            None
        };
        if let Some(pair) = pair {
            let closes = body[at..].find(pair)? + at;
            terms.push(&body[at..closes + pair.len()]);
            at = closes + pair.len();
            continue;
        }
        // `#[^\s{}[\]()]+`
        if c == '#' {
            let len = body[at + 1..]
                .chars()
                .take_while(|c| {
                    !c.is_whitespace() && !matches!(c, '{' | '}' | '[' | ']' | '(' | ')')
                })
                .map(|c| c.len_utf8())
                .sum::<usize>();
            if len == 0 {
                return None;
            }
            terms.push(&body[at..at + 1 + len]);
            at += 1 + len;
            continue;
        }
        return None;
    }
    Some(terms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_and_or_not() {
        assert_eq!(
            convert_roam_queries("{{query: {and: [[A]] [[B]]}}}", false),
            "```query\nblock:([[A]] [[B]])\n```"
        );
        assert_eq!(
            convert_roam_queries("{{[[query]]: {and: [[A]]}}}", false),
            "```query\nblock:([[A]])\n```"
        );
        assert_eq!(
            convert_roam_queries("{{query: {or: [[A]] [[B]]}}}", false),
            "```query\nblock:([[A]] OR [[B]])\n```"
        );
        assert_eq!(
            convert_roam_queries("{{query: {not: [[A]]}}}", false),
            "```query\nblock:(-[[A]])\n```"
        );
    }

    #[test]
    fn nests_clauses_in_parentheses() {
        assert_eq!(
            convert_roam_queries("{{query: {and: [[A]] {or: [[B]] [[C]]}}}}", false),
            "```query\nblock:([[A]] ([[B]] OR [[C]]))\n```"
        );
        assert_eq!(
            convert_roam_queries("{{query: {and: [[A]] {not: [[B]] }}}}", false),
            "```query\nblock:([[A]] (-[[B]]))\n```"
        );
    }

    #[test]
    fn tags_are_terms_like_any_other() {
        assert_eq!(
            convert_roam_queries("{{query: {and: #done [[A]]}}}", false),
            "```query\nblock:(#done [[A]])\n```"
        );
    }

    #[test]
    fn inexpressible_queries_stay_as_roam_wrote_them() {
        assert_eq!(
            convert_roam_queries(
                "{{query: {between: [[January 1st, 2021]] [[today]] }}}",
                false
            ),
            "{{query: {between: [[January 1st, 2021]] [[today]] }}}"
        );
        let partly = "{{query: {and: [[A]] {between: [[x]] [[y]]}}}}";
        assert_eq!(convert_roam_queries(partly, false), partly);
    }

    #[test]
    fn queries_in_backticks_are_examples_not_queries() {
        let documented = "write it as `{{query: {and: [[A]] [[B]]}}}` in a block";
        assert_eq!(convert_roam_queries(documented, false), documented);
    }

    #[test]
    fn two_queries_in_one_block_both_convert() {
        assert_eq!(
            convert_roam_queries("{{query: {and: [[A]]}}} and {{query: {and: [[B]]}}}", false),
            "```query\nblock:([[A]])\n```\nand\n```query\nblock:([[B]])\n```"
        );
    }

    #[test]
    fn dropping_removes_the_query_entirely() {
        assert_eq!(
            convert_roam_queries("before {{query: {and: [[A]]}}} after", true),
            "before  after"
        );
        assert_eq!(
            convert_roam_queries("{{query: {between: [[a]] [[b]]}}}", true),
            ""
        );
    }

    #[test]
    fn an_unbalanced_query_is_left_alone() {
        assert_eq!(
            convert_roam_queries("{{query: {and: [[A]]}", false),
            "{{query: {and: [[A]]}"
        );
    }

    #[test]
    fn a_component_name_is_not_a_page_reference_in_queries() {
        // The `{{[[query]]}}` head with a colon-space variant.
        assert_eq!(
            convert_roam_queries("{{[[query]] : {and: [[A]]}}}", false),
            "```query\nblock:([[A]])\n```"
        );
    }

    #[test]
    fn a_query_beside_text_gets_its_fence_on_its_own_lines() {
        assert_eq!(
            convert_roam_queries("Open: {{query: {and: [[A]]}}} soon", false),
            "Open:\n```query\nblock:([[A]])\n```\nsoon"
        );
        assert_eq!(
            convert_roam_queries("Open:\n{{query: {and: [[A]]}}}\nsoon", false),
            "Open:\n```query\nblock:([[A]])\n```\nsoon"
        );
        // A query left as Roam wrote it stays in its line.
        let kept = "Open: {{query: {between: [[a]] [[b]]}}} soon";
        assert_eq!(convert_roam_queries(kept, false), kept);
    }
}
