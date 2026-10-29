//! Imported keywords keep their written spelling for display and export, and
//! carry a separate key for search and deduplication.

/// Separator Lightroom writes between levels of `lr:hierarchicalSubject` entries.
pub const HIERARCHY_SEPARATOR: char = '|';

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Keyword {
    /// Spelling as written in XMP, trimmed. Hierarchical keywords join their
    /// levels with [`HIERARCHY_SEPARATOR`].
    pub display_value: String,
    /// Search key: each level lowercased with whitespace collapsed.
    pub normalized_value: String,
    /// Levels from root to leaf in their written spelling; empty for flat keywords.
    pub hierarchy: Vec<String>,
}

impl Keyword {
    /// A flat `dc:subject` keyword, or `None` when the value is blank.
    #[must_use]
    pub fn flat(value: &str) -> Option<Self> {
        let display_value = value.trim();
        if display_value.is_empty() {
            return None;
        }
        Some(Self {
            display_value: display_value.to_owned(),
            normalized_value: normalize_keyword(display_value),
            hierarchy: Vec::new(),
        })
    }

    /// A Lightroom hierarchical keyword such as `Places|France|Paris`. Blank
    /// levels are dropped; `None` when no level remains.
    #[must_use]
    pub fn hierarchical(value: &str) -> Option<Self> {
        let hierarchy: Vec<String> = value
            .split(HIERARCHY_SEPARATOR)
            .map(str::trim)
            .filter(|level| !level.is_empty())
            .map(str::to_owned)
            .collect();
        if hierarchy.is_empty() {
            return None;
        }
        let separator = HIERARCHY_SEPARATOR.to_string();
        let normalized_value = hierarchy
            .iter()
            .map(|level| normalize_keyword(level))
            .collect::<Vec<_>>()
            .join(separator.as_str());
        Some(Self {
            display_value: hierarchy.join(separator.as_str()),
            normalized_value,
            hierarchy,
        })
    }
}

/// Search key for one keyword or hierarchy level: Unicode lowercase with runs
/// of whitespace collapsed to one space and the ends trimmed.
#[must_use]
pub fn normalize_keyword(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    for word in value.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.extend(word.chars().flat_map(char::to_lowercase));
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::{Keyword, normalize_keyword};

    #[test]
    fn normalization_lowercases_and_collapses_whitespace() {
        assert_eq!(
            normalize_keyword("  Street   Photography\t"),
            "street photography"
        );
        assert_eq!(normalize_keyword("ÉTÉ Café"), "été café");
        assert_eq!(normalize_keyword(" \n "), "");
    }

    #[test]
    fn flat_keywords_preserve_spelling() {
        let keyword = Keyword::flat("  New  York ").expect("keyword");
        assert_eq!(keyword.display_value, "New  York");
        assert_eq!(keyword.normalized_value, "new york");
        assert!(keyword.hierarchy.is_empty());
        assert_eq!(Keyword::flat("   "), None);
    }

    #[test]
    fn hierarchical_keywords_preserve_levels() {
        let keyword = Keyword::hierarchical("Places| France ||Île-de-France|").expect("keyword");
        assert_eq!(keyword.hierarchy, ["Places", "France", "Île-de-France"]);
        assert_eq!(keyword.display_value, "Places|France|Île-de-France");
        assert_eq!(keyword.normalized_value, "places|france|île-de-france");
        assert_eq!(Keyword::hierarchical(" | |"), None);
    }
}
