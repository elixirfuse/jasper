//! A minimal backtracking regex engine: the subset the `matches` filter
//! operator needs, hand-rolled to avoid a new `regex` crate dependency (same
//! "avoid unnecessary dependencies" precedent as [`super`]'s hand-rolled YAML
//! parser — ask-first for new deps, and a small subset covers every example
//! in the Bases deep-dive card).
//!
//! Supported: literal characters, `.` (any char), `\c` (escaped literal),
//! `*`/`+`/`?` quantifiers on the preceding atom (greedy, backtracking),
//! `^`/`$` anchors, `[abc]`/`[^abc]`/`[a-z]` character classes, and `|`
//! top-level alternation, and `\d`/`\w`/`\s` (with negations) outside classes.
//! NOT supported: groups `(...)`, backreferences, lazy quantifiers. An unsupported
//! construct is a parse error (surfaced as [`super::BaseParseError::Filter`]),
//! never a silently-wrong match.

use super::BaseParseError;

/// Backtracking-step budget: a `matches(...)` pattern comes from an untrusted
/// `.base` file, so a pathological pattern (nested `a*a*...`) against a long
/// non-matching input can backtrack super-linearly. Abort once this many
/// recursive/backtrack steps have run rather than hang or overflow the stack.
const MAX_STEPS: u64 = 1_000_000;

/// Reject absurdly long patterns at validate time: each atom becomes one
/// recursion frame in `match_atoms`, so an unbounded pattern is a stack-
/// overflow vector independent of the step budget above.
const MAX_PATTERN_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq)]
enum ClassItem {
    Char(char),
    Range(char, char),
}

#[derive(Debug, Clone, PartialEq)]
struct CharClass {
    negate: bool,
    items: Vec<ClassItem>,
}

#[derive(Debug, Clone, PartialEq)]
enum AtomKind {
    Any,
    Char(char),
    Class(CharClass),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Quant {
    One,
    Star,
    Plus,
    Opt,
}

#[derive(Debug, Clone, PartialEq)]
struct Atom {
    kind: AtomKind,
    quant: Quant,
}

fn atom_matches(kind: &AtomKind, c: char) -> bool {
    match kind {
        AtomKind::Any => true,
        AtomKind::Char(x) => *x == c,
        AtomKind::Class(cls) => {
            let hit = cls.items.iter().any(|it| match it {
                ClassItem::Char(x) => *x == c,
                ClassItem::Range(a, b) => c >= *a && c <= *b,
            });
            hit != cls.negate
        }
    }
}

/// Split `pattern` on top-level `|` (not inside a `[...]` class, and not
/// preceded by an unescaped backslash — `\|` is an escaped literal pipe per
/// the module doc, not an alternation split).
fn split_alternation(pattern: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut escaped = false;
    let bytes = pattern.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        // Escape tracking applies only at depth 0 (outside `[...]`): inside a
        // class, parse_class treats `\` as a literal char, so the class-depth
        // bookkeeping here must match that (a `\]` inside a class is NOT an
        // escaped close from parse_class's perspective).
        if depth == 0 {
            if escaped {
                // The previous byte was a top-level backslash; this byte is an
                // escaped literal (e.g. `\|` is a literal pipe, NOT a split).
                escaped = false;
                continue;
            }
            if b == b'\\' {
                escaped = true;
                continue;
            }
            if b == b'|' {
                parts.push(&pattern[start..i]);
                start = i + 1;
                continue;
            }
        }
        match b {
            b'[' => depth += 1,
            b']' if depth > 0 => depth -= 1,
            _ => {}
        }
    }
    parts.push(&pattern[start..]);
    parts
}

fn parse_class(chars: &[char], i: &mut usize) -> Result<CharClass, BaseParseError> {
    // `chars[*i]` is the char right after the opening `[`.
    let negate = if chars.get(*i) == Some(&'^') {
        *i += 1;
        true
    } else {
        false
    };
    let mut items = Vec::new();
    while *i < chars.len() && chars[*i] != ']' {
        let c = chars[*i];
        if *i + 2 < chars.len() && chars[*i + 1] == '-' && chars[*i + 2] != ']' {
            items.push(ClassItem::Range(c, chars[*i + 2]));
            *i += 3;
        } else {
            items.push(ClassItem::Char(c));
            *i += 1;
        }
    }
    if *i >= chars.len() {
        return Err(BaseParseError::Filter(
            "regex: unterminated character class '['".to_string(),
        ));
    }
    *i += 1; // skip closing ']'
    Ok(CharClass { negate, items })
}

