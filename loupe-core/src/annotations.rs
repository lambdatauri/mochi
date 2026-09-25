//! Editable analysis results (implementation plan §6.5).
//!
//! AI analyses are immutable. User edits and library-wide vocabulary rules
//! are separate layers, and [`project`] combines them with Lightroom keywords
//! into what the library shows and searches. Keywords are identified here by
//! their normalized text; storage maps them to durable IDs.

mod projection;
mod vocabulary;

// Task 2 restores this line.
// pub use vocabulary::{Vocabulary, VocabularyRule};
// Task 3 restores this line.
// pub use projection::{
//     AnnotationLayers, HiddenReason, HiddenTag, LightroomKeyword, ProjectedTag, Projection,
//     categories_fit, category_edits_for, effective_categories, project,
// };

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Controlled category IDs, in display order (plan §6.4).
pub const CATEGORIES: [&str; 16] = [
    "people",
    "animals",
    "nature",
    "landscape",
    "architecture",
    "interiors",
    "street",
    "travel",
    "events",
    "sports",
    "food",
    "product",
    "vehicles",
    "art-abstract",
    "documents",
    "other",
];
pub const MAX_TAG_CHARS: usize = 64;
pub const MAX_CATEGORIES: usize = 3;
pub const MAX_DESCRIPTION_CHARS: usize = 2000;

/// Validation failures. Messages are shown to the user as-is.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum AnnotationError {
    #[error("A tag cannot be empty.")]
    EmptyTag,
    #[error("A tag can have at most 64 characters.")]
    TagTooLong,
    #[error("A description can have at most 2000 characters.")]
    DescriptionTooLong,
    #[error("Unknown category.")]
    UnknownCategory,
    #[error("An image needs one to three categories.")]
    CategoryCount,
    #[error("Choose at least one tag or category.")]
    EmptyOperation,
    #[error("A rename needs a different target tag.")]
    SelfMap,
    #[error("A rename needs a target tag.")]
    MissingTarget,
    #[error("This rename would loop back to the original tag.")]
    MapCycle,
    #[error("This tag already has a rule of that kind.")]
    DuplicateRule,
}

/// Trim, lowercase, turn underscores into spaces, and collapse whitespace,
/// the same rule the analysis validator applies (plan §6.4).
pub fn normalize_tag(raw: &str) -> Result<String, AnnotationError> {
    let normalized = raw
        .replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if normalized.is_empty() {
        return Err(AnnotationError::EmptyTag);
    }
    if normalized.chars().count() > MAX_TAG_CHARS {
        return Err(AnnotationError::TagTooLong);
    }
    Ok(normalized)
}

/// Normalize a list, keeping the first occurrence of each tag in order.
pub fn normalize_tags(raw: &[String]) -> Result<Vec<String>, AnnotationError> {
    let mut seen = BTreeSet::new();
    let mut tags = Vec::with_capacity(raw.len());
    for value in raw {
        let tag = normalize_tag(value)?;
        if seen.insert(tag.clone()) {
            tags.push(tag);
        }
    }
    Ok(tags)
}

/// Position in [`CATEGORIES`], or `None` for an unknown category.
#[must_use]
pub fn category_rank(category: &str) -> Option<usize> {
    CATEGORIES.iter().position(|known| *known == category)
}

pub fn check_category(category: &str) -> Result<(), AnnotationError> {
    category_rank(category)
        .map(|_| ())
        .ok_or(AnnotationError::UnknownCategory)
}

/// A trimmed description within the length limit.
pub fn check_description(description: &str) -> Result<String, AnnotationError> {
    let trimmed = description.trim();
    if trimmed.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(AnnotationError::DescriptionTooLong);
    }
    Ok(trimmed.to_owned())
}

/// Where a visible keyword comes from.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum TagOrigin {
    Lightroom,
    Ai,
    User,
}

impl TagOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lightroom => "lightroom_xmp",
            Self::Ai => "loupe_ai",
            Self::User => "loupe_user",
        }
    }

    #[must_use]
    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "lightroom_xmp" => Some(Self::Lightroom),
            "loupe_ai" => Some(Self::Ai),
            "loupe_user" => Some(Self::User),
            _ => None,
        }
    }
}

/// A per-image edit: add a tag or category, or remove one.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum EditOp {
    Add,
    Remove,
}

impl EditOp {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Remove => "remove",
        }
    }

    #[must_use]
    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "add" => Some(Self::Add),
            "remove" => Some(Self::Remove),
            _ => None,
        }
    }
}

/// Library-wide vocabulary rule kinds (plan §6.5).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum RuleKind {
    /// Rename or merge a Loupe tag into another.
    Map,
    /// Drop a keyword from AI output.
    Block,
    /// Hide a Lightroom keyword in Loupe; XMP is never changed.
    Hide,
}

