//! Combine Lightroom keywords, the current analysis, user edits, and
//! vocabulary rules into what the library shows (plan §6.5).

use std::collections::{BTreeMap, BTreeSet};

use super::{
    AnnotationError, EditOp, MAX_CATEGORIES, TagOrigin, Vocabulary, category_rank, check_category,
};

/// A keyword imported from a location's XMP, with its original spelling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightroomKeyword {
    pub normalized: String,
    pub display: String,
}

/// Everything stored for one logical image.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AnnotationLayers {
    pub lightroom: Vec<LightroomKeyword>,
    pub ai_description: Option<String>,
    /// Normalized tags of the current analysis, in model order.
    pub ai_tags: Vec<String>,
    pub ai_categories: Vec<String>,
    pub description_override: Option<String>,
    pub tag_edits: BTreeMap<String, EditOp>,
    pub category_edits: BTreeMap<String, EditOp>,
}

/// One visible keyword. `origins` lists every layer that contributes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedTag {
    pub normalized: String,
    pub display: String,
    pub origins: BTreeSet<TagOrigin>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HiddenReason {
    /// Removed on this image; restorable per image.
    Removed,
    /// Dropped from AI output by a `block` rule.
    Blocked,
    /// A Lightroom keyword hidden by a `hide` rule.
    HiddenByRule,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HiddenTag {
    pub normalized: String,
    pub display: String,
    pub origin: TagOrigin,
    pub reason: HiddenReason,
}

/// What the library shows and searches for one image.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Projection {
    pub description: Option<String>,
    pub description_edited: bool,
    /// One entry per normalized keyword, sorted by it.
    pub tags: Vec<ProjectedTag>,
    pub hidden: Vec<HiddenTag>,
    pub categories: Vec<String>,
}

#[derive(Default)]
struct Builder {
    visible: BTreeMap<String, ProjectedTag>,
    hidden: Vec<HiddenTag>,
}

impl Builder {
    fn show(&mut self, normalized: &str, display: &str, origin: TagOrigin) {
        self.visible
            .entry(normalized.to_owned())
            .or_insert_with(|| ProjectedTag {
                normalized: normalized.to_owned(),
                display: display.to_owned(),
                origins: BTreeSet::new(),
            })
            .origins
            .insert(origin);
    }

    fn hide(&mut self, normalized: &str, display: &str, origin: TagOrigin, reason: HiddenReason) {
        let known = self
            .hidden
            .iter()
            .any(|tag| tag.normalized == normalized && tag.origin == origin);
        if !known {
            self.hidden.push(HiddenTag {
                normalized: normalized.to_owned(),
                display: display.to_owned(),
                origin,
                reason,
            });
        }
    }
}

/// Layer precedence (plan §6.5):
/// - Lightroom keywords, minus per-image removes and `hide` rules.
/// - Current-analysis AI tags after `map`, minus `block` and per-image removes.
/// - User-added tags after `map`.
///
/// Lightroom spelling wins for display.
#[must_use]
pub fn project(layers: &AnnotationLayers, vocabulary: &Vocabulary) -> Projection {
    let removed = |keyword: &str| layers.tag_edits.get(keyword) == Some(&EditOp::Remove);
    let mut builder = Builder::default();
    for keyword in &layers.lightroom {
        let name = keyword.normalized.as_str();
        if removed(name) {
            builder.hide(
                name,
                &keyword.display,
                TagOrigin::Lightroom,
                HiddenReason::Removed,
            );
        } else if vocabulary.is_hidden(name) {
            builder.hide(
                name,
                &keyword.display,
                TagOrigin::Lightroom,
                HiddenReason::HiddenByRule,
            );
        } else {
            builder.show(name, &keyword.display, TagOrigin::Lightroom);
        }
    }
    for tag in &layers.ai_tags {
        let resolved = vocabulary.resolve(tag);
        if vocabulary.blocks(tag) {
            builder.hide(resolved, resolved, TagOrigin::Ai, HiddenReason::Blocked);
        } else if removed(tag) || removed(resolved) {
            builder.hide(resolved, resolved, TagOrigin::Ai, HiddenReason::Removed);
        } else {
            builder.show(resolved, resolved, TagOrigin::Ai);
        }
    }
    for (keyword, op) in &layers.tag_edits {
        if *op == EditOp::Add {
            let resolved = vocabulary.resolve(keyword);
            builder.show(resolved, resolved, TagOrigin::User);
        }
    }
    // A keyword still visible from another layer is not listed as hidden.
    let Builder {
        visible,
        mut hidden,
    } = builder;
    hidden.retain(|tag| !visible.contains_key(&tag.normalized));
    Projection {
        description: layers
            .description_override
            .clone()
            .or_else(|| layers.ai_description.clone()),
        description_edited: layers.description_override.is_some(),
        tags: visible.into_values().collect(),
        hidden,
        categories: effective_categories(&layers.ai_categories, &layers.category_edits),
    }
}