/// `\d`, `\w`, `\s` and their negations.
fn shorthand(c: char) -> Option<CharClass> {
    let items = match c.to_ascii_lowercase() {
        'd' => vec![ClassItem::Range('0', '9')],
        'w' => vec![
            ClassItem::Range('a', 'z'),
            ClassItem::Range('A', 'Z'),
            ClassItem::Range('0', '9'),
            ClassItem::Char('_'),
        ],
        's' => vec![ClassItem::Char(' '), ClassItem::Char('\t')],
        _ => return None,
    };
    Some(CharClass {
        negate: c.is_ascii_uppercase(),
        items,
    })
}

fn parse_atoms(pattern: &str) -> Result<Vec<Atom>, BaseParseError> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut atoms = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let kind = match chars[i] {
            '.' => {
                i += 1;
                AtomKind::Any
            }
            '[' => {
                i += 1;
                AtomKind::Class(parse_class(&chars, &mut i)?)
            }
            '\\' => {
                i += 1;
                let c = *chars.get(i).ok_or_else(|| {
                    BaseParseError::Filter("regex: trailing backslash".to_string())
                })?;
                i += 1;
                shorthand(c).map_or(AtomKind::Char(c), AtomKind::Class)
            }
            c => {
                i += 1;
                AtomKind::Char(c)
            }
        };
        let quant = match chars.get(i) {
            Some('*') => {
                i += 1;
                Quant::Star
            }
            Some('+') => {
                i += 1;
                Quant::Plus
            }
            Some('?') => {
                i += 1;
                Quant::Opt
            }
            _ => Quant::One,
        };
        atoms.push(Atom { kind, quant });
    }
    Ok(atoms)
}

/// Greedy backtracking match of `atoms` against `text[ti..]`; returns the
/// index just past the match on success. `steps` is a shared budget counter
/// threaded through the recursion and every backtrack iteration; exceeding
/// [`MAX_STEPS`] aborts with an error rather than hanging on a pathological
/// pattern.
fn match_atoms(
    atoms: &[Atom],
    text: &[char],
    ti: usize,
    steps: &mut u64,
) -> Result<Option<usize>, BaseParseError> {
    *steps += 1;
    if *steps > MAX_STEPS {
        return Err(BaseParseError::Filter(
            "regex evaluation budget exceeded".to_string(),
        ));
    }
    let Some((first, rest)) = atoms.split_first() else {
        return Ok(Some(ti));
    };
    match first.quant {
        Quant::One => {
            if ti < text.len() && atom_matches(&first.kind, text[ti]) {
                match_atoms(rest, text, ti + 1, steps)
            } else {
                Ok(None)
            }
        }
        Quant::Opt => {
            if ti < text.len() && atom_matches(&first.kind, text[ti]) {
                if let Some(end) = match_atoms(rest, text, ti + 1, steps)? {
                    return Ok(Some(end));
                }
            }
            match_atoms(rest, text, ti, steps)
        }
        Quant::Star | Quant::Plus => {
            let min = if first.quant == Quant::Plus { 1 } else { 0 };
            let mut max_run = 0usize;
            while ti + max_run < text.len() && atom_matches(&first.kind, text[ti + max_run]) {
                max_run += 1;
            }
            // The scan is work too: uncharged, `a*$` on a long `aaa...b` cost
            // O(L) per start (O(L^2) in all) while staying under the budget.
            *steps += max_run as u64;
            if *steps > MAX_STEPS {
                return Err(BaseParseError::Filter(
                    "regex evaluation budget exceeded".to_string(),
                ));
            }
            if max_run < min {
                return Ok(None);
            }
            let mut k = max_run;
            loop {
                *steps += 1;
                if *steps > MAX_STEPS {
                    return Err(BaseParseError::Filter(
                        "regex evaluation budget exceeded".to_string(),
                    ));
                }
                if let Some(end) = match_atoms(rest, text, ti + k, steps)? {
                    return Ok(Some(end));
                }
                if k == min {
                    break;
                }
                k -= 1;
            }
            Ok(None)
        }
    }
}

