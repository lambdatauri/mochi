//! Library-wide vocabulary rules (plan §6.5).

use std::collections::{BTreeMap, BTreeSet};

use super::{AnnotationError, RuleKind};

/// One rule, with keywords in normalized form. `target` is set only for `map`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VocabularyRule {
    pub kind: RuleKind,
    pub source: String,
    pub target: Option<String>,
}

/// `map` renames or merges Mochi tags, `block` drops a keyword from AI
/// output, and `hide` hides a Lightroom keyword. Map chains resolve
/// transitively and can never form a cycle.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Vocabulary {
    maps: BTreeMap<String, String>,
    blocked: BTreeSet<String>,
    hidden: BTreeSet<String>,
}

impl Vocabulary {
    pub fn new(rules: impl IntoIterator<Item = VocabularyRule>) -> Result<Self, AnnotationError> {
        let mut vocabulary = Self::default();
        for rule in rules {
            vocabulary.insert(rule)?;
        }
        Ok(vocabulary)
    }

    /// Add a rule, or leave the vocabulary unchanged and explain why not.
    pub fn insert(&mut self, rule: VocabularyRule) -> Result<(), AnnotationError> {
        let VocabularyRule {
            kind,
            source,
            target,
        } = rule;
        let fresh = match kind {
            RuleKind::Map => {
                let target = target.ok_or(AnnotationError::MissingTarget)?;
                if target == source {
                    return Err(AnnotationError::SelfMap);
                }
                if self.maps.contains_key(&source) {
                    return Err(AnnotationError::DuplicateRule);
                }
                // Existing chains are acyclic, so this walk terminates; it
                // ends at `source` only if the new edge would close a loop.
                if self.resolve(&target) == source.as_str() {
                    return Err(AnnotationError::MapCycle);
                }
                self.maps.insert(source, target).is_none()
            }
            RuleKind::Block => self.blocked.insert(source),
            RuleKind::Hide => self.hidden.insert(source),
        };
        if fresh {
            Ok(())
        } else {
            Err(AnnotationError::DuplicateRule)
        }
    }

    /// The final keyword of `keyword`'s map chain.
    #[must_use]
    pub fn resolve<'a>(&'a self, keyword: &'a str) -> &'a str {
        let mut current = keyword;
        while let Some(next) = self.maps.get(current) {
            current = next;
        }
        current
    }

    /// Whether `keyword`, or any keyword it maps through, is blocked.
    #[must_use]
    pub fn blocks(&self, keyword: &str) -> bool {
        let mut current = keyword;
        loop {
            if self.blocked.contains(current) {
                return true;
            }
            match self.maps.get(current) {
                Some(next) => current = next,
                None => return false,
            }
        }
    }

    #[must_use]
    pub fn is_hidden(&self, keyword: &str) -> bool {
        self.hidden.contains(keyword)
    }

    /// `keyword` and every keyword whose map chain passes through it: the
    /// keywords whose images change when a rule on `keyword` changes.
    #[must_use]
    pub fn feeding(&self, keyword: &str) -> BTreeSet<String> {
        let mut result = BTreeSet::from([keyword.to_owned()]);
        for source in self.maps.keys() {
            let mut current = source.as_str();
            while let Some(next) = self.maps.get(current) {
                if next == keyword {
                    result.insert(source.clone());
                    break;
                }
                current = next;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Vocabulary, VocabularyRule};
    use crate::annotations::{AnnotationError, RuleKind};

    fn map(source: &str, target: &str) -> VocabularyRule {
        VocabularyRule {
            kind: RuleKind::Map,
            source: source.to_owned(),
            target: Some(target.to_owned()),
        }
    }

    fn rule(kind: RuleKind, source: &str) -> VocabularyRule {
        VocabularyRule {
            kind,
            source: source.to_owned(),
            target: None,
        }
    }

    #[test]
    fn map_chains_resolve_transitively() {
        let vocabulary = Vocabulary::new([map("pup", "puppy"), map("puppy", "dog")]).unwrap();
        assert_eq!(vocabulary.resolve("pup"), "dog");
        assert_eq!(vocabulary.resolve("puppy"), "dog");
        assert_eq!(vocabulary.resolve("cat"), "cat");
    }

    #[test]
    fn cycles_self_maps_and_duplicates_are_rejected() {
        assert_eq!(
            Vocabulary::new([map("a", "b"), map("b", "a")]),
            Err(AnnotationError::MapCycle)
        );
        assert_eq!(
            Vocabulary::new([map("a", "b"), map("b", "c"), map("c", "a")]),
            Err(AnnotationError::MapCycle)
        );
        assert_eq!(
            Vocabulary::new([map("a", "a")]),
            Err(AnnotationError::SelfMap)
        );
        assert_eq!(
            Vocabulary::new([map("a", "b"), map("a", "c")]),
            Err(AnnotationError::DuplicateRule)
        );
        assert_eq!(
            Vocabulary::new([rule(RuleKind::Block, "x"), rule(RuleKind::Block, "x")]),
            Err(AnnotationError::DuplicateRule)
        );
        assert_eq!(
            Vocabulary::new([rule(RuleKind::Map, "x")]),
            Err(AnnotationError::MissingTarget)
        );
    }

    #[test]
    fn a_rejected_rule_leaves_the_vocabulary_unchanged() {
        let mut vocabulary = Vocabulary::new([map("a", "b")]).unwrap();
        let before = vocabulary.clone();
        assert!(vocabulary.insert(map("b", "a")).is_err());
        assert_eq!(vocabulary, before);
    }

    #[test]
    fn block_applies_anywhere_along_a_map_chain() {
        let vocabulary = Vocabulary::new([
            map("pup", "puppy"),
            map("puppy", "dog"),
            rule(RuleKind::Block, "puppy"),
        ])
        .unwrap();
        assert!(vocabulary.blocks("pup"));
        assert!(vocabulary.blocks("puppy"));
        assert!(!vocabulary.blocks("dog"));
    }

    #[test]
    fn feeding_lists_every_keyword_whose_chain_passes_through() {
        let vocabulary = Vocabulary::new([
            map("pup", "puppy"),
            map("puppy", "dog"),
            map("kitten", "cat"),
        ])
        .unwrap();
        assert_eq!(
            vocabulary.feeding("puppy"),
            BTreeSet::from(["pup".to_owned(), "puppy".to_owned()])
        );
        assert_eq!(
            vocabulary.feeding("dog"),
            BTreeSet::from(["dog".to_owned(), "pup".to_owned(), "puppy".to_owned()])
        );
        assert!(
            Vocabulary::new([rule(RuleKind::Hide, "sky")])
                .unwrap()
                .is_hidden("sky")
        );
    }
}
