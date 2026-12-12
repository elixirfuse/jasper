//! Settings > Files and links > Excluded files: paths left out of search,
//! unlinked mentions and the graph. `graph/colors.js::_isExcluded` mirrors it.

use serde_json::{Map, Value};

/// The vault's `excluded_files` patterns (already length-capped on load).
pub fn excluded_patterns(config: &Map<String, Value>) -> Vec<String> {
    config
        .get("excluded_files")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// A pattern without `*` names a file or a folder prefix; with `*` it is a
/// glob over the whole vault-relative path.
pub fn is_excluded(rel: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| {
        if p.contains('*') {
            return glob_match(p.as_bytes(), rel.as_bytes());
        }
        let p = p.trim_end_matches('/');
        !p.is_empty()
            && rel
                .strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// Iterative `*` matching: linear backtracking to the last star only, so a
/// pattern from a synced vault cannot blow up.
fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p) == Some(&text[t]) {
            p += 1;
            t += 1;
        } else if let Some((sp, st)) = star {
            star = Some((sp, st + 1));
            p = sp + 1;
            t = st + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&b| b == b'*')
}

#[cfg(test)]
mod tests {
    use super::is_excluded;

    #[test]
    fn prefixes_and_globs() {
        let p = ["Archive/".to_owned(), "*.tmp.md".to_owned()];
        assert!(is_excluded("Archive/a.md", &p));
        assert!(is_excluded("x/y.tmp.md", &p));
        assert!(!is_excluded("Archived.md", &p));
        assert!(!is_excluded("a.md", &p));
        assert!(!is_excluded("a.md", &[String::new()]));
    }
}