impl RuleKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Block => "block",
            Self::Hide => "hide",
        }
    }

    #[must_use]
    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "map" => Some(Self::Map),
            "block" => Some(Self::Block),
            "hide" => Some(Self::Hide),
            _ => None,
        }
    }
}

/// One change applied to many images at once.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "values", rename_all = "snake_case")]
pub enum BulkOperation {
    AddTags(Vec<String>),
    RemoveTags(Vec<String>),
    AddCategories(Vec<String>),
    RemoveCategories(Vec<String>),
    ClearDescriptions,
}

impl BulkOperation {
    /// Normalize tags, check categories, and reject empty lists.
    pub fn normalized(self) -> Result<Self, AnnotationError> {
        let tags = |values: Vec<String>| -> Result<Vec<String>, AnnotationError> {
            let tags = normalize_tags(&values)?;
            if tags.is_empty() {
                return Err(AnnotationError::EmptyOperation);
            }
            Ok(tags)
        };
        let categories = |values: Vec<String>| -> Result<Vec<String>, AnnotationError> {
            if values.is_empty() {
                return Err(AnnotationError::EmptyOperation);
            }
            let mut unique: Vec<String> = Vec::with_capacity(values.len());
            for value in values {
                check_category(&value)?;
                if !unique.contains(&value) {
                    unique.push(value);
                }
            }
            Ok(unique)
        };
        Ok(match self {
            Self::AddTags(values) => Self::AddTags(tags(values)?),
            Self::RemoveTags(values) => Self::RemoveTags(tags(values)?),
            Self::AddCategories(values) => Self::AddCategories(categories(values)?),
            Self::RemoveCategories(values) => Self::RemoveCategories(categories(values)?),
            Self::ClearDescriptions => Self::ClearDescriptions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnnotationError, BulkOperation, EditOp, RuleKind, TagOrigin, check_category,
        check_description, normalize_tag, normalize_tags,
    };

    #[test]
    fn tags_are_normalized_like_analysis_output() {
        assert_eq!(
            normalize_tag("  Night_Sky\t Stars ").unwrap(),
            "night sky stars"
        );
        assert_eq!(normalize_tag(" _ "), Err(AnnotationError::EmptyTag));
        assert_eq!(
            normalize_tag(&"a".repeat(65)),
            Err(AnnotationError::TagTooLong)
        );
        assert_eq!(normalize_tag(&"é".repeat(64)).unwrap().chars().count(), 64);
    }

    #[test]
    fn tag_lists_keep_first_occurrences_in_order() {
        let raw = ["Dog", "grass", "dog", "GRASS "].map(str::to_owned);
        assert_eq!(normalize_tags(&raw).unwrap(), ["dog", "grass"]);
    }

    #[test]
    fn categories_and_descriptions_are_checked() {
        assert!(check_category("art-abstract").is_ok());
        assert_eq!(
            check_category("Animals"),
            Err(AnnotationError::UnknownCategory)
        );
        assert_eq!(check_description("  A dog.  ").unwrap(), "A dog.");
        assert_eq!(
            check_description(&"x".repeat(2001)),
            Err(AnnotationError::DescriptionTooLong)
        );
    }

    #[test]
    fn stored_names_round_trip() {
        for origin in [TagOrigin::Lightroom, TagOrigin::Ai, TagOrigin::User] {
            assert_eq!(TagOrigin::from_stored(origin.as_str()), Some(origin));
        }
        for op in [EditOp::Add, EditOp::Remove] {
            assert_eq!(EditOp::from_stored(op.as_str()), Some(op));
        }
        for kind in [RuleKind::Map, RuleKind::Block, RuleKind::Hide] {
            assert_eq!(RuleKind::from_stored(kind.as_str()), Some(kind));
        }
        assert_eq!(TagOrigin::from_stored("lightroom"), None);
    }

    #[test]
    fn bulk_operations_are_normalized_and_serialized_with_a_tag() {
        let operation = BulkOperation::AddTags(vec!["Dog".into(), "dog".into()])
            .normalized()
            .unwrap();
        assert_eq!(operation, BulkOperation::AddTags(vec!["dog".into()]));
        assert_eq!(
            serde_json::to_string(&operation).unwrap(),
            r#"{"op":"add_tags","values":["dog"]}"#
        );
        assert_eq!(
            serde_json::to_string(&BulkOperation::ClearDescriptions).unwrap(),
            r#"{"op":"clear_descriptions"}"#
        );
        assert_eq!(
            BulkOperation::RemoveTags(vec![]).normalized(),
            Err(AnnotationError::EmptyOperation)
        );
        assert_eq!(
            BulkOperation::AddCategories(vec!["cats".into()]).normalized(),
            Err(AnnotationError::UnknownCategory)
        );
    }
}
