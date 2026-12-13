//! Tauri command surface for native system font enumeration (EH-0005 /
//! TODO.md §16). Backs the Appearance settings font picker with the real
//! list of families installed on the host OS, instead of a hardcoded guess.

use font_kit::source::SystemSource;

use crate::VaultError;

/// List every font family name installed on the system, deduped and
/// alphabetically sorted (case-insensitive) for a stable, predictable
/// dropdown. No vault needs to be open — this queries the OS font database
/// (CoreText / DirectWrite / fontconfig depending on platform), not vault
/// state.
///
/// `font-kit`'s `all_families()` can return platform-specific duplicates
/// (e.g. the same family surfaced once per weight/style source); dedup
/// happens here rather than trusting the source to already be clean.
#[tauri::command]
pub async fn list_system_fonts() -> Result<Vec<String>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let source = SystemSource::new();
        let families = source
            .all_families()
            .map_err(|e| VaultError::Io(format!("font enumeration failed: {e}")))?;
        Ok(normalize_families(families))
    })
    .await
}

/// Sort case-insensitively and drop case-variant duplicates. Pulled out of
/// `list_system_fonts` so the ordering/dedup contract is unit-testable without
/// a live OS font query (the real source can't be made to emit a controlled
/// case-variant duplicate on demand). Sorting case-insensitively first makes
/// equal-ignoring-case entries adjacent, so `dedup_by` collapses them — a
/// plain `Vec::dedup()` is case-SENSITIVE and would let "Helvetica" and
/// "helvetica" both survive.
fn normalize_families(mut families: Vec<String>) -> Vec<String> {
    families.sort_by_key(|f| f.to_lowercase());
    families.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    families
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Guards against a regression to an empty/unsorted/duplicate-laden list.
    /// Runs the real OS font query (no mocking) — every CI runner (macOS,
    /// Linux, Windows) ships at least a handful of system fonts, so an empty
    /// result here means the query itself is broken, not that the host has
    /// no fonts.
    #[tokio::test]
    async fn list_system_fonts_is_nonempty_deduped_and_sorted() {
        let families = list_system_fonts()
            .await
            .expect("font enumeration should succeed on CI");
        assert!(
            !families.is_empty(),
            "expected at least one system font family"
        );

        let mut sorted = families.clone();
        sorted.sort_by_key(|f| f.to_lowercase());
        assert_eq!(families, sorted, "family list must be sorted");

        let unique: std::collections::HashSet<_> = families.iter().collect();
        assert_eq!(
            unique.len(),
            families.len(),
            "family list must not contain duplicates"
        );
    }

    /// Case-variant duplicates ("Helvetica"/"helvetica") must collapse to one.
    /// The real OS query can't be forced to emit such a pair, so this exercises
    /// the extracted `normalize_families` helper directly.
    #[test]
    fn normalize_families_dedups_case_insensitively_and_sorts() {
        let input = vec![
            "helvetica".to_string(),
            "Arial".to_string(),
            "Helvetica".to_string(),
            "arial".to_string(),
        ];
        let out = normalize_families(input);
        assert_eq!(
            out.len(),
            2,
            "case-variant duplicates must collapse to one entry each"
        );
        // Sorted case-insensitively: Arial* before Helvetica*.
        assert!(out[0].eq_ignore_ascii_case("arial"));
        assert!(out[1].eq_ignore_ascii_case("helvetica"));
        // Exactly one survivor per case-insensitive family.
        assert_eq!(
            out.iter()
                .filter(|f| f.eq_ignore_ascii_case("helvetica"))
                .count(),
            1
        );
    }
}
