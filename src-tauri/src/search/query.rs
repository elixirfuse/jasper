//! Search query representation and parser.

use crate::bases::regex_lite::{self, ParsedPattern};

/// Parsed representation of a search query.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct ParsedQuery {
    /// Plain content terms (case-insensitive substring match).
    pub terms: Vec<String>,
    /// `/pattern/` terms (case-insensitive, matched per line).
    pub regexes: Vec<ParsedPattern>,
    /// path: operator — vault-relative path must contain this substring.
    pub path: Option<String>,
    /// file: operator — file basename must contain this substring.
    pub file: Option<String>,
    /// tag: operator — file must contain this tag (without #).
    pub tag: Option<String>,
    /// line: operator — match only this 1-based line number.
    pub line: Option<usize>,
    /// section: operator — restrict matches to lines under this heading.
    pub section: Option<String>,
    /// [key] or [key:value] frontmatter property predicates.
    pub properties: Vec<PropertyPredicate>,
}

/// A [key] or [key:value] frontmatter predicate.
#[derive(Debug, PartialEq, Clone)]
pub struct PropertyPredicate {
    pub key: String,
    /// None means "key must exist"; Some(v) means "key must equal v".
    pub value: Option<String>,
}

/// Parse a raw query string into a [`ParsedQuery`].
///
/// Tokens are whitespace-split. Quoted strings (double-quotes) are preserved
/// as a single term/value. Operator tokens have the form `op:value` or `[key]`/`[key:value]`.
pub fn parse_query(raw: &str) -> ParsedQuery {
    let mut q = ParsedQuery::default();
    // Tokenize: respect double-quoted spans.
    let tokens = tokenize(raw);
    for tok in tokens {
        if tok.starts_with('[') && tok.ends_with(']') {
            // [key] or [key:value]
            let inner = &tok[1..tok.len() - 1];
            if let Some(colon) = inner.find(':') {
                q.properties.push(PropertyPredicate {
                    key: inner[..colon].trim().to_lowercase(),
                    value: Some(inner[colon + 1..].trim().to_owned()),
                });
            } else {
                q.properties.push(PropertyPredicate {
                    key: inner.trim().to_lowercase(),
                    value: None,
                });
            }
        } else if let Some(rest) = tok.strip_prefix("path:") {
            q.path = Some(rest.to_owned());
        } else if let Some(rest) = tok.strip_prefix("file:") {
            q.file = Some(rest.to_owned());
        } else if let Some(rest) = tok.strip_prefix("tag:") {
            // strip leading # if provided
            let tag = rest.strip_prefix('#').unwrap_or(rest);
            q.tag = Some(tag.to_owned());
        } else if let Some(rest) = tok.strip_prefix("line:") {
            if let Ok(n) = rest.parse::<usize>() {
                q.line = Some(n);
            }
        } else if let Some(rest) = tok.strip_prefix("section:") {
            q.section = Some(rest.to_owned());
        } else if let Some(pattern) = tok
            .strip_prefix('/')
            .and_then(|t| t.strip_suffix('/'))
            .filter(|p| !p.is_empty())
        {
            match regex_lite::compile(pattern) {
                Ok(re) => q.regexes.push(re.case_insensitive()),
                // Unsupported syntax: search for the text as typed.
                Err(_) => q.terms.push(tok.to_lowercase()),
            }
        } else if !tok.is_empty() {
            q.terms.push(tok.to_lowercase());
        }
    }
    q
}

/// Split `s` into whitespace-separated tokens, respecting double-quoted spans.
fn tokenize(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    let mut chars = s.char_indices();
    while let Some((i, ch)) = chars.next() {
        // A `/pattern/` token keeps its spaces and quotes verbatim.
        if ch == '/' && current.is_empty() && !in_quotes {
            if let Some(end) = regex_end(&s[i + 1..]) {
                let stop = i + 1 + end;
                tokens.push(s[i..=stop].to_owned());
                while chars.next().is_some_and(|(j, _)| j < stop) {}
                continue;
            }
        }
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                // Don't include the quote char itself.
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(current.clone());
                    current.clear();
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Byte offset of the `/` closing a regex: unescaped and followed by
/// whitespace or the end of the query.
fn regex_end(rest: &str) -> Option<usize> {
    let mut escaped = false;
    let mut chars = rest.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if ch == '/' && !escaped && chars.peek().is_none_or(|(_, c)| c.is_whitespace()) {
            return Some(i);
        }
        escaped = ch == '\\' && !escaped;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_query;

    #[test]
    fn slash_terms_are_case_insensitive_regexes() {
        let q = parse_query(r"/Due \d+/ milk /a b/");
        assert_eq!(q.terms, ["milk"]);
        assert_eq!(q.regexes.len(), 2);
        assert!(q.regexes[0].is_match("due 42").unwrap());
        assert!(q.regexes[1].is_match("x a b").unwrap());
        // A path-like term is not a regex.
        assert_eq!(parse_query("/usr/bin").terms, ["/usr/bin"]);
    }

    #[test]
    fn a_slash_term_with_unsupported_syntax_is_searched_as_typed() {
        let q = parse_query("/(A|b)/");
        assert!(q.regexes.is_empty());
        assert_eq!(q.terms, ["/(a|b)/"]);
    }
}