/// Strip `^`/`$` anchors (if present) and return the remaining pattern body
/// plus whether each anchor was present.
fn strip_anchors(pattern: &str) -> (&str, bool, bool) {
    let mut pat = pattern;
    let anchored_start = pat.starts_with('^');
    if anchored_start {
        pat = &pat[1..];
    }
    let anchored_end = pat.ends_with('$') && !pat.ends_with("\\$");
    if anchored_end {
        pat = &pat[..pat.len() - 1];
    }
    (pat, anchored_start, anchored_end)
}

/// A fully-parsed pattern: the atoms of each top-level alternative plus the
/// start/end anchor flags. Built once from the pattern text (via
/// [`compile`]) and stored inside the compiled filter leaf, so the
/// `query_base` path (one match per file) parses the constant pattern ONCE and
/// the parsed form is dropped when the query's compiled filter is dropped —
/// query-scoped lifetime, no process-lifetime global cache.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPattern {
    alts: Vec<Vec<Atom>>,
    anchored_start: bool,
    anchored_end: bool,
}

impl ParsedPattern {
    /// Whether `text` contains a match for this pattern (`^`/`$` anchor to the
    /// string start/end when present; otherwise a substring search).
    pub fn is_match(&self, text: &str) -> Result<bool, BaseParseError> {
        match_parsed(self, text)
    }
}

fn parse_pattern(pattern: &str) -> Result<ParsedPattern, BaseParseError> {
    let (pat, anchored_start, anchored_end) = strip_anchors(pattern);
    let mut alts = Vec::new();
    for alt in split_alternation(pat) {
        alts.push(parse_atoms(alt)?);
    }
    Ok(ParsedPattern {
        alts,
        anchored_start,
        anchored_end,
    })
}

/// Compile `pattern` into a reusable [`ParsedPattern`], rejecting patterns
/// longer than [`MAX_PATTERN_LEN`] (each atom is a recursion frame in
/// `match_atoms`, so an unbounded pattern is a stack-overflow vector). The
/// caller stores the result in the compiled filter leaf and reuses it across
/// every file in a query — parse once, match per file, dropped with the query.
/// This replaces the old process-lifetime `thread_local` pattern cache, which
/// grew unbounded on untrusted `.base` input (one copy per command thread).
pub fn compile(pattern: &str) -> Result<ParsedPattern, BaseParseError> {
    if pattern.len() > MAX_PATTERN_LEN {
        return Err(BaseParseError::Filter(format!(
            "regex pattern too long ({} bytes, max {MAX_PATTERN_LEN})",
            pattern.len()
        )));
    }
    parse_pattern(pattern)
}

impl ParsedPattern {
    /// Lowercase the pattern's literals so it matches lowercased text. Done on
    /// the parsed atoms: lowercasing the source would turn `\D` into `\d`.
    pub fn case_insensitive(mut self) -> Self {
        let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
        for atom in self.alts.iter_mut().flatten() {
            match &mut atom.kind {
                AtomKind::Any => {}
                AtomKind::Char(c) => *c = lower(*c),
                AtomKind::Class(cls) => {
                    for item in &mut cls.items {
                        match item {
                            ClassItem::Char(c) => *c = lower(*c),
                            ClassItem::Range(a, b) => (*a, *b) = (lower(*a), lower(*b)),
                        }
                    }
                }
            }
        }
        self
    }
}

/// Convenience one-off: compile `pattern` then match `text`. Test-only — the
/// per-file `query_base` path uses a pre-[`compile`]d [`ParsedPattern`] (no
/// re-parse per file), and `.base` parse-time validation goes through
/// [`compile`] directly.
#[cfg(test)]
pub fn is_match(pattern: &str, text: &str) -> Result<bool, BaseParseError> {
    compile(pattern)?.is_match(text)
}