/// AI categories with edits applied, in controlled order. `other` is dropped
/// when any other category is present.
#[must_use]
pub fn effective_categories(ai: &[String], edits: &BTreeMap<String, EditOp>) -> Vec<String> {
    let mut set: BTreeSet<&str> = ai.iter().map(String::as_str).collect();
    for (category, op) in edits {
        match op {
            EditOp::Add => {
                set.insert(category.as_str());
            }
            EditOp::Remove => {
                set.remove(category.as_str());
            }
        }
    }
    if set.len() > 1 {
        set.remove("other");
    }
    let mut categories: Vec<String> = set
        .into_iter()
        .filter(|category| category_rank(category).is_some())
        .map(str::to_owned)
        .collect();
    categories.sort_by_key(|category| category_rank(category));
    categories
}

/// Whether the edited set still has one to three categories.
#[must_use]
pub fn categories_fit(ai: &[String], edits: &BTreeMap<String, EditOp>) -> bool {
    (1..=MAX_CATEGORIES).contains(&effective_categories(ai, edits).len())
}

/// The edits that turn `ai` into `desired`, which must have one to three
/// known categories.
pub fn category_edits_for(
    ai: &[String],
    desired: &[String],
) -> Result<BTreeMap<String, EditOp>, AnnotationError> {
    for category in desired {
        check_category(category)?;
    }
    let mut edits = BTreeMap::new();
    for category in desired {
        if !ai.contains(category) {
            edits.insert(category.clone(), EditOp::Add);
        }
    }
    for category in ai {
        if !desired.contains(category) {
            edits.insert(category.clone(), EditOp::Remove);
        }
    }
    if categories_fit(ai, &edits) {
        Ok(edits)
    } else {
        Err(AnnotationError::CategoryCount)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::prelude::*;

    use super::{
        AnnotationLayers, HiddenReason, HiddenTag, LightroomKeyword, Projection, categories_fit,
        category_edits_for, effective_categories, project,
    };
    use crate::annotations::{
        AnnotationError, CATEGORIES, EditOp, RuleKind, TagOrigin, Vocabulary, VocabularyRule,
        category_rank,
    };

    fn words(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn ai(tags: &[&str]) -> AnnotationLayers {
        AnnotationLayers {
            ai_description: Some("A dog on grass.".to_owned()),
            ai_tags: words(tags),
            ai_categories: words(&["animals"]),
            ..AnnotationLayers::default()
        }
    }

    fn names(projection: &Projection) -> Vec<&str> {
        projection
            .tags
            .iter()
            .map(|tag| tag.normalized.as_str())
            .collect()
    }

    fn map(source: &str, target: &str) -> VocabularyRule {
        VocabularyRule {
            kind: RuleKind::Map,
            source: source.to_owned(),
            target: Some(target.to_owned()),
        }
    }

    #[test]
    fn user_edits_win_over_ai_tags_and_description() {
        let mut layers = ai(&["dog", "grass"]);
        layers.tag_edits.insert("grass".to_owned(), EditOp::Remove);
        layers.tag_edits.insert("puppy".to_owned(), EditOp::Add);
        layers.description_override = Some("My dog Rex.".to_owned());
        let projection = project(&layers, &Vocabulary::default());
        assert_eq!(projection.description.as_deref(), Some("My dog Rex."));
        assert!(projection.description_edited);
        assert_eq!(names(&projection), ["dog", "puppy"]);
        assert_eq!(
            projection.hidden,
            [HiddenTag {
                normalized: "grass".to_owned(),
                display: "grass".to_owned(),
                origin: TagOrigin::Ai,
                reason: HiddenReason::Removed,
            }]
        );
        assert_eq!(projection.categories, ["animals"]);
    }

    #[test]
    fn lightroom_keywords_keep_their_spelling_and_hide_only_locally() {
        let mut layers = AnnotationLayers {
            lightroom: vec![
                LightroomKeyword {
                    normalized: "iceland".into(),
                    display: "Iceland".into(),
                },
                LightroomKeyword {
                    normalized: "client x".into(),
                    display: "Client X".into(),
                },
            ],
            ..AnnotationLayers::default()
        };
        layers
            .tag_edits
            .insert("client x".to_owned(), EditOp::Remove);
        let hide = Vocabulary::new([VocabularyRule {
            kind: RuleKind::Hide,
            source: "iceland".into(),
            target: None,
        }])
        .unwrap();
        let projection = project(&layers, &hide);
        assert!(projection.tags.is_empty());
        let reasons: Vec<_> = projection
            .hidden
            .iter()
            .map(|tag| (tag.display.as_str(), tag.reason))
            .collect();
        assert_eq!(
            reasons,
            [
                ("Iceland", HiddenReason::HiddenByRule),
                ("Client X", HiddenReason::Removed)
            ]
        );
    }

    #[test]
    fn maps_rename_mochi_tags_but_never_lightroom_keywords() {
        let mut layers = ai(&["pup"]);
        layers.lightroom = vec![LightroomKeyword {
            normalized: "pup".into(),
            display: "Pup".into(),
        }];
        layers.tag_edits.insert("pup".to_owned(), EditOp::Add);
        let projection = project(&layers, &Vocabulary::new([map("pup", "dog")]).unwrap());
        let dog = &projection.tags[0];
        assert_eq!(dog.normalized, "dog");
        assert_eq!(
            dog.origins,
            BTreeSet::from([TagOrigin::Ai, TagOrigin::User])
        );
        let pup = &projection.tags[1];
        assert_eq!(
            (pup.display.as_str(), &pup.origins),
            ("Pup", &BTreeSet::from([TagOrigin::Lightroom]))
        );
    }

    #[test]
    fn blocked_ai_tags_are_hidden_but_user_tags_are_not() {
        let mut layers = ai(&["telescope", "sky"]);
        layers.tag_edits.insert("telescope".to_owned(), EditOp::Add);
        let block = Vocabulary::new([VocabularyRule {
            kind: RuleKind::Block,
            source: "telescope".into(),
            target: None,
        }])
        .unwrap();
        let projection = project(&layers, &block);
        assert_eq!(names(&projection), ["sky", "telescope"]);
        assert_eq!(
            projection.tags[1].origins,
            BTreeSet::from([TagOrigin::User])
        );
        assert!(
            projection.hidden.is_empty(),
            "a hidden entry that is visible elsewhere is dropped"
        );
    }

    #[test]
    fn one_chip_per_keyword_lists_every_origin() {
        let mut layers = ai(&["dog"]);
        layers.lightroom = vec![LightroomKeyword {
            normalized: "dog".into(),
            display: "Dog".into(),
        }];
        let projection = project(&layers, &Vocabulary::default());
        assert_eq!(projection.tags.len(), 1);
        assert_eq!(projection.tags[0].display, "Dog");
        assert_eq!(
            projection.tags[0].origins,
            BTreeSet::from([TagOrigin::Lightroom, TagOrigin::Ai])
        );
    }

    #[test]
    fn category_edits_are_diffed_against_the_analysis_and_bounded() {
        let analysis = words(&["landscape", "nature"]);
        let edits = category_edits_for(&analysis, &words(&["nature", "travel"])).unwrap();
        assert_eq!(
            edits,
            BTreeMap::from([
                ("landscape".to_owned(), EditOp::Remove),
                ("travel".to_owned(), EditOp::Add),
            ])
        );
        assert_eq!(
            effective_categories(&analysis, &edits),
            ["nature", "travel"]
        );
        assert_eq!(
            category_edits_for(&analysis, &[]),
            Err(AnnotationError::CategoryCount)
        );
        assert_eq!(
            category_edits_for(&analysis, &words(&["people", "animals", "food", "sports"])),
            Err(AnnotationError::CategoryCount)
        );
        assert_eq!(
            category_edits_for(&analysis, &words(&["pets"])),
            Err(AnnotationError::UnknownCategory)
        );
        let other = category_edits_for(&[], &words(&["other", "street"])).unwrap();
        assert_eq!(effective_categories(&[], &other), ["street"]);
        assert!(!categories_fit(
            &analysis,
            &BTreeMap::from([
                ("landscape".to_owned(), EditOp::Remove),
                ("nature".to_owned(), EditOp::Remove),
            ])
        ));
    }

    const WORDS: [&str; 5] = ["dog", "cat", "sky", "tree", "car"];

    fn word() -> impl Strategy<Value = String> {
        prop::sample::select(WORDS.to_vec()).prop_map(str::to_owned)
    }

    fn op() -> impl Strategy<Value = EditOp> {
        prop_oneof![Just(EditOp::Add), Just(EditOp::Remove)]
    }

    fn layers() -> impl Strategy<Value = AnnotationLayers> {
        (
            prop::collection::vec(word(), 0..4),
            prop::collection::vec(word(), 0..5),
            prop::collection::btree_map(word(), op(), 0..4),
        )
            .prop_map(|(lightroom, ai_tags, tag_edits)| AnnotationLayers {
                lightroom: lightroom
                    .into_iter()
                    .map(|word| LightroomKeyword {
                        display: word.to_uppercase(),
                        normalized: word,
                    })
                    .collect(),
                ai_tags,
                tag_edits,
                ..AnnotationLayers::default()
            })
    }

    fn rules(kind: RuleKind) -> impl Strategy<Value = Vocabulary> {
        prop::collection::vec((word(), word()), 0..6).prop_map(move |pairs| {
            let mut vocabulary = Vocabulary::default();
            for (source, target) in pairs {
                let target = (kind == RuleKind::Map).then_some(target);
                let _ = vocabulary.insert(VocabularyRule {
                    kind,
                    source,
                    target,
                });
            }
            vocabulary
        })
    }

    fn with_origin(projection: &Projection, origin: TagOrigin) -> BTreeSet<String> {
        projection
            .tags
            .iter()
            .filter(|tag| tag.origins.contains(&origin))
            .map(|tag| tag.normalized.clone())
            .collect()
    }

    proptest! {
        #[test]
        fn maps_never_change_lightroom_keywords(layers in layers(), vocabulary in rules(RuleKind::Map)) {
            prop_assert_eq!(
                with_origin(&project(&layers, &vocabulary), TagOrigin::Lightroom),
                with_origin(&project(&layers, &Vocabulary::default()), TagOrigin::Lightroom)
            );
        }

        #[test]
        fn hide_rules_never_change_mochi_tags(layers in layers(), vocabulary in rules(RuleKind::Hide)) {
            for origin in [TagOrigin::Ai, TagOrigin::User] {
                prop_assert_eq!(
                    with_origin(&project(&layers, &vocabulary), origin),
                    with_origin(&project(&layers, &Vocabulary::default()), origin)
                );
            }
        }

        #[test]
        fn removed_keywords_never_show_from_lightroom_or_ai(layers in layers(), vocabulary in rules(RuleKind::Map)) {
            let projection = project(&layers, &vocabulary);
            for (keyword, op) in &layers.tag_edits {
                if *op == EditOp::Remove {
                    prop_assert!(projection.tags.iter().all(|tag| tag.normalized != *keyword
                        || !(tag.origins.contains(&TagOrigin::Lightroom) || tag.origins.contains(&TagOrigin::Ai))));
                }
            }
        }

        #[test]
        fn visible_tags_are_unique_and_sorted(layers in layers(), vocabulary in rules(RuleKind::Map)) {
            let projection = project(&layers, &vocabulary);
            prop_assert!(projection.tags.windows(2).all(|pair| pair[0].normalized < pair[1].normalized));
        }

        #[test]
        fn categories_are_controlled_sorted_and_exclude_redundant_other(
            ai in prop::collection::vec(prop::sample::select(CATEGORIES.to_vec()), 0..4),
            edits in prop::collection::btree_map(prop::sample::select(CATEGORIES.to_vec()).prop_map(str::to_owned), op(), 0..4),
        ) {
            let ai: Vec<String> = ai.into_iter().map(str::to_owned).collect();
            let categories = effective_categories(&ai, &edits);
            prop_assert!(categories.windows(2).all(|pair| category_rank(&pair[0]) < category_rank(&pair[1])));
            prop_assert!(categories.len() <= 1 || !categories.iter().any(|category| category == "other"));
        }
    }
}
