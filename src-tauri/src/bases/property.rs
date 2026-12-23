use std::collections::HashMap;

/// Resolve a filter/column property to a string value for one file. This is
/// the single accessor shared by filter evaluation (`filter::eval_filter_expr`)
/// and `query_base`'s column projection, so `file.*` pseudo-fields resolve
/// identically in both paths (previously only the filter path stripped the
/// prefix, leaving `file.name` columns blank and `file.name` filters looking
/// up a non-existent `name` frontmatter key).
///
/// - `file.<field>` -> computed from the vault-relative `path`: `file.name`
///   (basename without extension), `file.path` (the rel path), `file.ext`
///   (extension, `None` if the basename has none), `file.folder` (parent dir,
///   empty string for a vault-root file). Unknown `file.*` fields -> `None`.
/// - `note.<prop>` -> the frontmatter property `<prop>` (the `note.` prefix is
///   just an explicit frontmatter accessor in Obsidian's Bases language).
/// - bare `<prop>` -> the frontmatter property `<prop>`.
pub fn resolve_property_value(
    prop: &str,
    path: &str,
    frontmatter: &HashMap<String, String>,
) -> Option<String> {
    let p = prop.trim();
    if let Some(field) = p.strip_prefix("file.") {
        return resolve_file_field(field, path);
    }
    let key = p.strip_prefix("note.").unwrap_or(p);
    frontmatter.get(key).cloned()
}

/// How a property value sorts: missing or empty first, then numbers by value,
/// then text without regard to case. A number is never compared with text by
/// content ("numeric if both parse, else text" gives `2 < 10 < 1a < 2`, which
/// makes `sort_by` panic).
#[derive(Debug, Clone, PartialEq)]
pub enum SortKey {
    Empty,
    Number(f64),
    /// Lowercased, then as written, so values differing only in case keep a
    /// fixed order.
    Text(String, String),
}

impl SortKey {
    /// Builds the key for a resolved property value (`None` = no such property).
    pub fn new(value: Option<&str>) -> Self {
        let text = value.unwrap_or_default().trim();
        if text.is_empty() {
            return Self::Empty;
        }
        match text.parse::<f64>() {
            Ok(n) if n.is_finite() => Self::Number(n),
            _ => Self::Text(text.to_lowercase(), text.to_string()),
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Empty => 0,
            Self::Number(_) => 1,
            Self::Text(..) => 2,
        }
    }

    /// Total order over all keys.
    pub fn compare(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a, a_raw), Self::Text(b, b_raw)) => a.cmp(b).then_with(|| a_raw.cmp(b_raw)),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// Compute a `file.*` pseudo-field from a vault-relative path. Paths are
/// `/`-relative; a stray `\\` (e.g. from a Windows-authored value) is folded
/// to `/` so the basename/folder split is stable cross-platform.
fn resolve_file_field(field: &str, path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let basename = path.rsplit('/').next().unwrap_or(path.as_str());
    match field {
        "name" => {
            let stem = match basename.rsplit_once('.') {
                Some((stem, _ext)) if !stem.is_empty() => stem,
                _ => basename,
            };
            Some(stem.to_string())
        }
        "path" => Some(path.clone()),
        "ext" => basename.rsplit_once('.').map(|(_, ext)| ext.to_string()),
        "folder" => Some(match path.rsplit_once('/') {
            Some((parent, _)) => parent.to_string(),
            None => String::new(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_file_pseudo_fields() {
        let fm = HashMap::new();
        assert_eq!(
            resolve_property_value("file.name", "notes/sub/Foo.md", &fm),
            Some("Foo".to_string())
        );
        assert_eq!(
            resolve_property_value("file.path", "notes/sub/Foo.md", &fm),
            Some("notes/sub/Foo.md".to_string())
        );
        assert_eq!(
            resolve_property_value("file.ext", "notes/sub/Foo.md", &fm),
            Some("md".to_string())
        );
        assert_eq!(
            resolve_property_value("file.folder", "notes/sub/Foo.md", &fm),
            Some("notes/sub".to_string())
        );
        assert_eq!(
            resolve_property_value("file.folder", "Root.md", &fm),
            Some(String::new())
        );
        assert_eq!(resolve_property_value("file.ext", "README", &fm), None);
    }

    #[test]
    fn resolve_frontmatter_props_with_and_without_note_prefix() {
        let mut fm = HashMap::new();
        fm.insert("status".to_string(), "active".to_string());
        assert_eq!(
            resolve_property_value("status", "a.md", &fm),
            Some("active".to_string())
        );
        assert_eq!(
            resolve_property_value("note.status", "a.md", &fm),
            Some("active".to_string())
        );
        assert_eq!(resolve_property_value("missing", "a.md", &fm), None);
    }
}