fn match_parsed(parsed: &ParsedPattern, text: &str) -> Result<bool, BaseParseError> {
    let text_chars: Vec<char> = text.chars().collect();
    let mut steps: u64 = 0;
    for atoms in &parsed.alts {
        let starts: Vec<usize> = if parsed.anchored_start {
            vec![0]
        } else {
            (0..=text_chars.len()).collect()
        };
        for start in starts {
            if let Some(end) = match_atoms(atoms, &text_chars, start, &mut steps)? {
                if !parsed.anchored_end || end == text_chars.len() {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_substring_matches() {
        assert!(is_match("foo", "a foobar b").unwrap());
        assert!(!is_match("foo", "a bar b").unwrap());
    }

    #[test]
    fn dot_and_star_quantifier() {
        assert!(is_match("f.*bar", "foobar").unwrap());
        assert!(is_match("f.*bar", "fbar").unwrap());
        assert!(!is_match("^f.*bar$", "xfbary").unwrap());
    }

    #[test]
    fn plus_and_opt_quantifiers() {
        assert!(is_match("ab+c", "abbbc").unwrap());
        assert!(!is_match("ab+c", "ac").unwrap());
        assert!(is_match("ab?c", "ac").unwrap());
        assert!(is_match("ab?c", "abc").unwrap());
    }

    #[test]
    fn anchors_and_character_class() {
        assert!(is_match("^proj-[0-9]+$", "proj-42").unwrap());
        assert!(!is_match("^proj-[0-9]+$", "proj-42x").unwrap());
        assert!(is_match("[^0-9]+", "abc").unwrap());
    }

    #[test]
    fn alternation() {
        // No group support, so alternation is top-level only: `^cat|dog$`
        // means "starts with cat, OR ends with dog" (not "cat or dog").
        assert!(is_match("cat|dog", "a dog here").unwrap());
        assert!(is_match("cat|dog", "a cat here").unwrap());
        assert!(!is_match("cat|dog", "a bird here").unwrap());
    }

    #[test]
    fn escaped_pipe_is_a_literal_not_alternation() {
        // `\|` is an escaped literal pipe (module doc's escaped-literal
        // support), NOT a top-level alternation split: `a\|b` matches the
        // literal "a|b", not "a" OR "b".
        assert!(is_match("a\\|b", "a|b").unwrap());
        assert!(!is_match("a\\|b", "ab").unwrap());
        assert!(!is_match("a\\|b", "a").unwrap());
        // A bare `|` still splits.
        assert!(is_match("cat|dog", "cat").unwrap());
        assert!(is_match("cat|dog", "dog").unwrap());
    }

    #[test]
    fn unterminated_class_is_an_error() {
        assert!(is_match("[abc", "abc").is_err());
    }

    #[test]
    fn pathological_pattern_hits_budget_instead_of_hanging() {
        // Classic catastrophic-backtracking shape: many overlapping `a*`
        // groups followed by a `b` that never matches. Without a step budget
        // this backtracks super-linearly against a long run of `a`s.
        let pat = "a*a*a*a*a*a*a*a*a*a*a*b";
        let text = "a".repeat(100);
        let err = is_match(pat, &text);
        assert!(
            matches!(&err, Err(BaseParseError::Filter(m)) if m.contains("budget")),
            "expected a budget-exceeded error, got {err:?}"
        );
    }

    #[test]
    fn overlong_pattern_is_rejected_by_compile() {
        let pat = "a".repeat(MAX_PATTERN_LEN + 1);
        assert!(compile(&pat).is_err());
    }

    /// The greedy run scan was not charged to the budget, so an unanchored
    /// `a*$` cost O(L) per start position (O(L^2) total) on a long `aaa...b`
    /// value while staying under it: ~45 s per note, under the cache lock.
    #[test]
    fn star_scans_count_against_the_step_budget() {
        let text = format!("{}b", "a".repeat(50_000));
        let started = std::time::Instant::now();
        let _ = is_match("a*$", &text);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
    }
}
