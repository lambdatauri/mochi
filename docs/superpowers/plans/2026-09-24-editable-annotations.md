# Editable Annotations (Phase 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let users edit descriptions, tags, and categories per image and in bulk, and administer a tag vocabulary. Edits live in a layer over immutable AI analyses and are projected into keywords, categories, and full-text search.

**Architecture:** Pure layering rules live in `mochi-core::annotations`: normalization, vocabulary rules, and the projection. `mochi-db` stores the layers in a new migration. It recomputes the derived `asset_keywords`, `asset_categories`, and `search_documents` rows inside the transaction of every per-image edit. Vocabulary rules and large bulk edits instead mark assets for a persisted `search_projection` job. `mochi-app` adds that job's handler, a small `AnnotationService`, and narrow Tauri commands. The React UI adds an editor in the detail panel, multi-select with a bulk bar, and a Tags screen.

**Tech Stack:** Rust 2024 (rusqlite 0.32 with bundled SQLite/FTS5, serde, thiserror, uuid, proptest for property tests), Tauri 2 with ts-rs bindings, React 19 and TypeScript 5.9 strict, Vitest and Testing Library.

**Spec:** `docs/implementation-plan.md` §6.5, §7.3, §9 and `docs/decisions/0007-editable-analysis-results.md`. Read both before starting.

## Scope

In scope, per the spec:

- The layers: analyses (storage only), Lightroom location keywords (storage only), description overrides, per-image tag and category edits, and `map`/`block`/`hide` vocabulary rules.
- The derived projection into `asset_keywords`, `asset_categories`, and `search_documents`, including for newly registered assets.
- Per-image editing, bulk editing of a selection with exact one-level undo, and the Tags screen.

Deferred, because the subsystem it depends on does not exist yet. The next plan for that subsystem owns it:

- Writing analyses from inference. There is no `mochi-inference` yet. `Database::record_analysis` is the entry point that the inference plan calls.
- Filling `location_keywords` from XMP. XMP import is not wired into indexing (`docs/status.md`, next step 4). The table and its projection rules are built here.
- **Analyze missing**, **Re-analyze**, the Processing screen, and folder/source/search scopes for bulk edits. These arrive with the §7.4 analysis-scope controls.
- The XMP write ledger and sync diff (§4.2). These arrive with the XMP write-back plan.
- The library filters (edited by me, unanalyzed, older model, has hidden tags, tag origin). These arrive with the search UI.
- The packaged-app Playwright flow from §9.1. Playwright is not set up in `ui/` yet; the native release-gate work adds it. This plan covers the same flows with Rust integration tests and Vitest component tests.

## Global Constraints

- Stable Rust, edition 2024, `rust-version = "1.85"`. Do not use `unsafe`.
- Typed errors with `thiserror` in libraries. Messages shown to users contain no paths, model output, or credentials.
- Never edit an existing migration. Add `mochi-db/migrations/0008_annotations.sql` and bump `SCHEMA_VERSION` to 8.
- SQLite is authoritative, and all writes go through `DatabaseWriter`. Reads in Tauri commands use `ReadPool`.
- Rust owns every rule. The frontend sends edit commands and renders what Rust returns.
- Tag normalization (plan §6.4): trim, lowercase, turn underscores into spaces, collapse whitespace, and deduplicate. The limit is 64 characters.
- Controlled categories, in this order: `people, animals, nature, landscape, architecture, interiors, street, travel, events, sports, food, product, vehicles, art-abstract, documents, other`. An image with categories has 1–3 of them. Drop `other` when another category is present.
- A description is at most 2000 characters, trimmed.
- A bulk edit covers at most 10,000 images. Up to 500 apply in one transaction; larger edits run as a persisted job in chunks of 500.
- Before committing Rust: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features`.
- Before committing UI, from `ui/`: `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build`.
- Each commit message ends with:

```
Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>
```

---

## File map

| File | Responsibility |
|---|---|
| `mochi-core/src/annotations.rs` (create) | Constants, `AnnotationError`, tag/category/description validation, `TagOrigin`, `EditOp`, `RuleKind`, `BulkOperation` |
| `mochi-core/src/annotations/vocabulary.rs` (create) | `Vocabulary`, `VocabularyRule`: map chains, cycle rejection, the affected-keyword set |
| `mochi-core/src/annotations/projection.rs` (create) | `AnnotationLayers`, `project`, `Projection`, category helpers |
| `mochi-db/migrations/0008_annotations.sql` (create) | All new tables |
| `mochi-db/src/annotations.rs` (create) | Loading layers, writing the projection, `record_analysis`, per-image edits |
| `mochi-db/src/projection_queue.rs` (create) | `ProjectionJob` payload, dirty set, vocabulary rule writes, drain |
| `mochi-db/src/bulk_edit.rs` (create) | Starting, chunking, and undoing bulk edits |
| `mochi-db/src/annotation_views.rs` (create) | Read models: annotations, keywords, rules, impact, latest bulk edit |
| `mochi-db/src/{lib,search,views}.rs` (modify) | Migration, errors, re-exports, search writer, projection on registration, detail |
| `mochi-app/src/annotations.rs` (create) | `ProjectionJobHandler`, `AnnotationService` |
| `mochi-app/src/annotation_commands.rs` (create) | Tauri commands for editing |
| `mochi-app/src/{lib,ipc,shell}.rs`, `build.rs`, `capabilities/main.json` (modify) | Wiring, DTOs, permissions |
| `ui/src/labels.ts` (create) | Display labels for origins, hidden reasons, rules |
| `ui/src/views/AnnotationsEditor.tsx` (create) | Detail-panel editor |
| `ui/src/views/BulkBar.tsx` (create) | Bulk actions for a selection |
| `ui/src/views/TagsView.tsx` (create) | Tag vocabulary screen |
| `ui/src/{api,format}.ts`, `App.tsx`, `views/{AssetPanel,LibraryView}.tsx`, `styles.css` (modify) | Wiring |

---

### Task 1: Annotation primitives in `mochi-core`

**Files:**
- Create: `mochi-core/src/annotations.rs`
- Create (empty for now): `mochi-core/src/annotations/vocabulary.rs`, `mochi-core/src/annotations/projection.rs`
- Modify: `mochi-core/src/lib.rs` (add `pub mod annotations;` after `pub mod preview;`)

**Interfaces:**
- Produces: `mochi_core::annotations::{CATEGORIES, MAX_TAG_CHARS, MAX_CATEGORIES, MAX_DESCRIPTION_CHARS, AnnotationError, normalize_tag, normalize_tags, category_rank, check_category, check_description, TagOrigin, EditOp, RuleKind, BulkOperation}`.
- `TagOrigin::{Lightroom, Ai, User}` with `as_str()` returning `"lightroom_xmp" | "loupe_ai" | "loupe_user"` and `from_stored(&str) -> Option<Self>`.
- `EditOp::{Add, Remove}` with `as_str()` returning `"add" | "remove"` and `from_stored`.
- `RuleKind::{Map, Block, Hide}` with `as_str()` returning `"map" | "block" | "hide"` and `from_stored`.
- `BulkOperation::{AddTags(Vec<String>), RemoveTags(Vec<String>), AddCategories(Vec<String>), RemoveCategories(Vec<String>), ClearDescriptions}`, serialized as `{"op":"add_tags","values":[...]}`, and `fn normalized(self) -> Result<Self, AnnotationError>`.

- [ ] **Step 1: Write the failing tests**

Create `mochi-core/src/annotations/vocabulary.rs` and `mochi-core/src/annotations/projection.rs` as empty files. Create `mochi-core/src/annotations.rs` with only the module header and tests:

```rust
//! Editable analysis results (implementation plan §6.5).
//!
//! AI analyses are immutable. User edits and library-wide vocabulary rules
//! are separate layers, and [`project`] combines them with Lightroom keywords
//! into what the library shows and searches. Keywords are identified here by
//! their normalized text; storage maps them to durable IDs.

#[cfg(test)]
mod tests {
    use super::{
        AnnotationError, BulkOperation, EditOp, RuleKind, TagOrigin, check_category,
        check_description, normalize_tag, normalize_tags,
    };

    #[test]
    fn tags_are_normalized_like_analysis_output() {
        assert_eq!(normalize_tag("  Night_Sky\t Stars ").unwrap(), "night sky stars");
        assert_eq!(normalize_tag(" _ "), Err(AnnotationError::EmptyTag));
        assert_eq!(normalize_tag(&"a".repeat(65)), Err(AnnotationError::TagTooLong));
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
        assert_eq!(check_category("Animals"), Err(AnnotationError::UnknownCategory));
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
```

Add `pub mod annotations;` to `mochi-core/src/lib.rs` directly below `pub mod preview;`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p mochi-core annotations`
Expected: FAIL to compile with `unresolved imports` for `AnnotationError`, `normalize_tag`, and the others.

- [ ] **Step 3: Implement the primitives**

Insert this between the module header and `#[cfg(test)]` in `mochi-core/src/annotations.rs`:

```rust
mod projection;
mod vocabulary;

pub use projection::{
    AnnotationLayers, HiddenReason, HiddenTag, LightroomKeyword, ProjectedTag, Projection,
    categories_fit, category_edits_for, effective_categories, project,
};
pub use vocabulary::{Vocabulary, VocabularyRule};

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
    /// Rename or merge a Mochi tag into another.
    Map,
    /// Drop a keyword from AI output.
    Block,
    /// Hide a Lightroom keyword in Mochi; XMP is never changed.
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
```

The two `pub use` lines refer to items that Tasks 2 and 3 add. Keep the two `mod` lines, since empty module files compile, but comment out both `pub use` lines for now. Task 2 restores the vocabulary line and Task 3 the projection line.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-core annotations`
Expected: PASS (5 tests).

- [ ] **Step 5: Commit**

```bash
git add mochi-core/src/lib.rs mochi-core/src/annotations.rs mochi-core/src/annotations/
git commit -m "feat(core): add annotation validation and edit primitives

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 2: Vocabulary rules in `mochi-core`

**Files:**
- Modify: `mochi-core/src/annotations/vocabulary.rs`
- Modify: `mochi-core/src/annotations.rs` (uncomment `pub use vocabulary::{Vocabulary, VocabularyRule};`)

**Interfaces:**
- Consumes: `AnnotationError`, `RuleKind` (Task 1).
- Produces:
  - `pub struct VocabularyRule { pub kind: RuleKind, pub source: String, pub target: Option<String> }`
  - `Vocabulary::new(impl IntoIterator<Item = VocabularyRule>) -> Result<Vocabulary, AnnotationError>`
  - `Vocabulary::insert(&mut self, VocabularyRule) -> Result<(), AnnotationError>`
  - `Vocabulary::resolve(&self, &str) -> &str`
  - `Vocabulary::blocks(&self, &str) -> bool`
  - `Vocabulary::is_hidden(&self, &str) -> bool`
  - `Vocabulary::feeding(&self, &str) -> BTreeSet<String>`
  - `Vocabulary` derives `Default`.

- [ ] **Step 1: Write the failing tests**

Write `mochi-core/src/annotations/vocabulary.rs`:

```rust
//! Library-wide vocabulary rules (plan §6.5).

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
        assert_eq!(Vocabulary::new([map("a", "a")]), Err(AnnotationError::SelfMap));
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
        let vocabulary =
            Vocabulary::new([map("pup", "puppy"), map("puppy", "dog"), rule(RuleKind::Block, "puppy")])
                .unwrap();
        assert!(vocabulary.blocks("pup"));
        assert!(vocabulary.blocks("puppy"));
        assert!(!vocabulary.blocks("dog"));
    }

    #[test]
    fn feeding_lists_every_keyword_whose_chain_passes_through() {
        let vocabulary =
            Vocabulary::new([map("pup", "puppy"), map("puppy", "dog"), map("kitten", "cat")])
                .unwrap();
        assert_eq!(
            vocabulary.feeding("puppy"),
            BTreeSet::from(["pup".to_owned(), "puppy".to_owned()])
        );
        assert_eq!(
            vocabulary.feeding("dog"),
            BTreeSet::from(["dog".to_owned(), "pup".to_owned(), "puppy".to_owned()])
        );
        assert!(Vocabulary::new([rule(RuleKind::Hide, "sky")]).unwrap().is_hidden("sky"));
    }
}
```

In `mochi-core/src/annotations.rs`, uncomment `pub use vocabulary::{Vocabulary, VocabularyRule};`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p mochi-core vocabulary`
Expected: FAIL to compile with `cannot find type Vocabulary`.

- [ ] **Step 3: Implement `Vocabulary`**

Insert this above `#[cfg(test)]` in `vocabulary.rs`:

```rust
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
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-core vocabulary`
Expected: PASS (5 tests).

- [ ] **Step 5: Commit**

```bash
git add mochi-core/src/annotations.rs mochi-core/src/annotations/vocabulary.rs
git commit -m "feat(core): add vocabulary rules with cycle-free map chains

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 3: The projection in `mochi-core`

**Files:**
- Modify: `mochi-core/src/annotations/projection.rs`
- Modify: `mochi-core/src/annotations.rs` (uncomment the `pub use projection::{…};` line)
- Modify: `mochi-core/Cargo.toml` (`[dev-dependencies]` add `proptest = "1.7"`)

**Interfaces:**
- Consumes: `Vocabulary`, `EditOp`, `TagOrigin`, `category_rank`, `check_category`, `MAX_CATEGORIES`, `AnnotationError`.
- Produces:
  - `pub struct LightroomKeyword { pub normalized: String, pub display: String }`
  - `#[derive(Default)] pub struct AnnotationLayers { pub lightroom: Vec<LightroomKeyword>, pub ai_description: Option<String>, pub ai_tags: Vec<String>, pub ai_categories: Vec<String>, pub description_override: Option<String>, pub tag_edits: BTreeMap<String, EditOp>, pub category_edits: BTreeMap<String, EditOp> }`
  - `pub struct ProjectedTag { pub normalized: String, pub display: String, pub origins: BTreeSet<TagOrigin> }`
  - `pub enum HiddenReason { Removed, Blocked, HiddenByRule }`
  - `pub struct HiddenTag { pub normalized: String, pub display: String, pub origin: TagOrigin, pub reason: HiddenReason }`
  - `#[derive(Default)] pub struct Projection { pub description: Option<String>, pub description_edited: bool, pub tags: Vec<ProjectedTag>, pub hidden: Vec<HiddenTag>, pub categories: Vec<String> }`
  - `pub fn project(&AnnotationLayers, &Vocabulary) -> Projection`
  - `pub fn effective_categories(&[String], &BTreeMap<String, EditOp>) -> Vec<String>`
  - `pub fn categories_fit(&[String], &BTreeMap<String, EditOp>) -> bool`
  - `pub fn category_edits_for(ai: &[String], desired: &[String]) -> Result<BTreeMap<String, EditOp>, AnnotationError>`

- [ ] **Step 1: Write the failing tests**

Add `proptest = "1.7"` under `[dev-dependencies]` in `mochi-core/Cargo.toml`. Uncomment the projection `pub use` in `annotations.rs`. Write `projection.rs`:

```rust
//! Combine Lightroom keywords, the current analysis, user edits, and
//! vocabulary rules into what the library shows (plan §6.5).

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
        projection.tags.iter().map(|tag| tag.normalized.as_str()).collect()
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
                LightroomKeyword { normalized: "iceland".into(), display: "Iceland".into() },
                LightroomKeyword { normalized: "client x".into(), display: "Client X".into() },
            ],
            ..AnnotationLayers::default()
        };
        layers.tag_edits.insert("client x".to_owned(), EditOp::Remove);
        let hide = Vocabulary::new([VocabularyRule {
            kind: RuleKind::Hide,
            source: "iceland".into(),
            target: None,
        }])
        .unwrap();
        let projection = project(&layers, &hide);
        assert!(projection.tags.is_empty());
        let reasons: Vec<_> = projection.hidden.iter().map(|tag| (tag.display.as_str(), tag.reason)).collect();
        assert_eq!(
            reasons,
            [("Iceland", HiddenReason::HiddenByRule), ("Client X", HiddenReason::Removed)]
        );
    }

    #[test]
    fn maps_rename_mochi_tags_but_never_lightroom_keywords() {
        let mut layers = ai(&["pup"]);
        layers.lightroom = vec![LightroomKeyword { normalized: "pup".into(), display: "Pup".into() }];
        layers.tag_edits.insert("pup".to_owned(), EditOp::Add);
        let projection = project(&layers, &Vocabulary::new([map("pup", "dog")]).unwrap());
        let dog = &projection.tags[0];
        assert_eq!(dog.normalized, "dog");
        assert_eq!(dog.origins, BTreeSet::from([TagOrigin::Ai, TagOrigin::User]));
        let pup = &projection.tags[1];
        assert_eq!((pup.display.as_str(), &pup.origins), ("Pup", &BTreeSet::from([TagOrigin::Lightroom])));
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
        assert_eq!(projection.tags[1].origins, BTreeSet::from([TagOrigin::User]));
        assert!(projection.hidden.is_empty(), "a hidden entry that is visible elsewhere is dropped");
    }

    #[test]
    fn one_chip_per_keyword_lists_every_origin() {
        let mut layers = ai(&["dog"]);
        layers.lightroom = vec![LightroomKeyword { normalized: "dog".into(), display: "Dog".into() }];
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
        assert_eq!(effective_categories(&analysis, &edits), ["nature", "travel"]);
        assert_eq!(category_edits_for(&analysis, &[]), Err(AnnotationError::CategoryCount));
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
        assert!(!categories_fit(&analysis, &BTreeMap::from([
            ("landscape".to_owned(), EditOp::Remove),
            ("nature".to_owned(), EditOp::Remove),
        ])));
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
                    .map(|word| LightroomKeyword { display: word.to_uppercase(), normalized: word })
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
                let _ = vocabulary.insert(VocabularyRule { kind, source, target });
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
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p mochi-core projection`
Expected: FAIL to compile with `cannot find struct AnnotationLayers`.

- [ ] **Step 3: Implement the projection**

Insert this above `#[cfg(test)]` in `projection.rs`:

```rust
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
            builder.hide(name, &keyword.display, TagOrigin::Lightroom, HiddenReason::Removed);
        } else if vocabulary.is_hidden(name) {
            builder.hide(name, &keyword.display, TagOrigin::Lightroom, HiddenReason::HiddenByRule);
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
    let Builder { visible, mut hidden } = builder;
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
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-core`
Expected: PASS (every earlier `mochi-core` test plus 6 unit tests and 5 property tests).

- [ ] **Step 5: Lint and commit**

Run: `cargo clippy -p mochi-core --all-targets -- -D warnings`
Expected: no warnings.

```bash
git add mochi-core/Cargo.toml Cargo.lock mochi-core/src/annotations.rs mochi-core/src/annotations/projection.rs
git commit -m "feat(core): project annotation layers into visible tags and categories

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 4: Storage, analyses, and the projection writer in `mochi-db`

**Files:**
- Create: `mochi-db/migrations/0008_annotations.sql`
- Create: `mochi-db/src/annotations.rs`
- Modify: `mochi-db/src/lib.rs` (migration list, `SCHEMA_VERSION`, `DbError`, module and re-exports, `register_hashed_location`, the `browse_index_migration_upgrades_existing_database` test, `test_support`)
- Modify: `mochi-db/src/search.rs` (extract `write_search_document`)

**Interfaces:**
- Consumes: everything in `mochi_core::annotations`.
- Produces:
  - `pub struct NewAnalysis<'a> { pub model_identity: &'a str, pub prompt_version: &'a str, pub preview_sha256: Option<&'a str>, pub description: &'a str, pub tags: &'a [String], pub categories: &'a [String], pub duration_ms: u64 }`
  - `Database::record_analysis(&mut self, Uuid, &NewAnalysis<'_>) -> Result<Uuid, DbError>`
  - Crate-internal helpers used by Tasks 5–8:
    - `require_asset(&Connection, &str) -> Result<(), DbError>`
    - `keyword_id(&Connection, normalized: &str, display: &str) -> Result<String, DbError>`
    - `set_tag_edit(&Connection, asset: &str, keyword: &str, EditOp) -> Result<(), DbError>`
    - `load_layers(&Connection, &str) -> Result<(AnnotationLayers, Option<CurrentAnalysis>), DbError>`
    - `load_vocabulary(&Connection) -> Result<Vocabulary, DbError>`
    - `write_projection(&Connection, &str, &Vocabulary) -> Result<Projection, DbError>`
    - `refresh(&Connection, &str) -> Result<Projection, DbError>`
    - `pub(crate) struct CurrentAnalysis { pub id: String, pub model_identity: String, pub prompt_version: String, pub completed_at: String }`
  - New `DbError` variants: `Annotation(#[from] AnnotationError)`, `UnknownAsset`, `ScopeTooLarge`, `BulkEditPending`, `NothingToUndo`.

- [ ] **Step 1: Write the migration**

Create `mochi-db/migrations/0008_annotations.sql`:

```sql
-- Editable analysis results (plan §6.5, ADR 0007).

CREATE TABLE keywords (
    id TEXT PRIMARY KEY,
    normalized TEXT NOT NULL UNIQUE CHECK (length(normalized) > 0),
    display TEXT NOT NULL CHECK (length(display) > 0)
);

-- One row per logical asset, model, and prompt (plan §6.4). Re-analysis with
-- the same key replaces the row; user edits live in their own tables.
CREATE TABLE analyses (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    model_identity TEXT NOT NULL CHECK (length(model_identity) > 0),
    prompt_version TEXT NOT NULL CHECK (length(prompt_version) > 0),
    preview_sha256 TEXT CHECK (preview_sha256 IS NULL OR length(preview_sha256) = 64),
    description TEXT NOT NULL,
    categories_json TEXT NOT NULL,
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    completed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (asset_id, model_identity, prompt_version)
);

CREATE INDEX analyses_current ON analyses(asset_id, completed_at);

CREATE TABLE analysis_tags (
    analysis_id TEXT NOT NULL REFERENCES analyses(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (analysis_id, keyword_id)
) WITHOUT ROWID;

CREATE INDEX analysis_tags_keyword ON analysis_tags(keyword_id);

-- Keywords imported from each location's XMP (plan §4.1), filled once XMP
-- import is wired into indexing.
CREATE TABLE location_keywords (
    location_id TEXT NOT NULL REFERENCES file_locations(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    display TEXT NOT NULL CHECK (length(display) > 0),
    PRIMARY KEY (location_id, keyword_id)
) WITHOUT ROWID;

CREATE INDEX location_keywords_keyword ON location_keywords(keyword_id);

-- The user edit layer, keyed by logical asset so duplicate copies share it.
CREATE TABLE asset_description_overrides (
    asset_id TEXT PRIMARY KEY REFERENCES content_assets(id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) WITHOUT ROWID;

CREATE TABLE asset_tag_edits (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    op TEXT NOT NULL CHECK (op IN ('add', 'remove')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (asset_id, keyword_id)
) WITHOUT ROWID;

CREATE INDEX asset_tag_edits_keyword ON asset_tag_edits(keyword_id);

CREATE TABLE asset_category_edits (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    category TEXT NOT NULL CHECK (category IN (
        'people', 'animals', 'nature', 'landscape', 'architecture', 'interiors',
        'street', 'travel', 'events', 'sports', 'food', 'product', 'vehicles',
        'art-abstract', 'documents', 'other'
    )),
    op TEXT NOT NULL CHECK (op IN ('add', 'remove')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (asset_id, category)
) WITHOUT ROWID;

CREATE TABLE vocabulary_rules (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('map', 'block', 'hide')),
    source_keyword_id TEXT NOT NULL REFERENCES keywords(id),
    target_keyword_id TEXT REFERENCES keywords(id),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (kind, source_keyword_id),
    CHECK ((kind = 'map') = (target_keyword_id IS NOT NULL)),
    CHECK (target_keyword_id IS NULL OR target_keyword_id != source_keyword_id)
);

-- Derived projection, rebuilt from the layers above and never edited directly.
CREATE TABLE asset_keywords (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    origin TEXT NOT NULL CHECK (origin IN ('lightroom_xmp', 'loupe_ai', 'loupe_user')),
    display TEXT NOT NULL,
    PRIMARY KEY (asset_id, keyword_id, origin)
) WITHOUT ROWID;

CREATE INDEX asset_keywords_keyword ON asset_keywords(keyword_id);

CREATE TABLE asset_categories (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    category TEXT NOT NULL,
    PRIMARY KEY (asset_id, category)
) WITHOUT ROWID;

-- Assets whose projection must be rebuilt after a vocabulary change.
CREATE TABLE projection_dirty (
    asset_id TEXT PRIMARY KEY REFERENCES content_assets(id) ON DELETE CASCADE
) WITHOUT ROWID;

-- The most recent bulk edit, kept for one level of exact undo.
CREATE TABLE bulk_edit_batches (
    id TEXT PRIMARY KEY,
    operation_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'applied', 'undone')),
    skipped INTEGER NOT NULL DEFAULT 0 CHECK (skipped >= 0),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE bulk_edit_assets (
    batch_id TEXT NOT NULL REFERENCES bulk_edit_batches(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    applied INTEGER NOT NULL DEFAULT 0 CHECK (applied IN (0, 1)),
    PRIMARY KEY (batch_id, asset_id)
) WITHOUT ROWID;

-- The value each changed edit row had before the bulk edit; NULL means the
-- row did not exist.
CREATE TABLE bulk_edit_prior_rows (
    batch_id TEXT NOT NULL,
    asset_id TEXT NOT NULL,
    row_kind TEXT NOT NULL CHECK (row_kind IN ('tag', 'category', 'description')),
    row_key TEXT NOT NULL,
    prior_value TEXT,
    PRIMARY KEY (batch_id, asset_id, row_kind, row_key),
    FOREIGN KEY (batch_id, asset_id)
        REFERENCES bulk_edit_assets(batch_id, asset_id) ON DELETE CASCADE
) WITHOUT ROWID;
```

- [ ] **Step 2: Wire the migration and errors**

In `mochi-db/src/lib.rs`:
- Add `const ANNOTATIONS_MIGRATION: &str = include_str!("../migrations/0008_annotations.sql");` after `PREVIEWS_MIGRATION`.
- Set `const SCHEMA_VERSION: i64 = 8;`.
- Append `(8, ANNOTATIONS_MIGRATION),` to the migration array in `migrate`.
- Add `mod annotations;` and `pub use annotations::{NewAnalysis, TagEdits};` next to the other modules. `TagEdits` is defined in Task 5; add that name to the `pub use` then.
- Add these variants at the end of `DbError`:

```rust
    #[error(transparent)]
    Annotation(#[from] mochi_core::annotations::AnnotationError),
    #[error("the image does not exist")]
    UnknownAsset,
    #[error("a bulk edit is limited to 10,000 images")]
    ScopeTooLarge,
    #[error("a bulk edit is still being applied")]
    BulkEditPending,
    #[error("there is no bulk edit to undo")]
    NothingToUndo,
```

In the existing test `browse_index_migration_upgrades_existing_database`, change the `execute_batch` SQL so it also undoes migration 8. Tables with foreign keys are dropped first:

```rust
                // Recreate a version-5 database: undo every later migration.
                "DROP TABLE bulk_edit_prior_rows; DROP TABLE bulk_edit_assets; \
                 DROP TABLE bulk_edit_batches; DROP TABLE projection_dirty; \
                 DROP TABLE asset_categories; DROP TABLE asset_keywords; \
                 DROP TABLE vocabulary_rules; DROP TABLE asset_category_edits; \
                 DROP TABLE asset_tag_edits; DROP TABLE asset_description_overrides; \
                 DROP TABLE location_keywords; DROP TABLE analysis_tags; \
                 DROP TABLE analyses; DROP TABLE keywords; \
                 DROP TABLE asset_raw_metadata; DROP TABLE previews; \
                 DROP INDEX content_assets_discovered_at_id; \
                 DELETE FROM schema_migrations WHERE version >= 6;",
```

Add these to `test_support` in `lib.rs`. `analysis` is used by Tasks 4–8:

```rust
    pub fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    /// Record a completed analysis with the default test model and prompt.
    pub fn analyze(database: &mut Database, asset: Uuid, tags: &[&str], categories: &[&str]) {
        analyze_with(database, asset, "bonsai-27b-q1", tags, categories);
    }

    pub fn analyze_with(
        database: &mut Database,
        asset: Uuid,
        model: &str,
        tags: &[&str],
        categories: &[&str],
    ) {
        let (tags, categories) = (strings(tags), strings(categories));
        database
            .record_analysis(
                asset,
                &crate::NewAnalysis {
                    model_identity: model,
                    prompt_version: "loupe-photo-v3",
                    preview_sha256: None,
                    description: "A dog on grass.",
                    tags: &tags,
                    categories: &categories,
                    duration_ms: 5000,
                },
            )
            .unwrap();
    }
```

- [ ] **Step 3: Write the failing tests**

Create `mochi-db/src/annotations.rs` with the module header and tests:

```rust
//! Editable analysis results (plan §6.5): analyses, the user edit layer, and
//! the derived keyword, category, and search projection. Every write
//! recomputes the affected projection in the same transaction.

#[cfg(test)]
mod tests {
    use crate::test_support::{analyze, analyze_with, key, register};
    use crate::{Database, DbError};

    /// `normalized:origin` for each projected keyword, sorted.
    fn keywords(db: &Database, asset: uuid::Uuid) -> Vec<String> {
        let mut statement = db
            .connection
            .prepare(
                "SELECT k.normalized || ':' || a.origin FROM asset_keywords a \
                 JOIN keywords k ON k.id = a.keyword_id WHERE a.asset_id = ?1 \
                 ORDER BY k.normalized, a.origin",
            )
            .unwrap();
        statement
            .query_map([asset.to_string()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn analysis<'a>(tags: &'a [String], categories: &'a [String]) -> crate::NewAnalysis<'a> {
        crate::NewAnalysis {
            model_identity: "m",
            prompt_version: "p",
            preview_sha256: None,
            description: "d",
            tags,
            categories,
            duration_ms: 1,
        }
    }

    #[test]
    fn migration_creates_the_annotation_tables() {
        let db = Database::open_in_memory_for_tests();
        let tables: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN \
                 ('keywords', 'analyses', 'asset_tag_edits', 'vocabulary_rules', \
                  'asset_keywords', 'projection_dirty', 'bulk_edit_prior_rows')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 7);
    }

    #[test]
    fn a_recorded_analysis_is_projected_and_searchable() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "2026/trip/IMG_1.CR3", 1, 0);
        analyze(&mut db, asset, &["Dog", "green_grass", "dog"], &["animals", "nature"]);
        assert_eq!(keywords(&db, asset), ["dog:loupe_ai", "green grass:loupe_ai"]);
        assert_eq!(db.search_assets("grass", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("animals", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("trip", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("IMG_1", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn registration_projects_file_names_before_any_analysis() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        register(&mut db, source, "iceland/DSC_0042.ARW", 1, 0);
        assert_eq!(db.search_assets("iceland", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("DSC_0042", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn reanalysis_replaces_the_ai_layer_and_the_newest_model_is_current() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        analyze(&mut db, asset, &["dog", "meadow"], &["animals"]);
        assert_eq!(keywords(&db, asset), ["dog:loupe_ai", "meadow:loupe_ai"]);
        analyze_with(&mut db, asset, "custom-gguf", &["cat"], &["animals"]);
        assert_eq!(keywords(&db, asset), ["cat:loupe_ai"]);
        let analyses: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM analyses", [], |row| row.get(0))
            .unwrap();
        assert_eq!(analyses, 2);
    }

    #[test]
    fn analyses_reject_unknown_assets_and_categories() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        let tags = vec!["dog".to_owned()];
        let unknown = vec!["pets".to_owned()];
        assert!(matches!(
            db.record_analysis(uuid::Uuid::new_v4(), &analysis(&tags, &[])),
            Err(DbError::UnknownAsset)
        ));
        assert!(matches!(
            db.record_analysis(asset, &analysis(&tags, &unknown)),
            Err(DbError::Annotation(_))
        ));
    }
}
```

- [ ] **Step 4: Run the tests to verify they fail**

Run: `cargo test -p mochi-db annotations`
Expected: FAIL to compile with `cannot find struct NewAnalysis` and `no method named record_analysis`.

- [ ] **Step 5: Extract the search writer**

In `mochi-db/src/search.rs`, add this free function above `impl Database`. Make `Database::upsert_search_document` delegate to it:

```rust
/// Upsert the search row for `asset_id`; FTS follows through triggers.
pub(crate) fn write_search_document(
    connection: &rusqlite::Connection,
    asset_id: &str,
    document: &SearchDocument<'_>,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO search_documents(asset_id, description, tags, categories, filename, folder) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(asset_id) DO UPDATE SET \
         description = excluded.description, tags = excluded.tags, \
         categories = excluded.categories, filename = excluded.filename, \
         folder = excluded.folder",
        params![
            asset_id,
            document.description,
            document.tags,
            document.categories,
            document.filename,
            document.folder
        ],
    )?;
    Ok(())
}
```

```rust
    pub fn upsert_search_document(
        &mut self,
        asset_id: Uuid,
        document: &SearchDocument<'_>,
    ) -> Result<(), DbError> {
        write_search_document(&self.connection, &asset_id.to_string(), document)
    }
```

- [ ] **Step 6: Implement analyses and the projection writer**

Insert this above `#[cfg(test)]` in `mochi-db/src/annotations.rs`:

```rust
use mochi_core::annotations::{
    AnnotationLayers, EditOp, LightroomKeyword, Projection, RuleKind, Vocabulary, VocabularyRule,
    check_category, normalize_tags, project,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::search::{SearchDocument, write_search_document};
use crate::{Database, DbError};

/// A completed analysis to store (plan §6.4). Tags are normalized and
/// categories checked here; model output is validated before this call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewAnalysis<'a> {
    pub model_identity: &'a str,
    pub prompt_version: &'a str,
    pub preview_sha256: Option<&'a str>,
    pub description: &'a str,
    pub tags: &'a [String],
    pub categories: &'a [String],
    pub duration_ms: u64,
}

/// The newest completed analysis of an asset.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CurrentAnalysis {
    pub id: String,
    pub model_identity: String,
    pub prompt_version: String,
    pub completed_at: String,
}

impl Database {
    /// Store an analysis and rebuild the asset's projection. The same asset,
    /// model, and prompt replace the earlier result; user edits are untouched.
    pub fn record_analysis(
        &mut self,
        asset_id: Uuid,
        analysis: &NewAnalysis<'_>,
    ) -> Result<Uuid, DbError> {
        let tags = normalize_tags(analysis.tags)?;
        let mut categories: Vec<String> = Vec::with_capacity(analysis.categories.len());
        for category in analysis.categories {
            check_category(category)?;
            if !categories.contains(category) {
                categories.push(category.clone());
            }
        }
        let categories_json = serde_json::to_string(&categories)?;
        let duration_ms = i64::try_from(analysis.duration_ms)
            .map_err(|_| DbError::InvalidStoredValue("analyses.duration_ms"))?;
        let asset = asset_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_asset(&transaction, &asset)?;
        transaction.execute(
            "INSERT INTO analyses(id, asset_id, model_identity, prompt_version, preview_sha256, \
             description, categories_json, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(asset_id, model_identity, prompt_version) DO UPDATE SET \
             preview_sha256 = excluded.preview_sha256, description = excluded.description, \
             categories_json = excluded.categories_json, duration_ms = excluded.duration_ms, \
             completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                Uuid::new_v4().to_string(),
                asset,
                analysis.model_identity,
                analysis.prompt_version,
                analysis.preview_sha256,
                analysis.description.trim(),
                categories_json,
                duration_ms
            ],
        )?;
        let id: String = transaction.query_row(
            "SELECT id FROM analyses WHERE asset_id = ?1 AND model_identity = ?2 \
             AND prompt_version = ?3",
            params![asset, analysis.model_identity, analysis.prompt_version],
            |row| row.get(0),
        )?;
        transaction.execute("DELETE FROM analysis_tags WHERE analysis_id = ?1", [&id])?;
        for (position, tag) in tags.iter().enumerate() {
            let keyword = keyword_id(&transaction, tag, tag)?;
            transaction.execute(
                "INSERT INTO analysis_tags(analysis_id, keyword_id, position) VALUES (?1, ?2, ?3)",
                params![id, keyword, i64::try_from(position).unwrap_or(i64::MAX)],
            )?;
        }
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(Uuid::parse_str(&id)?)
    }
}

pub(crate) fn require_asset(connection: &Connection, asset: &str) -> Result<(), DbError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM content_assets WHERE id = ?1)",
        [asset],
        |row| row.get(0),
    )?;
    if exists { Ok(()) } else { Err(DbError::UnknownAsset) }
}

/// The durable ID of a normalized keyword, created on first use.
pub(crate) fn keyword_id(
    connection: &Connection,
    normalized: &str,
    display: &str,
) -> Result<String, DbError> {
    connection.execute(
        "INSERT INTO keywords(id, normalized, display) VALUES (?1, ?2, ?3) \
         ON CONFLICT(normalized) DO NOTHING",
        params![Uuid::new_v4().to_string(), normalized, display],
    )?;
    Ok(connection.query_row(
        "SELECT id FROM keywords WHERE normalized = ?1",
        [normalized],
        |row| row.get(0),
    )?)
}

pub(crate) fn set_tag_edit(
    connection: &Connection,
    asset: &str,
    keyword: &str,
    op: EditOp,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO asset_tag_edits(asset_id, keyword_id, op) VALUES (?1, ?2, ?3) \
         ON CONFLICT(asset_id, keyword_id) DO UPDATE SET op = excluded.op, \
         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![asset, keyword, op.as_str()],
    )?;
    Ok(())
}

fn current_analysis(
    connection: &Connection,
    asset: &str,
) -> Result<Option<(CurrentAnalysis, String, Vec<String>)>, DbError> {
    let row: Option<(String, String, String, String, String, String)> = connection
        .query_row(
            "SELECT id, model_identity, prompt_version, completed_at, description, \
             categories_json FROM analyses WHERE asset_id = ?1 \
             ORDER BY completed_at DESC, rowid DESC LIMIT 1",
            [asset],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, model_identity, prompt_version, completed_at, description, categories)) = row
    else {
        return Ok(None);
    };
    let categories: Vec<String> = serde_json::from_str(&categories)
        .map_err(|_| DbError::InvalidStoredValue("analyses.categories_json"))?;
    Ok(Some((
        CurrentAnalysis {
            id,
            model_identity,
            prompt_version,
            completed_at,
        },
        description,
        categories,
    )))
}

/// Every stored layer of one asset, plus its current analysis.
pub(crate) fn load_layers(
    connection: &Connection,
    asset: &str,
) -> Result<(AnnotationLayers, Option<CurrentAnalysis>), DbError> {
    let mut layers = AnnotationLayers::default();
    let mut lightroom = connection.prepare(
        "SELECT k.normalized, lk.display FROM location_keywords lk \
         JOIN file_locations l ON l.id = lk.location_id \
         JOIN keywords k ON k.id = lk.keyword_id \
         WHERE l.asset_id = ?1 AND l.availability != 'missing' \
         ORDER BY k.normalized, lk.display",
    )?;
    for row in lightroom.query_map([asset], |row| {
        Ok(LightroomKeyword {
            normalized: row.get(0)?,
            display: row.get(1)?,
        })
    })? {
        let keyword = row?;
        if layers
            .lightroom
            .last()
            .is_none_or(|last| last.normalized != keyword.normalized)
        {
            layers.lightroom.push(keyword);
        }
    }
    let analysis = match current_analysis(connection, asset)? {
        Some((current, description, categories)) => {
            layers.ai_description = Some(description);
            layers.ai_categories = categories;
            let mut tags = connection.prepare(
                "SELECT k.normalized FROM analysis_tags t JOIN keywords k ON k.id = t.keyword_id \
                 WHERE t.analysis_id = ?1 ORDER BY t.position",
            )?;
            layers.ai_tags = tags
                .query_map([&current.id], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Some(current)
        }
        None => None,
    };
    layers.description_override = connection
        .query_row(
            "SELECT description FROM asset_description_overrides WHERE asset_id = ?1",
            [asset],
            |row| row.get(0),
        )
        .optional()?;
    let mut tag_edits = connection.prepare(
        "SELECT k.normalized, e.op FROM asset_tag_edits e \
         JOIN keywords k ON k.id = e.keyword_id WHERE e.asset_id = ?1",
    )?;
    for row in tag_edits.query_map([asset], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (keyword, op) = row?;
        let op = EditOp::from_stored(&op).ok_or(DbError::InvalidStoredValue("asset_tag_edits.op"))?;
        layers.tag_edits.insert(keyword, op);
    }
    let mut category_edits =
        connection.prepare("SELECT category, op FROM asset_category_edits WHERE asset_id = ?1")?;
    for row in category_edits.query_map([asset], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (category, op) = row?;
        let op = EditOp::from_stored(&op)
            .ok_or(DbError::InvalidStoredValue("asset_category_edits.op"))?;
        layers.category_edits.insert(category, op);
    }
    Ok((layers, analysis))
}

pub(crate) fn load_vocabulary(connection: &Connection) -> Result<Vocabulary, DbError> {
    let mut statement = connection.prepare(
        "SELECT r.kind, s.normalized, t.normalized FROM vocabulary_rules r \
         JOIN keywords s ON s.id = r.source_keyword_id \
         LEFT JOIN keywords t ON t.id = r.target_keyword_id ORDER BY r.rowid",
    )?;
    let rules = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .map(|row| {
            let (kind, source, target) = row?;
            Ok(VocabularyRule {
                kind: RuleKind::from_stored(&kind)
                    .ok_or(DbError::InvalidStoredValue("vocabulary_rules.kind"))?,
                source,
                target,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;
    Vocabulary::new(rules).map_err(|_| DbError::InvalidStoredValue("vocabulary_rules"))
}

/// Retained file names and folders, one per line, for search.
fn location_text(connection: &Connection, asset: &str) -> Result<(String, String), DbError> {
    let mut statement = connection.prepare(
        "SELECT relative_display_path FROM file_locations \
         WHERE asset_id = ?1 AND availability != 'missing' ORDER BY relative_display_path",
    )?;
    let paths = statement
        .query_map([asset], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut names = Vec::with_capacity(paths.len());
    let mut folders = Vec::with_capacity(paths.len());
    for path in &paths {
        match path.rfind(['/', '\\']) {
            Some(split) => {
                folders.push(&path[..split]);
                names.push(&path[split + 1..]);
            }
            None => names.push(path.as_str()),
        }
    }
    Ok((names.join("\n"), folders.join("\n")))
}

/// Rebuild the derived keyword, category, and search rows of one asset.
pub(crate) fn write_projection(
    connection: &Connection,
    asset: &str,
    vocabulary: &Vocabulary,
) -> Result<Projection, DbError> {
    let (layers, _) = load_layers(connection, asset)?;
    let projection = project(&layers, vocabulary);
    connection.execute("DELETE FROM asset_keywords WHERE asset_id = ?1", [asset])?;
    for tag in &projection.tags {
        let keyword = keyword_id(connection, &tag.normalized, &tag.display)?;
        for origin in &tag.origins {
            connection.execute(
                "INSERT INTO asset_keywords(asset_id, keyword_id, origin, display) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![asset, keyword, origin.as_str(), tag.display],
            )?;
        }
    }
    connection.execute("DELETE FROM asset_categories WHERE asset_id = ?1", [asset])?;
    for category in &projection.categories {
        connection.execute(
            "INSERT INTO asset_categories(asset_id, category) VALUES (?1, ?2)",
            params![asset, category],
        )?;
    }
    let (filename, folder) = location_text(connection, asset)?;
    let tags = projection
        .tags
        .iter()
        .map(|tag| tag.display.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    write_search_document(
        connection,
        asset,
        &SearchDocument {
            description: projection.description.as_deref().unwrap_or(""),
            tags: &tags,
            categories: &projection.categories.join(" "),
            filename: &filename,
            folder: &folder,
        },
    )?;
    Ok(projection)
}

/// Rebuild one asset's projection with the current vocabulary.
pub(crate) fn refresh(connection: &Connection, asset: &str) -> Result<Projection, DbError> {
    let vocabulary = load_vocabulary(connection)?;
    write_projection(connection, asset, &vocabulary)
}
```

- [ ] **Step 7: Project on registration**

In `Database::register_hashed_location` in `lib.rs`, replace the block from `previews::enqueue_if_missing(&transaction, &stored_asset_id)?;` down to `transaction.commit()?;` with:

```rust
        previews::enqueue_if_missing(&transaction, &stored_asset_id)?;
        let previous = previous_asset_id.filter(|id| id != &stored_asset_id);
        if let Some(previous_id) = &previous {
            reconcile::orphan_if_unretained(&transaction, previous_id)?;
        }
        // File names are searchable at once; the old asset loses this path.
        let vocabulary = annotations::load_vocabulary(&transaction)?;
        annotations::write_projection(&transaction, &stored_asset_id, &vocabulary)?;
        if let Some(previous_id) = &previous {
            annotations::write_projection(&transaction, previous_id, &vocabulary)?;
        }
        transaction.commit()?;
```

- [ ] **Step 8: Run the tests to verify they pass**

Run: `cargo test -p mochi-db`
Expected: PASS, including the 5 new tests and the updated migration test. If `search.rs::fts_tracks_insert_update_delete_and_keyset_pages` fails, check whether its `register` call now rewrites the manually upserted document. Its final assertions (`search_document_id(first).is_some()`, and no result for `desert`) must still hold, because the relinked asset's document is rewritten with no retained location.

- [ ] **Step 9: Lint and commit**

Run: `cargo clippy -p mochi-db --all-targets -- -D warnings`

```bash
git add mochi-db/migrations/0008_annotations.sql mochi-db/src/annotations.rs mochi-db/src/lib.rs mochi-db/src/search.rs
git commit -m "feat(db): store analyses and project keywords, categories, and search

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 5: Per-image edits in `mochi-db`

**Files:**
- Modify: `mochi-db/src/annotations.rs`
- Modify: `mochi-db/src/lib.rs` (`pub use annotations::{NewAnalysis, TagEdits};`)

**Interfaces:**
- Consumes: Task 4 helpers, plus `category_edits_for`, `check_description`, and `normalize_tags` from core.
- Produces:
  - `#[derive(Default)] pub struct TagEdits { pub add: Vec<String>, pub remove: Vec<String>, pub restore: Vec<String> }`
  - `Database::set_description_override(&mut self, Uuid, &str) -> Result<(), DbError>`
  - `Database::revert_description(&mut self, Uuid) -> Result<(), DbError>`
  - `Database::edit_asset_tags(&mut self, Uuid, &TagEdits) -> Result<(), DbError>`
  - `Database::edit_asset_categories(&mut self, Uuid, &[String]) -> Result<(), DbError>`

- [ ] **Step 1: Write the failing tests**

Append these to `mod tests` in `mochi-db/src/annotations.rs`:

```rust
    use crate::test_support::strings;
    use crate::TagEdits;

    fn categories(db: &Database, asset: uuid::Uuid) -> Vec<String> {
        let mut statement = db
            .connection
            .prepare("SELECT category FROM asset_categories WHERE asset_id = ?1 ORDER BY category")
            .unwrap();
        statement
            .query_map([asset.to_string()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn edits(add: &[&str], remove: &[&str], restore: &[&str]) -> TagEdits {
        TagEdits { add: strings(add), remove: strings(remove), restore: strings(restore) }
    }

    #[test]
    fn user_edits_survive_reanalysis_with_the_same_and_a_new_model() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        db.edit_asset_tags(asset, &edits(&["Rex"], &["grass"], &[])).unwrap();
        db.set_description_override(asset, " My dog Rex. ").unwrap();
        db.edit_asset_categories(asset, &strings(&["animals", "people"])).unwrap();
        for model in ["bonsai-27b-q1", "custom-gguf"] {
            analyze_with(&mut db, asset, model, &["dog", "grass", "ball"], &["animals"]);
            assert_eq!(keywords(&db, asset), ["ball:loupe_ai", "dog:loupe_ai", "rex:loupe_user"]);
            assert_eq!(categories(&db, asset), ["animals", "people"]);
            assert_eq!(db.search_assets("Rex", None, 10).unwrap().len(), 1);
            assert!(db.search_assets("grass", None, 10).unwrap().is_empty());
        }
    }

    #[test]
    fn restore_and_revert_return_to_the_ai_layer() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        db.edit_asset_tags(asset, &edits(&[], &["grass"], &[])).unwrap();
        db.set_description_override(asset, "Edited.").unwrap();
        db.edit_asset_tags(asset, &edits(&[], &[], &["grass"])).unwrap();
        db.revert_description(asset).unwrap();
        assert_eq!(keywords(&db, asset).len(), 2);
        assert_eq!(db.search_assets("grass", None, 10).unwrap().len(), 1);
        assert!(db.search_assets("Edited", None, 10).unwrap().is_empty());
    }

    #[test]
    fn duplicate_copies_share_edits() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.cr3", 1, 0);
        let copy = register(&mut db, source, "backup/a.cr3", 1, 0);
        assert_eq!(first, copy);
        db.edit_asset_tags(first, &edits(&["rex"], &[], &[])).unwrap();
        assert_eq!(keywords(&db, copy), ["rex:loupe_user"]);
        let document: String = db
            .connection
            .query_row(
                "SELECT folder FROM search_documents WHERE asset_id = ?1",
                [first.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(document, "backup");
    }

    #[test]
    fn invalid_edits_change_nothing() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog"], &["animals"]);
        assert!(matches!(
            db.edit_asset_categories(asset, &[]),
            Err(DbError::Annotation(_))
        ));
        assert!(matches!(
            db.edit_asset_tags(asset, &edits(&["  "], &[], &[])),
            Err(DbError::Annotation(_))
        ));
        assert!(matches!(
            db.set_description_override(uuid::Uuid::new_v4(), "x"),
            Err(DbError::UnknownAsset)
        ));
        assert_eq!(categories(&db, asset), ["animals"]);
    }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p mochi-db annotations`
Expected: FAIL to compile with `no method named edit_asset_tags` and `cannot find struct TagEdits`.

- [ ] **Step 3: Implement the edits**

Add `category_edits_for` and `check_description` to the `mochi_core::annotations` import. Then add:

```rust
/// One per-image tag change. `restore` deletes the edit row, returning the
/// tag to what the other layers say.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TagEdits {
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub restore: Vec<String>,
}

impl Database {
    pub fn set_description_override(
        &mut self,
        asset_id: Uuid,
        description: &str,
    ) -> Result<(), DbError> {
        let description = check_description(description)?;
        self.edit(asset_id, move |connection, asset| {
            connection.execute(
                "INSERT INTO asset_description_overrides(asset_id, description) VALUES (?1, ?2) \
                 ON CONFLICT(asset_id) DO UPDATE SET description = excluded.description, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                params![asset, description],
            )?;
            Ok(())
        })
    }

    pub fn revert_description(&mut self, asset_id: Uuid) -> Result<(), DbError> {
        self.edit(asset_id, |connection, asset| {
            connection.execute(
                "DELETE FROM asset_description_overrides WHERE asset_id = ?1",
                [asset],
            )?;
            Ok(())
        })
    }

    pub fn edit_asset_tags(&mut self, asset_id: Uuid, edits: &TagEdits) -> Result<(), DbError> {
        let add = normalize_tags(&edits.add)?;
        let remove = normalize_tags(&edits.remove)?;
        let restore = normalize_tags(&edits.restore)?;
        self.edit(asset_id, move |connection, asset| {
            for tag in &restore {
                connection.execute(
                    "DELETE FROM asset_tag_edits WHERE asset_id = ?1 AND keyword_id = \
                     (SELECT id FROM keywords WHERE normalized = ?2)",
                    params![asset, tag],
                )?;
            }
            for (tags, op) in [(&add, EditOp::Add), (&remove, EditOp::Remove)] {
                for tag in tags {
                    let keyword = keyword_id(connection, tag, tag)?;
                    set_tag_edit(connection, asset, &keyword, op)?;
                }
            }
            Ok(())
        })
    }

    /// Set the image's categories; they are stored as edits relative to the
    /// current analysis so re-analysis keeps the user's choice.
    pub fn edit_asset_categories(
        &mut self,
        asset_id: Uuid,
        categories: &[String],
    ) -> Result<(), DbError> {
        let desired = categories.to_vec();
        self.edit(asset_id, move |connection, asset| {
            let (layers, _) = load_layers(connection, asset)?;
            let edits = category_edits_for(&layers.ai_categories, &desired)?;
            connection.execute("DELETE FROM asset_category_edits WHERE asset_id = ?1", [asset])?;
            for (category, op) in &edits {
                connection.execute(
                    "INSERT INTO asset_category_edits(asset_id, category, op) VALUES (?1, ?2, ?3)",
                    params![asset, category, op.as_str()],
                )?;
            }
            Ok(())
        })
    }

    /// Apply `change` and rebuild the projection in one transaction.
    fn edit(
        &mut self,
        asset_id: Uuid,
        change: impl FnOnce(&Connection, &str) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let asset = asset_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_asset(&transaction, &asset)?;
        change(&transaction, &asset)?;
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(())
    }
}
```

Update `lib.rs` to `pub use annotations::{NewAnalysis, TagEdits};`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-db annotations`
Expected: PASS (9 tests).

- [ ] **Step 5: Commit**

```bash
git add mochi-db/src/annotations.rs mochi-db/src/lib.rs
git commit -m "feat(db): add per-image description, tag, and category edits

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 6: Vocabulary rules and the projection queue in `mochi-db`

**Files:**
- Create: `mochi-db/src/projection_queue.rs`
- Modify: `mochi-db/src/lib.rs` (`mod projection_queue; pub use projection_queue::{ProjectionJob, projection_job_from_payload};`)

**Interfaces:**
- Consumes: `load_vocabulary`, `keyword_id`, and `write_projection` (Task 4); `Vocabulary::feeding` (Task 2).
- Produces:
  - `#[serde(tag = "type", rename_all = "snake_case")] pub enum ProjectionJob { DrainDirty, ApplyBulkEdit { batch_id: String } }`
  - `pub fn projection_job_from_payload(&str) -> Result<ProjectionJob, DbError>`
  - `Database::create_vocabulary_rule(&mut self, RuleKind, &str, Option<&str>) -> Result<Uuid, DbError>`
  - `Database::delete_vocabulary_rule(&mut self, Uuid) -> Result<bool, DbError>`
  - `Database::drain_projection_dirty(&mut self, usize) -> Result<usize, DbError>`
  - `Database::resume_projection(&mut self) -> Result<(), DbError>`
  - Crate-internal: `affected_assets(&Connection, &BTreeSet<String>) -> Result<BTreeSet<String>, DbError>` and `enqueue_job_row(&Connection, idempotency_key: &str, &ProjectionJob) -> Result<(), DbError>`.

- [ ] **Step 1: Write the failing tests**

Create `mochi-db/src/projection_queue.rs`:

```rust
//! Vocabulary rule changes and the `search_projection` job that rebuilds
//! the projections they affect (plan §6.5).

#[cfg(test)]
mod tests {
    use mochi_core::JobKind;
    use mochi_core::annotations::RuleKind;

    use crate::test_support::{analyze, key, register};
    use crate::{Database, DbError, ProjectionJob, projection_job_from_payload};

    fn queued_drains(db: &Database) -> i64 {
        db.connection
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind = 'search_projection' AND state = 'queued'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn drain(db: &mut Database) {
        while db.drain_projection_dirty(2).unwrap() > 0 {}
    }

    #[test]
    fn a_rename_updates_search_after_the_drain_and_deleting_it_restores() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let assets: Vec<_> = (1..=3)
            .map(|digest| register(&mut db, source, &format!("{digest}.cr3"), digest, 0))
            .collect();
        // The test description is "A dog on grass.", so use words it lacks.
        for asset in &assets {
            analyze(&mut db, *asset, &["kitten"], &["animals"]);
        }
        let rule = db.create_vocabulary_rule(RuleKind::Map, "Kitten", Some("Cat")).unwrap();
        assert_eq!(queued_drains(&db), 1);
        assert_eq!(db.search_assets("cat", None, 10).unwrap().len(), 0, "not drained yet");
        drain(&mut db);
        assert_eq!(db.search_assets("cat", None, 10).unwrap().len(), 3);
        assert!(db.search_assets("kitten", None, 10).unwrap().is_empty());

        assert!(db.delete_vocabulary_rule(rule).unwrap());
        drain(&mut db);
        assert_eq!(db.search_assets("kitten", None, 10).unwrap().len(), 3);
        assert!(!db.delete_vocabulary_rule(rule).unwrap());
    }

    #[test]
    fn invalid_rules_are_rejected_before_anything_is_stored() {
        let mut db = Database::open_in_memory_for_tests();
        db.create_vocabulary_rule(RuleKind::Map, "a", Some("b")).unwrap();
        assert!(matches!(
            db.create_vocabulary_rule(RuleKind::Map, "b", Some("a")),
            Err(DbError::Annotation(_))
        ));
        assert!(matches!(
            db.create_vocabulary_rule(RuleKind::Block, " ", None),
            Err(DbError::Annotation(_))
        ));
        let rules: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM vocabulary_rules", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rules, 1);
    }

    #[test]
    fn a_new_drain_is_queued_while_another_runs_so_no_mark_is_lost() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["sky"], &["nature"]);
        db.create_vocabulary_rule(RuleKind::Block, "sky", None).unwrap();
        let claim = db.claim_job_of_kind(JobKind::SearchProjection, 0, 60).unwrap().unwrap();
        assert_eq!(projection_job_from_payload(&claim.payload_json).unwrap(), ProjectionJob::DrainDirty);
        db.create_vocabulary_rule(RuleKind::Block, "cloud", None).unwrap();
        assert_eq!(queued_drains(&db), 1, "running drain plus one queued");
        db.create_vocabulary_rule(RuleKind::Block, "rain", None).unwrap();
        assert_eq!(queued_drains(&db), 1, "never more than one queued");
    }

    #[test]
    fn resume_queues_a_drain_only_when_work_is_left() {
        let mut db = Database::open_in_memory_for_tests();
        db.resume_projection().unwrap();
        assert_eq!(queued_drains(&db), 0);
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        db.connection
            .execute("INSERT INTO projection_dirty(asset_id) VALUES (?1)", [asset.to_string()])
            .unwrap();
        db.resume_projection().unwrap();
        assert_eq!(queued_drains(&db), 1);
    }
}
```

Add `mod projection_queue;` and `pub use projection_queue::{ProjectionJob, projection_job_from_payload};` to `lib.rs`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p mochi-db projection_queue`
Expected: FAIL to compile with `cannot find type ProjectionJob`.

- [ ] **Step 3: Implement rules and the queue**

Insert this above `#[cfg(test)]` in `projection_queue.rs`:

```rust
use std::collections::BTreeSet;

use mochi_core::JobKind;
use mochi_core::annotations::{RuleKind, VocabularyRule, normalize_tag};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::annotations::{keyword_id, load_vocabulary, write_projection};
use crate::{Database, DbError};

/// Payload of `search_projection` jobs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectionJob {
    /// Rebuild every asset in `projection_dirty`.
    DrainDirty,
    /// Apply the pending bulk edit in chunks.
    ApplyBulkEdit { batch_id: String },
}

pub fn projection_job_from_payload(payload: &str) -> Result<ProjectionJob, DbError> {
    Ok(serde_json::from_str(payload)?)
}

/// Retained assets that reference any of `keywords` in a stored layer.
pub(crate) fn affected_assets(
    connection: &Connection,
    keywords: &BTreeSet<String>,
) -> Result<BTreeSet<String>, DbError> {
    let mut statement = connection.prepare(
        "SELECT u.asset_id FROM ( \
           SELECT l.asset_id FROM location_keywords lk \
           JOIN file_locations l ON l.id = lk.location_id \
           JOIN keywords k ON k.id = lk.keyword_id WHERE k.normalized = ?1 \
           UNION SELECT a.asset_id FROM analysis_tags t \
           JOIN analyses a ON a.id = t.analysis_id \
           JOIN keywords k ON k.id = t.keyword_id WHERE k.normalized = ?1 \
           UNION SELECT e.asset_id FROM asset_tag_edits e \
           JOIN keywords k ON k.id = e.keyword_id WHERE k.normalized = ?1 \
         ) u WHERE EXISTS (SELECT 1 FROM file_locations r \
           WHERE r.asset_id = u.asset_id AND r.availability != 'missing')",
    )?;
    let mut assets = BTreeSet::new();
    for keyword in keywords {
        for row in statement.query_map([keyword], |row| row.get::<_, String>(0))? {
            assets.insert(row?);
        }
    }
    Ok(assets)
}

fn mark_dirty(connection: &Connection, assets: &BTreeSet<String>) -> Result<(), DbError> {
    let mut statement =
        connection.prepare("INSERT OR IGNORE INTO projection_dirty(asset_id) VALUES (?1)")?;
    for asset in assets {
        statement.execute([asset])?;
    }
    Ok(())
}

/// Insert a `search_projection` job row inside the caller's transaction.
pub(crate) fn enqueue_job_row(
    connection: &Connection,
    idempotency_key: &str,
    job: &ProjectionJob,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
         VALUES (?1, ?2, ?3, ?4, 0) ON CONFLICT(idempotency_key) DO NOTHING",
        params![
            Uuid::new_v4().to_string(),
            JobKind::SearchProjection.as_str(),
            idempotency_key,
            serde_json::to_string(job)?
        ],
    )?;
    Ok(())
}

/// Keep at most one queued drain. A drain that is already running may have
/// finished its last pass, so a new one is queued next to it.
fn enqueue_drain(connection: &Connection) -> Result<(), DbError> {
    let payload = serde_json::to_string(&ProjectionJob::DrainDirty)?;
    let queued: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE kind = ?1 AND payload_json = ?2 \
         AND state = 'queued')",
        params![JobKind::SearchProjection.as_str(), payload],
        |row| row.get(0),
    )?;
    if queued {
        return Ok(());
    }
    let key = format!("{}:drain:{}", JobKind::SearchProjection.as_str(), Uuid::new_v4());
    enqueue_job_row(connection, &key, &ProjectionJob::DrainDirty)
}

impl Database {
    /// Store a validated rule and mark the images it changes for rebuilding.
    pub fn create_vocabulary_rule(
        &mut self,
        kind: RuleKind,
        source: &str,
        target: Option<&str>,
    ) -> Result<Uuid, DbError> {
        let source = normalize_tag(source)?;
        let target = target.map(normalize_tag).transpose()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut vocabulary = load_vocabulary(&transaction)?;
        vocabulary.insert(VocabularyRule {
            kind,
            source: source.clone(),
            target: target.clone(),
        })?;
        let source_id = keyword_id(&transaction, &source, &source)?;
        let target_id = target
            .as_deref()
            .map(|target| keyword_id(&transaction, target, target))
            .transpose()?;
        let id = Uuid::new_v4();
        transaction.execute(
            "INSERT INTO vocabulary_rules(id, kind, source_keyword_id, target_keyword_id) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id.to_string(), kind.as_str(), source_id, target_id],
        )?;
        mark_dirty(&transaction, &affected_assets(&transaction, &vocabulary.feeding(&source))?)?;
        enqueue_drain(&transaction)?;
        transaction.commit()?;
        Ok(id)
    }

    /// Delete a rule; returns false when it no longer exists.
    pub fn delete_vocabulary_rule(&mut self, id: Uuid) -> Result<bool, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source: Option<String> = transaction
            .query_row(
                "SELECT s.normalized FROM vocabulary_rules r \
                 JOIN keywords s ON s.id = r.source_keyword_id WHERE r.id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(source) = source else {
            return Ok(false);
        };
        // Computed before deletion, while the chain through `source` exists.
        let vocabulary = load_vocabulary(&transaction)?;
        let affected = affected_assets(&transaction, &vocabulary.feeding(&source))?;
        transaction.execute("DELETE FROM vocabulary_rules WHERE id = ?1", [id.to_string()])?;
        mark_dirty(&transaction, &affected)?;
        enqueue_drain(&transaction)?;
        transaction.commit()?;
        Ok(true)
    }

    /// Rebuild up to `limit` dirty assets; returns how many were rebuilt.
    pub fn drain_projection_dirty(&mut self, limit: usize) -> Result<usize, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let assets: Vec<String> = {
            let mut statement = transaction
                .prepare("SELECT asset_id FROM projection_dirty ORDER BY asset_id LIMIT ?1")?;
            statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let vocabulary = load_vocabulary(&transaction)?;
        for asset in &assets {
            write_projection(&transaction, asset, &vocabulary)?;
            transaction.execute("DELETE FROM projection_dirty WHERE asset_id = ?1", [asset])?;
        }
        transaction.commit()?;
        Ok(assets.len())
    }

    /// Queue a drain at startup when a crash left dirty assets behind.
    pub fn resume_projection(&mut self) -> Result<(), DbError> {
        let pending: bool = self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM projection_dirty)",
            [],
            |row| row.get(0),
        )?;
        if pending {
            enqueue_drain(&self.connection)?;
        }
        Ok(())
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-db projection_queue`
Expected: PASS (4 tests).

- [ ] **Step 5: Commit**

```bash
git add mochi-db/src/projection_queue.rs mochi-db/src/lib.rs
git commit -m "feat(db): add vocabulary rules and a resumable projection queue

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 7: Bulk edits with exact undo in `mochi-db`

**Files:**
- Create: `mochi-db/src/bulk_edit.rs`
- Modify: `mochi-db/src/lib.rs` (`mod bulk_edit; pub use bulk_edit::{BULK_INLINE_LIMIT, BulkEditState, BulkEditSummary, MAX_BULK_SELECTION};`)

**Interfaces:**
- Consumes: `keyword_id`, `set_tag_edit`, `load_layers`, `load_vocabulary`, and `write_projection` (Task 4); `enqueue_job_row` and `ProjectionJob` (Task 6); `BulkOperation`, `categories_fit`, and `EditOp` (core).
- Produces:
  - `pub const BULK_INLINE_LIMIT: usize = 500;` and `pub const MAX_BULK_SELECTION: usize = 10_000;`
  - `pub enum BulkEditState { Pending, Applied, Undone }`
  - `pub struct BulkEditSummary { pub batch_id: Uuid, pub operation: BulkOperation, pub assets: u64, pub applied: u64, pub skipped: u64, pub state: BulkEditState }`
  - `Database::start_bulk_edit(&mut self, &[Uuid], BulkOperation) -> Result<BulkEditSummary, DbError>`
  - `Database::apply_bulk_edit_chunk(&mut self, Uuid, usize) -> Result<usize, DbError>`, which returns the number of assets still to apply
  - `Database::undo_bulk_edit(&mut self) -> Result<u64, DbError>`
  - Crate-internal: `bulk_summary(&Connection) -> Result<Option<BulkEditSummary>, DbError>` (used by Task 8)

- [ ] **Step 1: Write the failing tests**

Create `mochi-db/src/bulk_edit.rs`:

```rust
//! Bulk edits over a selection, with one level of exact undo (plan §6.5).

#[cfg(test)]
mod tests {
    use mochi_core::JobKind;
    use mochi_core::annotations::BulkOperation;

    use crate::test_support::{analyze, key, register, strings};
    use crate::{BulkEditState, Database, DbError, ProjectionJob, TagEdits, projection_job_from_payload};

    fn edit_rows(db: &Database) -> Vec<(String, String, String)> {
        let mut statement = db
            .connection
            .prepare(
                "SELECT e.asset_id, k.normalized, e.op FROM asset_tag_edits e \
                 JOIN keywords k ON k.id = e.keyword_id ORDER BY 1, 2",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_small_bulk_edit_applies_at_once_and_undo_restores_exact_rows() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.cr3", 1, 0);
        let second = register(&mut db, source, "b.cr3", 2, 0);
        db.edit_asset_tags(first, &TagEdits { remove: strings(&["trip"]), ..TagEdits::default() })
            .unwrap();
        let before = edit_rows(&db);
        let summary = db
            .start_bulk_edit(&[first, second], BulkOperation::AddTags(strings(&["Trip", "iceland"])))
            .unwrap();
        assert_eq!((summary.assets, summary.applied, summary.state), (2, 2, BulkEditState::Applied));
        assert_eq!(db.search_assets("iceland", None, 10).unwrap().len(), 2);
        assert_eq!(db.undo_bulk_edit().unwrap(), 2);
        assert_eq!(edit_rows(&db), before);
        assert!(db.search_assets("iceland", None, 10).unwrap().is_empty());
        assert!(matches!(db.undo_bulk_edit(), Err(DbError::NothingToUndo)));
    }

    #[test]
    fn category_changes_skip_images_that_would_break_the_limit() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let one = register(&mut db, source, "a.cr3", 1, 0);
        let full = register(&mut db, source, "b.cr3", 2, 0);
        analyze(&mut db, one, &["dog"], &["animals"]);
        analyze(&mut db, full, &["dog"], &["animals", "nature", "landscape"]);
        let summary = db
            .start_bulk_edit(&[one, full], BulkOperation::AddCategories(strings(&["travel"])))
            .unwrap();
        assert_eq!(summary.skipped, 1);
        assert_eq!(db.search_assets("travel", None, 10).unwrap().len(), 1);
        let removal = db
            .start_bulk_edit(&[one], BulkOperation::RemoveCategories(strings(&["animals", "travel"])))
            .unwrap();
        assert_eq!(removal.skipped, 1, "an image keeps at least one category");
    }

    #[test]
    fn a_large_bulk_edit_runs_as_a_chunked_job_and_blocks_undo_until_done() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let mut assets = Vec::new();
        for index in 0..501u32 {
            let digest = index.to_le_bytes();
            let hash = mochi_core::ContentHash::blake3(
                std::array::from_fn(|byte| digest[byte % 4]),
                12,
            );
            assets.push(crate::test_support::register_with(
                &mut db,
                source,
                &format!("{index}.cr3"),
                hash,
                &crate::test_support::fingerprint(None, 12, crate::test_support::time(1)),
                0,
            ));
        }
        let summary = db
            .start_bulk_edit(&assets, BulkOperation::AddTags(strings(&["archive"])))
            .unwrap();
        assert_eq!((summary.applied, summary.state), (0, BulkEditState::Pending));
        assert!(matches!(db.undo_bulk_edit(), Err(DbError::BulkEditPending)));
        assert!(matches!(
            db.start_bulk_edit(&assets[..1], BulkOperation::ClearDescriptions),
            Err(DbError::BulkEditPending)
        ));
        let claim = db.claim_job_of_kind(JobKind::SearchProjection, 0, 60).unwrap().unwrap();
        let ProjectionJob::ApplyBulkEdit { batch_id } =
            projection_job_from_payload(&claim.payload_json).unwrap()
        else {
            panic!("expected a bulk edit job");
        };
        let batch = uuid::Uuid::parse_str(&batch_id).unwrap();
        assert_eq!(db.apply_bulk_edit_chunk(batch, 500).unwrap(), 1);
        assert_eq!(db.apply_bulk_edit_chunk(batch, 500).unwrap(), 0);
        assert_eq!(db.search_assets("archive", None, 1000).unwrap().len(), 501);
        assert_eq!(db.undo_bulk_edit().unwrap(), 501);
    }

    #[test]
    fn oversized_selections_are_refused() {
        let mut db = Database::open_in_memory_for_tests();
        let ids = vec![uuid::Uuid::new_v4(); 10_001];
        assert!(matches!(
            db.start_bulk_edit(&ids, BulkOperation::ClearDescriptions),
            Err(DbError::ScopeTooLarge)
        ));
    }
}
```

Add the `mod` and `pub use` lines to `lib.rs`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p mochi-db bulk_edit`
Expected: FAIL to compile with `no method named start_bulk_edit`.

- [ ] **Step 3: Implement bulk edits**

Insert this above `#[cfg(test)]` in `bulk_edit.rs`:

```rust
use mochi_core::annotations::{BulkOperation, EditOp, categories_fit};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::annotations::{keyword_id, load_layers, load_vocabulary, set_tag_edit, write_projection};
use crate::projection_queue::{ProjectionJob, enqueue_job_row};
use crate::{Database, DbError};

/// Up to this many images are edited in the request's own transaction.
pub const BULK_INLINE_LIMIT: usize = 500;
pub const MAX_BULK_SELECTION: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BulkEditState {
    Pending,
    Applied,
    Undone,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BulkEditSummary {
    pub batch_id: Uuid,
    pub operation: BulkOperation,
    pub assets: u64,
    pub applied: u64,
    /// Images left unchanged because the edit would break the category limit.
    pub skipped: u64,
    pub state: BulkEditState,
}

impl Database {
    /// Record a bulk edit over existing assets. Small edits apply now;
    /// larger ones are applied by a `search_projection` job.
    pub fn start_bulk_edit(
        &mut self,
        asset_ids: &[Uuid],
        operation: BulkOperation,
    ) -> Result<BulkEditSummary, DbError> {
        if asset_ids.len() > MAX_BULK_SELECTION {
            return Err(DbError::ScopeTooLarge);
        }
        let operation = operation.normalized()?;
        let operation_json = serde_json::to_string(&operation)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM bulk_edit_batches WHERE state = 'pending')",
            [],
            |row| row.get(0),
        )?;
        if pending {
            return Err(DbError::BulkEditPending);
        }
        // One level of undo: the new bulk edit replaces the previous record.
        transaction.execute("DELETE FROM bulk_edit_batches", [])?;
        let batch = Uuid::new_v4().to_string();
        transaction.execute(
            "INSERT INTO bulk_edit_batches(id, operation_json, state) VALUES (?1, ?2, 'pending')",
            params![batch, operation_json],
        )?;
        {
            let mut insert = transaction.prepare(
                "INSERT OR IGNORE INTO bulk_edit_assets(batch_id, asset_id) \
                 SELECT ?1, id FROM content_assets WHERE id = ?2",
            )?;
            for id in asset_ids {
                insert.execute(params![batch, id.to_string()])?;
            }
        }
        let total: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM bulk_edit_assets WHERE batch_id = ?1",
            [&batch],
            |row| row.get(0),
        )?;
        if usize::try_from(total).unwrap_or(usize::MAX) <= BULK_INLINE_LIMIT {
            apply_chunk(&transaction, &batch, &operation, BULK_INLINE_LIMIT)?;
        } else {
            enqueue_job_row(
                &transaction,
                &format!("search_projection:bulk:{batch}"),
                &ProjectionJob::ApplyBulkEdit {
                    batch_id: batch.clone(),
                },
            )?;
        }
        let summary =
            bulk_summary(&transaction)?.ok_or(DbError::InvalidStoredValue("bulk_edit_batches"))?;
        transaction.commit()?;
        Ok(summary)
    }

    /// Apply up to `limit` more images; returns how many are left. A batch
    /// that was replaced or is no longer pending has nothing left.
    pub fn apply_bulk_edit_chunk(&mut self, batch_id: Uuid, limit: usize) -> Result<usize, DbError> {
        let batch = batch_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, String)> = transaction
            .query_row(
                "SELECT operation_json, state FROM bulk_edit_batches WHERE id = ?1",
                [&batch],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((operation_json, state)) = row else {
            return Ok(0);
        };
        if state != "pending" {
            return Ok(0);
        }
        let operation: BulkOperation = serde_json::from_str(&operation_json)?;
        let remaining = apply_chunk(&transaction, &batch, &operation, limit)?;
        transaction.commit()?;
        Ok(remaining)
    }

    /// Restore every edit row the last applied bulk edit changed; returns the
    /// number of images restored.
    pub fn undo_bulk_edit(&mut self) -> Result<u64, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, String)> = transaction
            .query_row("SELECT id, state FROM bulk_edit_batches LIMIT 1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let batch = match row {
            Some((_, state)) if state == "pending" => return Err(DbError::BulkEditPending),
            Some((id, state)) if state == "applied" => id,
            _ => return Err(DbError::NothingToUndo),
        };
        let prior: Vec<(String, String, String, Option<String>)> = {
            let mut statement = transaction.prepare(
                "SELECT asset_id, row_kind, row_key, prior_value FROM bulk_edit_prior_rows \
                 WHERE batch_id = ?1",
            )?;
            statement
                .query_map([&batch], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
                .collect::<Result<_, _>>()?
        };
        for (asset, kind, key, value) in &prior {
            restore_row(&transaction, asset, kind, key, value.as_deref())?;
        }
        let assets: Vec<String> = {
            let mut statement = transaction.prepare(
                "SELECT asset_id FROM bulk_edit_assets WHERE batch_id = ?1 AND applied = 1",
            )?;
            statement
                .query_map([&batch], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let vocabulary = load_vocabulary(&transaction)?;
        for asset in &assets {
            write_projection(&transaction, asset, &vocabulary)?;
        }
        transaction.execute(
            "UPDATE bulk_edit_batches SET state = 'undone' WHERE id = ?1",
            [&batch],
        )?;
        transaction.commit()?;
        Ok(u64::try_from(assets.len()).unwrap_or(u64::MAX))
    }
}

fn apply_chunk(
    connection: &Connection,
    batch: &str,
    operation: &BulkOperation,
    limit: usize,
) -> Result<usize, DbError> {
    let assets: Vec<String> = {
        let mut statement = connection.prepare(
            "SELECT asset_id FROM bulk_edit_assets WHERE batch_id = ?1 AND applied = 0 \
             ORDER BY asset_id LIMIT ?2",
        )?;
        statement
            .query_map(params![batch, i64::try_from(limit).unwrap_or(i64::MAX)], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    let vocabulary = load_vocabulary(connection)?;
    for asset in &assets {
        if !apply_to_asset(connection, batch, asset, operation)? {
            connection.execute(
                "UPDATE bulk_edit_batches SET skipped = skipped + 1 WHERE id = ?1",
                [batch],
            )?;
        }
        connection.execute(
            "UPDATE bulk_edit_assets SET applied = 1 WHERE batch_id = ?1 AND asset_id = ?2",
            params![batch, asset],
        )?;
        write_projection(connection, asset, &vocabulary)?;
    }
    let remaining: i64 = connection.query_row(
        "SELECT COUNT(*) FROM bulk_edit_assets WHERE batch_id = ?1 AND applied = 0",
        [batch],
        |row| row.get(0),
    )?;
    if remaining == 0 {
        connection.execute(
            "UPDATE bulk_edit_batches SET state = 'applied' WHERE id = ?1",
            [batch],
        )?;
    }
    Ok(usize::try_from(remaining).unwrap_or(0))
}

/// Keep the first prior value of each row this batch touches.
fn remember(
    connection: &Connection,
    batch: &str,
    asset: &str,
    kind: &str,
    key: &str,
    prior: Option<&str>,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT OR IGNORE INTO bulk_edit_prior_rows(batch_id, asset_id, row_kind, row_key, \
         prior_value) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![batch, asset, kind, key, prior],
    )?;
    Ok(())
}

/// Returns false when the image was left unchanged.
fn apply_to_asset(
    connection: &Connection,
    batch: &str,
    asset: &str,
    operation: &BulkOperation,
) -> Result<bool, DbError> {
    match operation {
        BulkOperation::AddTags(tags) | BulkOperation::RemoveTags(tags) => {
            let op = if matches!(operation, BulkOperation::AddTags(_)) {
                EditOp::Add
            } else {
                EditOp::Remove
            };
            for tag in tags {
                let keyword = keyword_id(connection, tag, tag)?;
                let prior: Option<String> = connection
                    .query_row(
                        "SELECT op FROM asset_tag_edits WHERE asset_id = ?1 AND keyword_id = ?2",
                        params![asset, keyword],
                        |row| row.get(0),
                    )
                    .optional()?;
                remember(connection, batch, asset, "tag", &keyword, prior.as_deref())?;
                set_tag_edit(connection, asset, &keyword, op)?;
            }
            Ok(true)
        }
        BulkOperation::AddCategories(categories) | BulkOperation::RemoveCategories(categories) => {
            let op = if matches!(operation, BulkOperation::AddCategories(_)) {
                EditOp::Add
            } else {
                EditOp::Remove
            };
            let (layers, _) = load_layers(connection, asset)?;
            let mut edits = layers.category_edits.clone();
            for category in categories {
                edits.insert(category.clone(), op);
            }
            if !categories_fit(&layers.ai_categories, &edits) {
                return Ok(false);
            }
            for category in categories {
                let prior: Option<String> = connection
                    .query_row(
                        "SELECT op FROM asset_category_edits WHERE asset_id = ?1 AND category = ?2",
                        params![asset, category],
                        |row| row.get(0),
                    )
                    .optional()?;
                remember(connection, batch, asset, "category", category, prior.as_deref())?;
                connection.execute(
                    "INSERT INTO asset_category_edits(asset_id, category, op) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(asset_id, category) DO UPDATE SET op = excluded.op, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                    params![asset, category, op.as_str()],
                )?;
            }
            Ok(true)
        }
        BulkOperation::ClearDescriptions => {
            let prior: Option<String> = connection
                .query_row(
                    "SELECT description FROM asset_description_overrides WHERE asset_id = ?1",
                    [asset],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(prior) = prior {
                remember(connection, batch, asset, "description", "", Some(&prior))?;
                connection.execute(
                    "DELETE FROM asset_description_overrides WHERE asset_id = ?1",
                    [asset],
                )?;
            }
            Ok(true)
        }
    }
}

fn restore_row(
    connection: &Connection,
    asset: &str,
    kind: &str,
    key: &str,
    value: Option<&str>,
) -> Result<(), DbError> {
    match (kind, value) {
        ("tag", None) => connection.execute(
            "DELETE FROM asset_tag_edits WHERE asset_id = ?1 AND keyword_id = ?2",
            params![asset, key],
        )?,
        ("tag", Some(op)) => connection.execute(
            "INSERT INTO asset_tag_edits(asset_id, keyword_id, op) VALUES (?1, ?2, ?3) \
             ON CONFLICT(asset_id, keyword_id) DO UPDATE SET op = excluded.op",
            params![asset, key, op],
        )?,
        ("category", None) => connection.execute(
            "DELETE FROM asset_category_edits WHERE asset_id = ?1 AND category = ?2",
            params![asset, key],
        )?,
        ("category", Some(op)) => connection.execute(
            "INSERT INTO asset_category_edits(asset_id, category, op) VALUES (?1, ?2, ?3) \
             ON CONFLICT(asset_id, category) DO UPDATE SET op = excluded.op",
            params![asset, key, op],
        )?,
        ("description", Some(description)) => connection.execute(
            "INSERT INTO asset_description_overrides(asset_id, description) VALUES (?1, ?2) \
             ON CONFLICT(asset_id) DO UPDATE SET description = excluded.description",
            params![asset, description],
        )?,
        _ => return Err(DbError::InvalidStoredValue("bulk_edit_prior_rows")),
    };
    Ok(())
}

/// The single stored bulk edit, if any.
pub(crate) fn bulk_summary(connection: &Connection) -> Result<Option<BulkEditSummary>, DbError> {
    let row: Option<(String, String, String, i64, i64, i64)> = connection
        .query_row(
            "SELECT b.id, b.operation_json, b.state, b.skipped, \
             (SELECT COUNT(*) FROM bulk_edit_assets a WHERE a.batch_id = b.id), \
             (SELECT COUNT(*) FROM bulk_edit_assets a WHERE a.batch_id = b.id AND a.applied = 1) \
             FROM bulk_edit_batches b LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
        )
        .optional()?;
    let Some((id, operation, state, skipped, assets, applied)) = row else {
        return Ok(None);
    };
    let count = |value: i64| u64::try_from(value).map_err(|_| DbError::InvalidStoredValue("bulk_edit_assets"));
    Ok(Some(BulkEditSummary {
        batch_id: Uuid::parse_str(&id)?,
        operation: serde_json::from_str(&operation)?,
        assets: count(assets)?,
        applied: count(applied)?,
        skipped: count(skipped)?,
        state: match state.as_str() {
            "pending" => BulkEditState::Pending,
            "applied" => BulkEditState::Applied,
            "undone" => BulkEditState::Undone,
            _ => return Err(DbError::InvalidStoredValue("bulk_edit_batches.state")),
        },
    }))
}
```

In `test_support`, `register_with`, `fingerprint`, and `time` are already `pub`. The large-batch test builds 501 distinct digests from `index.to_le_bytes()`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-db bulk_edit`
Expected: PASS (4 tests).

- [ ] **Step 5: Commit**

```bash
git add mochi-db/src/bulk_edit.rs mochi-db/src/lib.rs
git commit -m "feat(db): add bulk tag, category, and description edits with undo

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 8: Read models in `mochi-db`

**Files:**
- Create: `mochi-db/src/annotation_views.rs`
- Modify: `mochi-db/src/views.rs` (`AssetDetail` gains `annotations`)
- Modify: `mochi-db/src/lib.rs` (`mod annotation_views; pub use annotation_views::{AnalysisInfo, Annotations, KeywordSummary, MAX_KEYWORD_PAGE, RuleSummary};`)

**Interfaces:**
- Consumes: `load_layers`, `load_vocabulary`, `affected_assets`, `bulk_summary`, and `project`.
- Produces:
  - `pub struct AnalysisInfo { pub model_identity: String, pub prompt_version: String, pub completed_at: String }`
  - `#[derive(Default)] pub struct Annotations { pub projection: Projection, pub ai_categories: Vec<String>, pub analysis: Option<AnalysisInfo> }`
  - `pub struct RuleSummary { pub id: Uuid, pub kind: RuleKind, pub source: String, pub target: Option<String> }`
  - `pub struct KeywordSummary { pub normalized: String, pub display: String, pub images: u64, pub origins: Vec<TagOrigin>, pub rules: Vec<RuleSummary> }`
  - `pub const MAX_KEYWORD_PAGE: u32 = 500;`
  - `AssetDetail.annotations: Annotations`
  - `PooledReader::keywords(&self, &str, u32) -> Result<Vec<KeywordSummary>, DbError>`
  - `PooledReader::rule_impact(&self, RuleKind, &str, Option<&str>) -> Result<u64, DbError>`
  - `PooledReader::latest_bulk_edit(&self) -> Result<Option<BulkEditSummary>, DbError>`

- [ ] **Step 1: Write the failing tests**

Create `mochi-db/src/annotation_views.rs`:

```rust
//! Read models for editing (plan §7.3): per-image annotations, the tag
//! vocabulary, and rule impact previews.

#[cfg(test)]
mod tests {
    use mochi_core::annotations::{BulkOperation, HiddenReason, RuleKind, TagOrigin};

    use crate::test_support::{analyze, key, register, strings};
    use crate::{Database, ReadPool, ReadPoolOptions, TagEdits};

    #[test]
    fn detail_keywords_impact_and_bulk_state_are_readable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.cr3", 1, 0);
        let second = register(&mut db, source, "b.cr3", 2, 0);
        analyze(&mut db, first, &["pup", "grass"], &["animals"]);
        analyze(&mut db, second, &["pup"], &["animals"]);
        db.edit_asset_tags(first, &TagEdits { remove: strings(&["grass"]), ..TagEdits::default() })
            .unwrap();
        db.create_vocabulary_rule(RuleKind::Map, "pup", Some("dog")).unwrap();
        while db.drain_projection_dirty(10).unwrap() > 0 {}
        db.start_bulk_edit(&[second], BulkOperation::AddTags(strings(&["park"]))).unwrap();

        let pool = ReadPool::open(&path, ReadPoolOptions::default()).unwrap();
        let reader = pool.get().unwrap();
        let detail = reader.asset_detail(first).unwrap().unwrap();
        let annotations = &detail.annotations;
        assert_eq!(annotations.projection.tags[0].normalized, "dog");
        assert_eq!(annotations.projection.hidden[0].reason, HiddenReason::Removed);
        assert_eq!(annotations.ai_categories, ["animals"]);
        assert_eq!(annotations.analysis.as_ref().unwrap().prompt_version, "loupe-photo-v3");

        let keywords = reader.keywords("", 50).unwrap();
        let names: Vec<_> = keywords.iter().map(|k| k.normalized.as_str()).collect();
        assert_eq!(names, ["dog", "park", "pup"], "grass has no visible image and no rule");
        assert_eq!(keywords[0].images, 2);
        assert_eq!(keywords[0].origins, [TagOrigin::Ai]);
        assert_eq!(keywords[2].images, 0);
        assert_eq!(keywords[2].rules[0].target.as_deref(), Some("dog"));
        assert_eq!(reader.keywords("PA", 50).unwrap().len(), 1);
        assert_eq!(reader.keywords("%", 50).unwrap().len(), 0, "LIKE wildcards are literal");

        assert_eq!(reader.rule_impact(RuleKind::Block, "dog", None).unwrap(), 2);
        assert!(reader.rule_impact(RuleKind::Map, "dog", Some("pup")).is_err());
        assert_eq!(reader.latest_bulk_edit().unwrap().unwrap().applied, 1);
    }
}
```

Add the `mod`/`pub use` lines to `lib.rs`.

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p mochi-db annotation_views`
Expected: FAIL to compile with `no field annotations on type AssetDetail`.

- [ ] **Step 3: Implement the read models**

Insert this above `#[cfg(test)]` in `annotation_views.rs`:

```rust
use mochi_core::annotations::{
    Projection, RuleKind, TagOrigin, VocabularyRule, normalize_tag, project,
};
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::annotations::{load_layers, load_vocabulary};
use crate::bulk_edit::{BulkEditSummary, bulk_summary};
use crate::projection_queue::affected_assets;
use crate::{DbError, PooledReader};

pub const MAX_KEYWORD_PAGE: u32 = 500;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnalysisInfo {
    pub model_identity: String,
    pub prompt_version: String,
    pub completed_at: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Annotations {
    pub projection: Projection,
    pub ai_categories: Vec<String>,
    pub analysis: Option<AnalysisInfo>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuleSummary {
    pub id: Uuid,
    pub kind: RuleKind,
    pub source: String,
    pub target: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeywordSummary {
    pub normalized: String,
    pub display: String,
    /// Retained images where the keyword is visible.
    pub images: u64,
    pub origins: Vec<TagOrigin>,
    /// Rules whose source or target is this keyword.
    pub rules: Vec<RuleSummary>,
}

/// The live projection, including hidden tags, for the detail panel.
pub(crate) fn annotations(connection: &Connection, asset: &str) -> Result<Annotations, DbError> {
    let (layers, analysis) = load_layers(connection, asset)?;
    let vocabulary = load_vocabulary(connection)?;
    Ok(Annotations {
        projection: project(&layers, &vocabulary),
        ai_categories: layers.ai_categories.clone(),
        analysis: analysis.map(|current| AnalysisInfo {
            model_identity: current.model_identity,
            prompt_version: current.prompt_version,
            completed_at: current.completed_at,
        }),
    })
}

fn rules(connection: &Connection) -> Result<Vec<RuleSummary>, DbError> {
    let mut statement = connection.prepare(
        "SELECT r.id, r.kind, s.normalized, t.normalized FROM vocabulary_rules r \
         JOIN keywords s ON s.id = r.source_keyword_id \
         LEFT JOIN keywords t ON t.id = r.target_keyword_id ORDER BY r.rowid",
    )?;
    statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?
        .map(|row| {
            let (id, kind, source, target) = row?;
            Ok(RuleSummary {
                id: Uuid::parse_str(&id)?,
                kind: RuleKind::from_stored(&kind)
                    .ok_or(DbError::InvalidStoredValue("vocabulary_rules.kind"))?,
                source,
                target,
            })
        })
        .collect()
}

fn like_pattern(query: &str) -> String {
    let mut pattern = String::from("%");
    for character in query.trim().to_lowercase().chars() {
        if matches!(character, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

impl PooledReader {
    /// Keywords matching `query` that are visible somewhere or have a rule.
    pub fn keywords(&self, query: &str, limit: u32) -> Result<Vec<KeywordSummary>, DbError> {
        let all_rules = rules(self)?;
        let mut statement = self.prepare(
            "SELECT k.normalized, k.display, COUNT(DISTINCT ak.asset_id), \
             COALESCE(GROUP_CONCAT(DISTINCT ak.origin), '') FROM keywords k \
             LEFT JOIN asset_keywords ak ON ak.keyword_id = k.id AND EXISTS ( \
               SELECT 1 FROM file_locations l WHERE l.asset_id = ak.asset_id \
               AND l.availability != 'missing') \
             WHERE k.normalized LIKE ?1 ESCAPE '\\' GROUP BY k.id \
             HAVING COUNT(ak.asset_id) > 0 OR EXISTS (SELECT 1 FROM vocabulary_rules r \
               WHERE r.source_keyword_id = k.id OR r.target_keyword_id = k.id) \
             ORDER BY k.normalized LIMIT ?2",
        )?;
        let rows = statement.query_map(
            params![like_pattern(query), i64::from(limit.min(MAX_KEYWORD_PAGE))],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )?;
        rows.map(|row| {
            let (normalized, display, images, origins) = row?;
            let mut origins = origins
                .split(',')
                .filter(|origin| !origin.is_empty())
                .map(|origin| {
                    TagOrigin::from_stored(origin)
                        .ok_or(DbError::InvalidStoredValue("asset_keywords.origin"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            origins.sort();
            let rules = all_rules
                .iter()
                .filter(|rule| {
                    rule.source == normalized || rule.target.as_deref() == Some(normalized.as_str())
                })
                .cloned()
                .collect();
            Ok(KeywordSummary {
                images: u64::try_from(images)
                    .map_err(|_| DbError::InvalidStoredValue("asset_keywords"))?,
                normalized,
                display,
                origins,
                rules,
            })
        })
        .collect()
    }

    /// Images a proposed rule would change; validation errors surface here
    /// before the user confirms.
    pub fn rule_impact(
        &self,
        kind: RuleKind,
        source: &str,
        target: Option<&str>,
    ) -> Result<u64, DbError> {
        let source = normalize_tag(source)?;
        let target = target.map(normalize_tag).transpose()?;
        let mut vocabulary = load_vocabulary(self)?;
        vocabulary.insert(VocabularyRule {
            kind,
            source: source.clone(),
            target,
        })?;
        let affected = affected_assets(self, &vocabulary.feeding(&source))?;
        Ok(u64::try_from(affected.len()).unwrap_or(u64::MAX))
    }

    pub fn latest_bulk_edit(&self) -> Result<Option<BulkEditSummary>, DbError> {
        bulk_summary(self)
    }
}
```

In `mochi-db/src/views.rs`:
- Add `use crate::annotation_views::{Annotations, annotations};`.
- Add `pub annotations: Annotations,` as the last field of `AssetDetail`.
- In `asset_detail`, add `annotations: annotations(connection, &asset)?,` to the returned struct.

`asset` is the `String` already created at the top of that function.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p mochi-db`
Expected: PASS (all `mochi-db` tests).

- [ ] **Step 5: Lint and commit**

Run: `cargo clippy -p mochi-db --all-targets -- -D warnings`

```bash
git add mochi-db/src/annotation_views.rs mochi-db/src/views.rs mochi-db/src/lib.rs
git commit -m "feat(db): read annotations, the tag vocabulary, and rule impact

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 9: The projection job and editing service in `mochi-app`

**Files:**
- Create: `mochi-app/src/annotations.rs`
- Modify: `mochi-app/src/lib.rs`
- Create: `mochi-app/tests/annotations.rs`

**Interfaces:**
- Consumes: the `Database` editing methods, `ProjectionJob`, and `projection_job_from_payload` (Tasks 4–7); `JobHandler`, `JobContext`, `JobOutcome`, `JobWaker`, and `JobRunner` (`mochi-jobs`).
- Produces:
  - `pub struct ProjectionJobHandler` with `new(DatabaseWriter)`
  - `pub fn register_annotations(&mut JobRunner<DatabaseWriter>, DatabaseWriter) -> Result<(), RunnerError>`
  - `#[derive(Clone)] pub struct AnnotationService` with `new(DatabaseWriter, JobWaker)` and these async methods, all returning `Result<_, WriterError>`:
    - `set_description(Uuid, String)`
    - `revert_description(Uuid)`
    - `edit_tags(Uuid, TagEdits)`
    - `edit_categories(Uuid, Vec<String>)`
    - `bulk_edit(Vec<Uuid>, BulkOperation) -> BulkEditSummary`
    - `undo_bulk_edit() -> u64`
    - `create_rule(RuleKind, String, Option<String>) -> Uuid`
    - `delete_rule(Uuid) -> bool`

- [ ] **Step 1: Write the failing integration test**

Create `mochi-app/tests/annotations.rs`:

```rust
//! Vocabulary rules and large bulk edits through the real job runner.

use std::sync::Arc;
use std::time::Duration;

use mochi_app::{AnnotationService, register_annotations};
use mochi_core::annotations::{BulkOperation, RuleKind};
use mochi_core::{ContentHash, FileLocatorFingerprint, HashedLocation, PathKey};
use mochi_db::{BulkEditState, Database, DatabaseWriter, NewAnalysis};
use mochi_jobs::{JobRunner, RunnerConfig, SystemClock, shutdown_channel};

async fn eventually(writer: &DatabaseWriter, query: &'static str, expected: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let found = writer
            .call(move |db| db.search_assets(query, None, 1000).map(|hits| hits.len()))
            .await
            .unwrap()
            .unwrap();
        if found == expected {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "{query}: {found} != {expected}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_and_large_bulk_edits_are_applied_in_the_background() {
    let directory = tempfile::tempdir().unwrap();
    let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
    let (writer, _thread) = DatabaseWriter::spawn(database).unwrap();
    let config = RunnerConfig {
        lease_seconds: 60,
        heartbeat: Duration::from_millis(50),
        idle_poll: Duration::from_millis(20),
        recovery_interval: Duration::from_secs(1),
    };
    let mut runner = JobRunner::with_clock(writer.clone(), config, Arc::new(SystemClock)).unwrap();
    register_annotations(&mut runner, writer.clone()).unwrap();
    let service = AnnotationService::new(writer.clone(), runner.waker());
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));

    let assets = writer
        .call(|db| {
            let source = db.add_source(&PathKey::from_bytes(b"/photos".to_vec()), "/photos")?;
            let fingerprint = FileLocatorFingerprint {
                identity: None,
                byte_length: 12,
                modified_at: std::time::UNIX_EPOCH,
            };
            let tags = vec!["pup".to_owned()];
            let categories = vec!["animals".to_owned()];
            let mut assets = Vec::new();
            for index in 0..600u32 {
                let bytes = index.to_le_bytes();
                let path = PathKey::from_bytes(format!("{index}.cr3").into_bytes());
                let asset = db.register_hashed_location(&HashedLocation {
                    source_id: source,
                    relative_path: &path,
                    display_path: &format!("{index}.cr3"),
                    hash: ContentHash::blake3(std::array::from_fn(|byte| bytes[byte % 4]), 12),
                    fingerprint: &fingerprint,
                    generation: 0,
                })?;
                db.record_analysis(
                    asset,
                    &NewAnalysis {
                        model_identity: "bonsai-27b-q1",
                        prompt_version: "loupe-photo-v3",
                        preview_sha256: None,
                        description: "An animal.",
                        tags: &tags,
                        categories: &categories,
                        duration_ms: 1,
                    },
                )?;
                assets.push(asset);
            }
            Ok::<_, mochi_db::DbError>(assets)
        })
        .await
        .unwrap()
        .unwrap();

    service
        .create_rule(RuleKind::Map, "pup".to_owned(), Some("dog".to_owned()))
        .await
        .unwrap();
    eventually(&writer, "dog", 600).await;

    let summary = service
        .bulk_edit(assets, BulkOperation::AddTags(vec!["archive".to_owned()]))
        .await
        .unwrap();
    assert_eq!(summary.state, BulkEditState::Pending);
    eventually(&writer, "archive", 600).await;
    assert_eq!(service.undo_bulk_edit().await.unwrap(), 600);
    eventually(&writer, "archive", 0).await;

    shutdown.shutdown();
    running.await.unwrap();
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p mochi-app --test annotations`
Expected: FAIL to compile with `unresolved imports mochi_app::AnnotationService`.

- [ ] **Step 3: Implement the handler and service**

Create `mochi-app/src/annotations.rs`:

```rust
//! Background projection work and the editing service behind the Tauri
//! commands (plan §6.5).

use mochi_core::annotations::{BulkOperation, RuleKind};
use mochi_db::{
    BulkEditSummary, Database, DatabaseWriter, DbError, ProjectionJob, TagEdits, WriterError,
    projection_job_from_payload,
};
use mochi_jobs::{JobContext, JobHandler, JobOutcome, JobWaker};
use uuid::Uuid;

/// Assets rebuilt or edited per writer command.
const PROJECTION_BATCH: usize = 500;

/// Drains the dirty set and applies large bulk edits in chunks. Each chunk
/// is one transaction, so a crash resumes where it stopped.
pub struct ProjectionJobHandler {
    writer: DatabaseWriter,
}

impl ProjectionJobHandler {
    #[must_use]
    pub fn new(writer: DatabaseWriter) -> Self {
        Self { writer }
    }
}

impl JobHandler for ProjectionJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(job) = projection_job_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid projection job".to_owned());
        };
        let batch = match &job {
            ProjectionJob::DrainDirty => None,
            ProjectionJob::ApplyBulkEdit { batch_id } => match Uuid::parse_str(batch_id) {
                Ok(batch) => Some(batch),
                Err(_) => return JobOutcome::Failed("invalid bulk edit job".to_owned()),
            },
        };
        loop {
            if context.is_cancelled() {
                return JobOutcome::Interrupted;
            }
            // Drains report assets rebuilt; bulk edits report assets left.
            let result = match batch {
                None => self
                    .writer
                    .call_blocking(|db| db.drain_projection_dirty(PROJECTION_BATCH)),
                Some(batch) => self
                    .writer
                    .call_blocking(move |db| db.apply_bulk_edit_chunk(batch, PROJECTION_BATCH)),
            };
            match result {
                Ok(Ok(0)) => return JobOutcome::Completed,
                Ok(Ok(_)) => {}
                _ => return JobOutcome::Retry("could not update the library".to_owned()),
            }
        }
    }
}

/// Edits made from the interface. Each call is one writer command; workers
/// are woken because rules and large bulk edits leave queued work.
#[derive(Clone, Debug)]
pub struct AnnotationService {
    writer: DatabaseWriter,
    waker: JobWaker,
}

impl AnnotationService {
    #[must_use]
    pub fn new(writer: DatabaseWriter, waker: JobWaker) -> Self {
        Self { writer, waker }
    }

    async fn write<R, F>(&self, command: F) -> Result<R, WriterError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Database) -> Result<R, DbError> + Send + 'static,
    {
        let value = self.writer.call(command).await??;
        self.waker.wake();
        Ok(value)
    }

    pub async fn set_description(&self, asset: Uuid, description: String) -> Result<(), WriterError> {
        self.write(move |db| db.set_description_override(asset, &description)).await
    }

    pub async fn revert_description(&self, asset: Uuid) -> Result<(), WriterError> {
        self.write(move |db| db.revert_description(asset)).await
    }

    pub async fn edit_tags(&self, asset: Uuid, edits: TagEdits) -> Result<(), WriterError> {
        self.write(move |db| db.edit_asset_tags(asset, &edits)).await
    }

    pub async fn edit_categories(&self, asset: Uuid, categories: Vec<String>) -> Result<(), WriterError> {
        self.write(move |db| db.edit_asset_categories(asset, &categories)).await
    }

    pub async fn bulk_edit(
        &self,
        assets: Vec<Uuid>,
        operation: BulkOperation,
    ) -> Result<BulkEditSummary, WriterError> {
        self.write(move |db| db.start_bulk_edit(&assets, operation)).await
    }

    pub async fn undo_bulk_edit(&self) -> Result<u64, WriterError> {
        self.write(Database::undo_bulk_edit).await
    }

    pub async fn create_rule(
        &self,
        kind: RuleKind,
        source: String,
        target: Option<String>,
    ) -> Result<Uuid, WriterError> {
        self.write(move |db| db.create_vocabulary_rule(kind, &source, target.as_deref()))
            .await
    }

    pub async fn delete_rule(&self, id: Uuid) -> Result<bool, WriterError> {
        self.write(move |db| db.delete_vocabulary_rule(id)).await
    }
}
```

`DbError` is not re-exported from `mochi-db` yet. `mochi_db::DbError` is already public (`pub enum DbError` in `lib.rs`), so use it directly. Check that `WriterError` implements `From<DbError>`: it does, through `#[from]`. So `self.writer.call(command).await??` works: the first `?` handles `WriterError`, and the second converts `DbError` into `WriterError`.

In `mochi-app/src/lib.rs`:
- Add `mod annotations;` and `pub use annotations::{AnnotationService, ProjectionJobHandler};`.
- Add:

```rust
/// Register the `search_projection` pool: vocabulary-rule rebuilds and large
/// bulk edits run one at a time.
pub fn register_annotations(
    runner: &mut JobRunner<DatabaseWriter>,
    writer: DatabaseWriter,
) -> Result<(), RunnerError> {
    runner.register(
        JobKind::SearchProjection,
        1,
        Arc::new(ProjectionJobHandler::new(writer)),
    )
}
```

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test -p mochi-app --test annotations`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add mochi-app/src/annotations.rs mochi-app/src/lib.rs mochi-app/tests/annotations.rs
git commit -m "feat(app): run projection jobs and expose an annotation service

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 10: IPC DTOs and Tauri commands

**Files:**
- Modify: `mochi-app/src/ipc.rs` (new DTOs, and `AssetDetailDto.annotations`)
- Create: `mochi-app/src/annotation_commands.rs`
- Modify: `mochi-app/src/shell.rs` (`AppState` field, `pub(crate)` helpers, `start`, `generate_handler!`)
- Modify: `mochi-app/src/lib.rs` (`mod annotation_commands;`)
- Modify: `mochi-app/build.rs`, `mochi-app/capabilities/main.json`
- Generated: `mochi-app/permissions/autogenerated/*.toml`, `ui/src/bindings/*.ts`

**Interfaces:**
- Consumes: `AnnotationService` (Task 9); the `PooledReader` read models (Task 8).
- Produces these Tauri commands. JS argument names are camelCase:
  - `set_description { id, description }`
  - `revert_description { id }`
  - `edit_asset_tags { id, edits: TagEditsDto }`
  - `edit_asset_categories { id, categories }`
  - `bulk_edit { ids, operation: BulkOperationDto } -> BulkEditDto`
  - `undo_bulk_edit -> number`
  - `latest_bulk_edit -> BulkEditDto | null`
  - `list_keywords { query, limit } -> KeywordDto[]`
  - `list_categories -> string[]`
  - `preview_rule_impact { kind, source, target } -> number`
  - `create_vocabulary_rule { kind, source, target } -> string`
  - `delete_vocabulary_rule { id } -> boolean`
- TypeScript bindings, generated into `ui/src/bindings/`:
  - `TagOriginDto`: `"lightroom" | "ai" | "user"`
  - `TagDto`
  - `HiddenReasonDto`: `"removed" | "blocked" | "hiddenByRule"`
  - `HiddenTagDto`
  - `AnalysisInfoDto`
  - `AnnotationsDto`
  - `TagEditsDto`
  - `BulkOperationDto`, a union such as `{ op: "addTags", values: string[] }`, with `{ op: "clearDescriptions" }` for the variant without values
  - `BulkEditStateDto`
  - `BulkEditDto`
  - `RuleKindDto`: `"map" | "block" | "hide"`
  - `RuleDto`
  - `KeywordDto`

- [ ] **Step 1: Write the failing DTO conversion test**

Append to `mod tests` in `mochi-app/src/ipc.rs`:

```rust
    use mochi_core::annotations::{BulkOperation, TagOrigin};

    use super::{BulkOperationDto, TagOriginDto};

    #[test]
    fn bulk_operations_and_origins_convert_both_ways() {
        let operation = BulkOperation::AddTags(vec!["dog".to_owned()]);
        let dto = BulkOperationDto::from(operation.clone());
        assert_eq!(serde_json::to_string(&dto).unwrap(), r#"{"op":"addTags","values":["dog"]}"#);
        assert_eq!(BulkOperation::from(dto), operation);
        assert_eq!(
            serde_json::to_string(&BulkOperationDto::ClearDescriptions).unwrap(),
            r#"{"op":"clearDescriptions"}"#
        );
        assert_eq!(TagOriginDto::from(TagOrigin::Lightroom), TagOriginDto::Lightroom);
    }
```

Run: `cargo test -p mochi-app --lib ipc`
Expected: FAIL to compile with `cannot find type BulkOperationDto`.

- [ ] **Step 2: Add the DTOs**

Append this to `mochi-app/src/ipc.rs` above `#[cfg(test)]`. Add these imports at the top:

- `use mochi_core::annotations::{BulkOperation, HiddenReason, HiddenTag, ProjectedTag, RuleKind, TagOrigin};`
- `use mochi_db::{AnalysisInfo, Annotations, BulkEditState, BulkEditSummary, KeywordSummary, RuleSummary};`

```rust
dto! {
    pub enum TagOriginDto {
        Lightroom,
        Ai,
        User,
    }
}

dto! {
    pub struct TagDto {
        pub normalized: String,
        pub display: String,
        pub origins: Vec<TagOriginDto>,
    }
}

dto! {
    pub enum HiddenReasonDto {
        Removed,
        Blocked,
        HiddenByRule,
    }
}

dto! {
    pub struct HiddenTagDto {
        pub normalized: String,
        pub display: String,
        pub origin: TagOriginDto,
        pub reason: HiddenReasonDto,
    }
}

dto! {
    pub struct AnalysisInfoDto {
        pub model: String,
        pub prompt_version: String,
        pub completed_at: String,
    }
}

dto! {
    pub struct AnnotationsDto {
        pub description: Option<String>,
        pub description_edited: bool,
        pub tags: Vec<TagDto>,
        pub hidden: Vec<HiddenTagDto>,
        pub categories: Vec<String>,
        pub ai_categories: Vec<String>,
        pub analysis: Option<AnalysisInfoDto>,
    }
}

dto! {
    pub struct TagEditsDto {
        pub add: Vec<String>,
        pub remove: Vec<String>,
        pub restore: Vec<String>,
    }
}

dto! {
    #[serde(tag = "op", content = "values")]
    pub enum BulkOperationDto {
        AddTags(Vec<String>),
        RemoveTags(Vec<String>),
        AddCategories(Vec<String>),
        RemoveCategories(Vec<String>),
        ClearDescriptions,
    }
}

dto! {
    pub enum BulkEditStateDto {
        Pending,
        Applied,
        Undone,
    }
}

dto! {
    pub struct BulkEditDto {
        pub batch_id: String,
        pub operation: BulkOperationDto,
        #[ts(type = "number")]
        pub assets: u64,
        #[ts(type = "number")]
        pub applied: u64,
        #[ts(type = "number")]
        pub skipped: u64,
        pub state: BulkEditStateDto,
    }
}

dto! {
    pub enum RuleKindDto {
        Map,
        Block,
        Hide,
    }
}

dto! {
    pub struct RuleDto {
        pub id: String,
        pub kind: RuleKindDto,
        pub source: String,
        pub target: Option<String>,
    }
}

dto! {
    pub struct KeywordDto {
        pub normalized: String,
        pub display: String,
        #[ts(type = "number")]
        pub images: u64,
        pub origins: Vec<TagOriginDto>,
        pub rules: Vec<RuleDto>,
    }
}

impl From<TagOrigin> for TagOriginDto {
    fn from(origin: TagOrigin) -> Self {
        match origin {
            TagOrigin::Lightroom => Self::Lightroom,
            TagOrigin::Ai => Self::Ai,
            TagOrigin::User => Self::User,
        }
    }
}

impl From<ProjectedTag> for TagDto {
    fn from(tag: ProjectedTag) -> Self {
        Self {
            normalized: tag.normalized,
            display: tag.display,
            origins: tag.origins.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<HiddenTag> for HiddenTagDto {
    fn from(tag: HiddenTag) -> Self {
        Self {
            normalized: tag.normalized,
            display: tag.display,
            origin: tag.origin.into(),
            reason: match tag.reason {
                HiddenReason::Removed => HiddenReasonDto::Removed,
                HiddenReason::Blocked => HiddenReasonDto::Blocked,
                HiddenReason::HiddenByRule => HiddenReasonDto::HiddenByRule,
            },
        }
    }
}

impl From<AnalysisInfo> for AnalysisInfoDto {
    fn from(info: AnalysisInfo) -> Self {
        Self {
            model: info.model_identity,
            prompt_version: info.prompt_version,
            completed_at: info.completed_at,
        }
    }
}

impl From<Annotations> for AnnotationsDto {
    fn from(annotations: Annotations) -> Self {
        let projection = annotations.projection;
        Self {
            description: projection.description,
            description_edited: projection.description_edited,
            tags: projection.tags.into_iter().map(Into::into).collect(),
            hidden: projection.hidden.into_iter().map(Into::into).collect(),
            categories: projection.categories,
            ai_categories: annotations.ai_categories,
            analysis: annotations.analysis.map(Into::into),
        }
    }
}

impl From<BulkOperation> for BulkOperationDto {
    fn from(operation: BulkOperation) -> Self {
        match operation {
            BulkOperation::AddTags(values) => Self::AddTags(values),
            BulkOperation::RemoveTags(values) => Self::RemoveTags(values),
            BulkOperation::AddCategories(values) => Self::AddCategories(values),
            BulkOperation::RemoveCategories(values) => Self::RemoveCategories(values),
            BulkOperation::ClearDescriptions => Self::ClearDescriptions,
        }
    }
}

impl From<BulkOperationDto> for BulkOperation {
    fn from(operation: BulkOperationDto) -> Self {
        match operation {
            BulkOperationDto::AddTags(values) => Self::AddTags(values),
            BulkOperationDto::RemoveTags(values) => Self::RemoveTags(values),
            BulkOperationDto::AddCategories(values) => Self::AddCategories(values),
            BulkOperationDto::RemoveCategories(values) => Self::RemoveCategories(values),
            BulkOperationDto::ClearDescriptions => Self::ClearDescriptions,
        }
    }
}

impl From<BulkEditSummary> for BulkEditDto {
    fn from(summary: BulkEditSummary) -> Self {
        Self {
            batch_id: summary.batch_id.to_string(),
            operation: summary.operation.into(),
            assets: summary.assets,
            applied: summary.applied,
            skipped: summary.skipped,
            state: match summary.state {
                BulkEditState::Pending => BulkEditStateDto::Pending,
                BulkEditState::Applied => BulkEditStateDto::Applied,
                BulkEditState::Undone => BulkEditStateDto::Undone,
            },
        }
    }
}

impl From<RuleKindDto> for RuleKind {
    fn from(kind: RuleKindDto) -> Self {
        match kind {
            RuleKindDto::Map => Self::Map,
            RuleKindDto::Block => Self::Block,
            RuleKindDto::Hide => Self::Hide,
        }
    }
}

impl From<RuleSummary> for RuleDto {
    fn from(rule: RuleSummary) -> Self {
        Self {
            id: rule.id.to_string(),
            kind: match rule.kind {
                RuleKind::Map => RuleKindDto::Map,
                RuleKind::Block => RuleKindDto::Block,
                RuleKind::Hide => RuleKindDto::Hide,
            },
            source: rule.source,
            target: rule.target,
        }
    }
}

impl From<KeywordSummary> for KeywordDto {
    fn from(keyword: KeywordSummary) -> Self {
        Self {
            normalized: keyword.normalized,
            display: keyword.display,
            images: keyword.images,
            origins: keyword.origins.into_iter().map(Into::into).collect(),
            rules: keyword.rules.into_iter().map(Into::into).collect(),
        }
    }
}
```

In `AssetDetailDto`, add `pub annotations: AnnotationsDto,` as the last field. In `From<AssetDetail> for AssetDetailDto`, add `annotations: detail.annotations.into(),`.

All of these `mochi_db` names are already exported: Task 7 exports `BulkEditState` and `BulkEditSummary`, and Task 8 exports the rest.

Run: `cargo test -p mochi-app --lib ipc`
Expected: PASS. This also regenerates `ui/src/bindings/*.ts`.

- [ ] **Step 3: Add the commands**

Create `mochi-app/src/annotation_commands.rs`:

```rust
//! Tauri commands for editing annotations (plan §2.4, §6.5). Validation
//! messages come from Rust; other failures become short, path-free text.

use mochi_core::annotations::{BulkOperation, CATEGORIES};
use mochi_db::{DbError, MAX_KEYWORD_PAGE, TagEdits, WriterError};
use tauri::State;

use crate::ipc::{BulkEditDto, BulkOperationDto, KeywordDto, RuleKindDto, TagEditsDto};
use crate::shell::{AppState, CommandResult, parse_id, read};

fn edit_error(error: WriterError) -> String {
    match error {
        WriterError::Database(error) => database_error(error),
        WriterError::Stopped => "The library is closing.".to_owned(),
    }
}

fn database_error(error: DbError) -> String {
    match error {
        DbError::Annotation(error) => error.to_string(),
        DbError::UnknownAsset => "The image is no longer in the library.".to_owned(),
        DbError::ScopeTooLarge => "Select at most 10,000 images for one bulk edit.".to_owned(),
        DbError::BulkEditPending => "A bulk edit is still being applied.".to_owned(),
        DbError::NothingToUndo => "There is no bulk edit to undo.".to_owned(),
        other => {
            tracing::warn!(error = %other, "library edit failed");
            "The library could not be updated.".to_owned()
        }
    }
}

#[tauri::command]
pub async fn set_description(
    state: State<'_, AppState>,
    id: String,
    description: String,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    state.annotations.set_description(id, description).await.map_err(edit_error)
}

#[tauri::command]
pub async fn revert_description(state: State<'_, AppState>, id: String) -> CommandResult<()> {
    let id = parse_id(&id)?;
    state.annotations.revert_description(id).await.map_err(edit_error)
}

#[tauri::command]
pub async fn edit_asset_tags(
    state: State<'_, AppState>,
    id: String,
    edits: TagEditsDto,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    let edits = TagEdits {
        add: edits.add,
        remove: edits.remove,
        restore: edits.restore,
    };
    state.annotations.edit_tags(id, edits).await.map_err(edit_error)
}

#[tauri::command]
pub async fn edit_asset_categories(
    state: State<'_, AppState>,
    id: String,
    categories: Vec<String>,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    state.annotations.edit_categories(id, categories).await.map_err(edit_error)
}

#[tauri::command]
pub async fn bulk_edit(
    state: State<'_, AppState>,
    ids: Vec<String>,
    operation: BulkOperationDto,
) -> CommandResult<BulkEditDto> {
    let ids = ids.iter().map(|id| parse_id(id)).collect::<Result<Vec<_>, _>>()?;
    state
        .annotations
        .bulk_edit(ids, BulkOperation::from(operation))
        .await
        .map(Into::into)
        .map_err(edit_error)
}

#[tauri::command]
pub async fn undo_bulk_edit(state: State<'_, AppState>) -> CommandResult<u64> {
    state.annotations.undo_bulk_edit().await.map_err(edit_error)
}

#[tauri::command]
pub async fn latest_bulk_edit(state: State<'_, AppState>) -> CommandResult<Option<BulkEditDto>> {
    read(&state, |reader| Ok(reader.latest_bulk_edit()?.map(Into::into))).await
}

#[tauri::command]
pub async fn list_keywords(
    state: State<'_, AppState>,
    query: String,
    limit: u32,
) -> CommandResult<Vec<KeywordDto>> {
    let limit = limit.min(MAX_KEYWORD_PAGE);
    read(&state, move |reader| {
        Ok(reader.keywords(&query, limit)?.into_iter().map(Into::into).collect())
    })
    .await
}

#[tauri::command]
pub fn list_categories() -> Vec<String> {
    CATEGORIES.iter().map(|category| (*category).to_owned()).collect()
}

/// Rule validation errors are shown to the user, so this read maps them
/// itself instead of using the generic read helper.
#[tauri::command]
pub async fn preview_rule_impact(
    state: State<'_, AppState>,
    kind: RuleKindDto,
    source: String,
    target: Option<String>,
) -> CommandResult<u64> {
    let reads = state.reads.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reader = reads.get().map_err(|_| "the library is busy".to_owned())?;
        reader
            .rule_impact(kind.into(), &source, target.as_deref())
            .map_err(database_error)
    })
    .await
    .map_err(|_| "the library read was interrupted".to_owned())?
}

#[tauri::command]
pub async fn create_vocabulary_rule(
    state: State<'_, AppState>,
    kind: RuleKindDto,
    source: String,
    target: Option<String>,
) -> CommandResult<String> {
    state
        .annotations
        .create_rule(kind.into(), source, target)
        .await
        .map(|id| id.to_string())
        .map_err(edit_error)
}

#[tauri::command]
pub async fn delete_vocabulary_rule(state: State<'_, AppState>, id: String) -> CommandResult<bool> {
    let id = parse_id(&id)?;
    state.annotations.delete_rule(id).await.map_err(edit_error)
}
```

In `mochi-app/src/shell.rs`:
- Make `AppState` `pub(crate) struct AppState` with `pub(crate)` fields. Add a field `annotations: crate::AnnotationService`.
- Make `type CommandResult`, `async fn read`, and `fn parse_id` `pub(crate)`.
- In `start`, after `register_previews(...)`:

```rust
    crate::register_annotations(&mut runner, writer.clone())?;
    let annotations = crate::AnnotationService::new(writer.clone(), runner.waker());
    // A crash may have left projections to rebuild. `setup` must not block
    // on the writer, so queue the drain from the async runtime.
    let resume = writer.clone();
    tauri::async_runtime::spawn(async move {
        match resume.call(|db| db.resume_projection()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "could not resume projection work"),
            Err(error) => tracing::warn!(%error, "could not resume projection work"),
        }
    });
```

  `register_previews(&mut runner, writer, …)` currently moves `writer`, so pass `writer.clone()` there instead. Add `annotations` to the returned `AppState`.
- Add the 12 commands to `generate_handler!` as `crate::annotation_commands::set_description`, `crate::annotation_commands::revert_description`, and so on.

In `mochi-app/src/lib.rs`, add `mod annotation_commands;`.

In `mochi-app/build.rs`, extend `COMMANDS` with:

```rust
    "set_description",
    "revert_description",
    "edit_asset_tags",
    "edit_asset_categories",
    "bulk_edit",
    "undo_bulk_edit",
    "latest_bulk_edit",
    "list_keywords",
    "list_categories",
    "preview_rule_impact",
    "create_vocabulary_rule",
    "delete_vocabulary_rule",
```

In `mochi-app/capabilities/main.json`:
- Change the description to "The library window: read and edit the library, add and rescan sources, and receive refresh events. No filesystem, shell, or network access."
- Append the matching `allow-*` permissions: `allow-set-description`, `allow-revert-description`, `allow-edit-asset-tags`, `allow-edit-asset-categories`, `allow-bulk-edit`, `allow-undo-bulk-edit`, `allow-latest-bulk-edit`, `allow-list-keywords`, `allow-list-categories`, `allow-preview-rule-impact`, `allow-create-vocabulary-rule`, `allow-delete-vocabulary-rule`.

- [ ] **Step 4: Build, generate, and test**

Run: `cargo build -p mochi-app`
Expected: success. `mochi-app/permissions/autogenerated/` gains 12 new `.toml` files.

Run: `cargo test -p mochi-app`
Expected: PASS. `ui/src/bindings/` gains the new DTO files, and `AssetDetailDto.ts` gains `annotations`.

Check `ui/src/bindings/BulkOperationDto.ts`. It must contain `{ "op": "clearDescriptions" }` for the variant without values. If ts-rs renders it differently, update the UI literal in Task 12 to match the generated type. The Rust test from Step 1 pins the JSON form.

Run: `cargo clippy --workspace --all-targets --all-features -- -D warnings`

- [ ] **Step 5: Commit**

```bash
git add mochi-app/src mochi-app/build.rs mochi-app/capabilities/main.json mochi-app/permissions/autogenerated ui/src/bindings
git commit -m "feat(app): add typed editing commands and permissions

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 11: Detail-panel editor

**Files:**
- Modify: `ui/src/api.ts`, `ui/src/format.ts`, `ui/src/format.test.ts`, `ui/src/views/AssetPanel.tsx`, `ui/src/App.test.tsx`, `ui/src/styles.css`
- Create: `ui/src/labels.ts`, `ui/src/views/AnnotationsEditor.tsx`, `ui/src/views/AnnotationsEditor.test.tsx`

**Interfaces:**
- Consumes: the Task 10 commands and bindings.
- Produces:
  - `api.setDescription(id, description)`
  - `api.revertDescription(id)`
  - `api.editTags(id, edits)`
  - `api.setCategories(id, categories)`
  - `api.bulkEdit(ids, operation)`
  - `api.undoBulkEdit()`
  - `api.latestBulkEdit()`
  - `api.keywords(query)`
  - `api.categories()`
  - `api.ruleImpact(kind, source, target)`
  - `api.createRule(kind, source, target)`
  - `api.deleteRule(id)`
  - `ORIGIN_LABELS`, `HIDDEN_LABELS`, and `describeRule(rule, keyword)` from `labels.ts`
  - `formatTimestamp(iso)` from `format.ts`
  - `<AnnotationsEditor assetId annotations onChanged />`

- [ ] **Step 1: Write the failing tests**

Create `ui/src/views/AnnotationsEditor.test.tsx`:

```tsx
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { AnnotationsDto } from "../bindings/AnnotationsDto";
import { AnnotationsEditor } from "./AnnotationsEditor";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));

const annotations: AnnotationsDto = {
  description: "A dog on grass.",
  descriptionEdited: false,
  tags: [
    { normalized: "dog", display: "Dog", origins: ["lightroom", "ai"] },
    { normalized: "rex", display: "rex", origins: ["user"] },
  ],
  hidden: [{ normalized: "grass", display: "grass", origin: "ai", reason: "removed" }],
  categories: ["animals"],
  aiCategories: ["animals"],
  analysis: { model: "bonsai-27b-q1", promptVersion: "loupe-photo-v3", completedAt: "2026-09-24T10:00:00.000Z" },
};

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation((command: string) => {
    if (command === "list_categories") return Promise.resolve(["people", "animals", "nature", "other"]);
    if (command === "list_keywords") return Promise.resolve([]);
    return Promise.resolve(null);
  });
});

it("shows tags with every origin and removes one", async () => {
  const onChanged = vi.fn();
  render(<AnnotationsEditor assetId="a1" annotations={annotations} onChanged={onChanged} />);
  expect(screen.getByText("Dog")).toBeInTheDocument();
  expect(screen.getByText("Lightroom")).toBeInTheDocument();
  expect(screen.getByText("You")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Remove Dog" }));
  expect(invoke).toHaveBeenCalledWith("edit_asset_tags", {
    id: "a1",
    edits: { add: [], remove: ["dog"], restore: [] },
  });
  await waitFor(() => expect(onChanged).toHaveBeenCalled());
});

it("adds a tag and restores a removed one", async () => {
  render(<AnnotationsEditor assetId="a1" annotations={annotations} onChanged={() => undefined} />);
  await userEvent.type(screen.getByRole("combobox", { name: "Add a tag" }), "park{Enter}");
  expect(invoke).toHaveBeenCalledWith("edit_asset_tags", {
    id: "a1",
    edits: { add: ["park"], remove: [], restore: [] },
  });
  await userEvent.click(screen.getByRole("button", { name: "Show hidden (1)" }));
  await userEvent.click(screen.getByRole("button", { name: "Restore grass" }));
  expect(invoke).toHaveBeenCalledWith("edit_asset_tags", {
    id: "a1",
    edits: { add: [], remove: [], restore: ["grass"] },
  });
});

it("edits the description on blur and toggles categories", async () => {
  render(<AnnotationsEditor assetId="a1" annotations={annotations} onChanged={() => undefined} />);
  await userEvent.click(screen.getByRole("button", { name: "Edit description" }));
  const box = screen.getByRole("textbox", { name: "Description" });
  await userEvent.clear(box);
  await userEvent.type(box, "My dog Rex.");
  await userEvent.tab();
  expect(invoke).toHaveBeenCalledWith("set_description", { id: "a1", description: "My dog Rex." });
  await userEvent.click(await screen.findByRole("button", { name: "people" }));
  expect(invoke).toHaveBeenCalledWith("edit_asset_categories", {
    id: "a1",
    categories: ["animals", "people"],
  });
});

it("shows a validation message from Rust", async () => {
  invoke.mockImplementation((command: string) =>
    command === "edit_asset_categories"
      ? Promise.reject("An image needs one to three categories.")
      : Promise.resolve(command === "list_categories" ? ["animals"] : []),
  );
  render(<AnnotationsEditor assetId="a1" annotations={annotations} onChanged={() => undefined} />);
  await userEvent.click(await screen.findByRole("button", { name: "animals" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("one to three categories");
});
```

Append this to `ui/src/format.test.ts`, and add `formatTimestamp` to its import from `./format`:

```ts
it("formats stored UTC timestamps for display", () => {
  expect(formatTimestamp("not a date")).toBe("not a date");
  expect(formatTimestamp("2026-09-24T10:00:00.000Z")).toMatch(/2026/);
});
```

In `ui/src/App.test.tsx`, add this to the `get_asset` mock response in "shows images and their details…":

```ts
          annotations: {
            description: null, descriptionEdited: false, tags: [], hidden: [],
            categories: [], aiCategories: [], analysis: null,
          },
```

Also add `case "list_categories": return Promise.resolve([]);` to that test's `switch`.

- [ ] **Step 2: Run the tests to verify they fail**

Run from `ui/`: `pnpm test`
Expected: FAIL with `Failed to resolve import "./AnnotationsEditor"` and `formatTimestamp is not a function`.

- [ ] **Step 3: Implement the API, labels, format helper, and editor**

Add to `ui/src/api.ts`. Imports go with the others; the members go inside `api`:

```ts
import type { BulkEditDto } from "./bindings/BulkEditDto";
import type { BulkOperationDto } from "./bindings/BulkOperationDto";
import type { KeywordDto } from "./bindings/KeywordDto";
import type { RuleKindDto } from "./bindings/RuleKindDto";
import type { TagEditsDto } from "./bindings/TagEditsDto";

export const KEYWORD_PAGE = 500;
```

```ts
  setDescription: (id: string, description: string) =>
    invoke<null>("set_description", { id, description }),
  revertDescription: (id: string) => invoke<null>("revert_description", { id }),
  editTags: (id: string, edits: TagEditsDto) => invoke<null>("edit_asset_tags", { id, edits }),
  setCategories: (id: string, categories: string[]) =>
    invoke<null>("edit_asset_categories", { id, categories }),
  bulkEdit: (ids: string[], operation: BulkOperationDto) =>
    invoke<BulkEditDto>("bulk_edit", { ids, operation }),
  undoBulkEdit: () => invoke<number>("undo_bulk_edit"),
  latestBulkEdit: () => invoke<BulkEditDto | null>("latest_bulk_edit"),
  keywords: (query: string) => invoke<KeywordDto[]>("list_keywords", { query, limit: KEYWORD_PAGE }),
  categories: () => invoke<string[]>("list_categories"),
  ruleImpact: (kind: RuleKindDto, source: string, target: string | null) =>
    invoke<number>("preview_rule_impact", { kind, source, target }),
  createRule: (kind: RuleKindDto, source: string, target: string | null) =>
    invoke<string>("create_vocabulary_rule", { kind, source, target }),
  deleteRule: (id: string) => invoke<boolean>("delete_vocabulary_rule", { id }),
```

Append to `ui/src/format.ts`:

```ts
/** A stored UTC timestamp in the user's locale; unparsable input is shown as-is. */
export function formatTimestamp(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : date.toLocaleString();
}
```

Create `ui/src/labels.ts`:

```ts
// Display labels only; which tags exist and why is decided in Rust.
import type { HiddenReasonDto } from "./bindings/HiddenReasonDto";
import type { RuleDto } from "./bindings/RuleDto";
import type { TagOriginDto } from "./bindings/TagOriginDto";

export const ORIGIN_LABELS: Record<TagOriginDto, string> = {
  lightroom: "Lightroom",
  ai: "AI",
  user: "You",
};

export const HIDDEN_LABELS: Record<HiddenReasonDto, string> = {
  removed: "removed",
  blocked: "blocked by a tag rule",
  hiddenByRule: "hidden by a tag rule",
};

/** How a rule reads on the row of `keyword`. */
export function describeRule(rule: RuleDto, keyword: string): string {
  if (rule.kind === "block") return "Blocked in AI tags";
  if (rule.kind === "hide") return "Hidden in Mochi";
  return rule.source === keyword ? `Renamed to ${rule.target ?? ""}` : `Merged from ${rule.source}`;
}
```

Create `ui/src/views/AnnotationsEditor.tsx`:

```tsx
import { useEffect, useState, type FormEvent, type KeyboardEvent } from "react";

import { api, errorMessage } from "../api";
import type { AnnotationsDto } from "../bindings/AnnotationsDto";
import type { TagDto } from "../bindings/TagDto";
import { formatTimestamp } from "../format";
import { HIDDEN_LABELS, ORIGIN_LABELS } from "../labels";

const NO_EDITS = { add: [], remove: [], restore: [] };

/** Description, tags, and categories of one image. Every change is one command. */
export function AnnotationsEditor({
  assetId,
  annotations,
  onChanged,
}: {
  assetId: string;
  annotations: AnnotationsDto;
  onChanged: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [newTag, setNewTag] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [categories, setCategories] = useState<string[]>([]);
  const [suggestions, setSuggestions] = useState<string[]>([]);

  useEffect(() => {
    let active = true;
    api.categories().then(
      (values) => active && setCategories(values),
      () => undefined,
    );
    return () => {
      active = false;
    };
  }, []);

  const run = (action: Promise<unknown>) => {
    setError(null);
    action.then(onChanged, (reason: unknown) => setError(errorMessage(reason)));
  };

  const startEditing = () => {
    setDraft(annotations.description ?? "");
    setEditing(true);
  };
  const finishEditing = () => {
    setEditing(false);
    if (draft.trim() !== (annotations.description ?? "")) run(api.setDescription(assetId, draft));
  };
  const onDescriptionKey = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Escape") setEditing(false);
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) event.currentTarget.blur();
  };

  const addTag = (event: FormEvent) => {
    event.preventDefault();
    const value = newTag.trim();
    if (value === "") return;
    setNewTag("");
    run(api.editTags(assetId, { ...NO_EDITS, add: [value] }));
  };
  const removeTag = (tag: TagDto) => run(api.editTags(assetId, { ...NO_EDITS, remove: [tag.normalized] }));
  const restoreTag = (normalized: string) =>
    run(api.editTags(assetId, { ...NO_EDITS, restore: [normalized] }));
  const loadSuggestions = () => {
    if (suggestions.length > 0) return;
    api.keywords("").then(
      (keywords) => setSuggestions(keywords.map((keyword) => keyword.display)),
      () => undefined,
    );
  };

  const toggleCategory = (category: string) => {
    const next = annotations.categories.includes(category)
      ? annotations.categories.filter((value) => value !== category)
      : [...annotations.categories, category];
    run(api.setCategories(assetId, next));
  };

  const badge = annotations.descriptionEdited ? "Edited" : annotations.analysis !== null ? "AI" : null;

  return (
    <section className="annotations" aria-label="Description and tags">
      {error !== null && (
        <p className="notice" role="alert">
          {error}
        </p>
      )}
      <div className="section-header">
        <h3>Description</h3>
        {badge !== null && <span className="badge">{badge}</span>}
      </div>
      {editing ? (
        <textarea
          aria-label="Description"
          className="description-editor"
          value={draft}
          maxLength={2000}
          rows={3}
          autoFocus
          onChange={(event) => setDraft(event.target.value)}
          onBlur={finishEditing}
          onKeyDown={onDescriptionKey}
        />
      ) : (
        <>
          <p className="description">
            {annotations.description ?? <span className="muted">No description yet.</span>}
          </p>
          <div className="actions">
            <button type="button" onClick={startEditing}>
              Edit description
            </button>
            {annotations.descriptionEdited && annotations.analysis !== null && (
              <button type="button" onClick={() => run(api.revertDescription(assetId))}>
                Revert to AI
              </button>
            )}
          </div>
        </>
      )}

      <h3>Tags</h3>
      <ul className="chips" aria-label="Tags">
        {annotations.tags.map((tag) => (
          <li key={tag.normalized} className="chip">
            <span>{tag.display}</span>
            {tag.origins.map((origin) => (
              <span key={origin} className={`origin origin-${origin}`}>
                {ORIGIN_LABELS[origin]}
              </span>
            ))}
            <button type="button" aria-label={`Remove ${tag.display}`} onClick={() => removeTag(tag)}>
              ×
            </button>
          </li>
        ))}
      </ul>
      <form className="tag-form" onSubmit={addTag}>
        <input
          aria-label="Add a tag"
          role="combobox"
          list="tag-suggestions"
          placeholder="Add a tag"
          maxLength={64}
          value={newTag}
          onFocus={loadSuggestions}
          onChange={(event) => setNewTag(event.target.value)}
        />
        <datalist id="tag-suggestions">
          {suggestions.map((suggestion) => (
            <option key={suggestion} value={suggestion} />
          ))}
        </datalist>
      </form>
      {annotations.hidden.length > 0 && (
        <button
          type="button"
          className="link"
          aria-expanded={showHidden}
          onClick={() => setShowHidden((value) => !value)}
        >
          {showHidden ? "Hide removed tags" : `Show hidden (${annotations.hidden.length})`}
        </button>
      )}
      {showHidden && (
        <ul className="chips hidden-tags" aria-label="Hidden tags">
          {annotations.hidden.map((tag) => (
            <li key={`${tag.origin}:${tag.normalized}`} className="chip muted">
              <span>{tag.display}</span>
              <span className="origin">
                {ORIGIN_LABELS[tag.origin]} · {HIDDEN_LABELS[tag.reason]}
              </span>
              {tag.reason === "removed" && (
                <button
                  type="button"
                  aria-label={`Restore ${tag.display}`}
                  onClick={() => restoreTag(tag.normalized)}
                >
                  Restore
                </button>
              )}
            </li>
          ))}
        </ul>
      )}

      <h3>Categories</h3>
      <div className="category-toggles" role="group" aria-label="Categories">
        {categories.map((category) => {
          const on = annotations.categories.includes(category);
          return (
            <button
              key={category}
              type="button"
              className={on ? "toggle on" : "toggle"}
              aria-pressed={on}
              onClick={() => toggleCategory(category)}
            >
              {category}
            </button>
          );
        })}
      </div>
      {annotations.analysis !== null && (
        <p className="muted analysis-info">
          Analyzed by {annotations.analysis.model} ({annotations.analysis.promptVersion}) ·{" "}
          {formatTimestamp(annotations.analysis.completedAt)}
        </p>
      )}
    </section>
  );
}
```

In `ui/src/views/AssetPanel.tsx`:
- Add `const [refresh, setRefresh] = useState(0);`.
- Add `refresh` to the load effect's dependency array: `[assetId, version, refresh]`.
- Render the editor directly after the `panel-image` div:

```tsx
          <AnnotationsEditor
            key={asset.id}
            assetId={asset.id}
            annotations={asset.annotations}
            onChanged={() => setRefresh((value) => value + 1)}
          />
```

Import it with `import { AnnotationsEditor } from "./AnnotationsEditor";`.

Append to `ui/src/styles.css`:

```css
.annotations h3 { margin: 16px 0 6px; }
.section-header { display: flex; align-items: center; gap: 8px; }
.section-header h3 { margin-bottom: 6px; }
.description { margin: 0 0 6px; white-space: pre-wrap; }
.description-editor { width: 100%; font: inherit; }
.actions { display: flex; gap: 6px; flex-wrap: wrap; }
.chips { list-style: none; padding: 0; margin: 0 0 6px; display: flex; flex-wrap: wrap; gap: 6px; }
.chip { display: inline-flex; align-items: center; gap: 4px; padding: 2px 4px 2px 8px; border: 1px solid #3a3e45; border-radius: 999px; }
.chip button { padding: 0 6px; border: none; background: none; }
.origin { font-size: 0.75em; opacity: 0.75; }
.origin-lightroom { color: #7fb3ff; }
.origin-ai { color: var(--accent); }
.origin-user { color: #8fd694; }
.tag-form input { width: 100%; }
.link { border: none; background: none; padding: 0; text-decoration: underline; }
.category-toggles { display: flex; flex-wrap: wrap; gap: 4px; }
.toggle.on { border-color: var(--accent); color: var(--accent); }
.analysis-info { font-size: 0.85em; }
```

- [ ] **Step 4: Run the UI checks**

Run from `ui/`: `pnpm lint && pnpm typecheck && pnpm test && pnpm build`
Expected: all pass.

- [ ] **Step 5: Commit**

```bash
git add ui/src
git commit -m "feat(ui): edit descriptions, tags, and categories in the detail panel

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 12: Multi-select and the bulk bar

**Files:**
- Create: `ui/src/views/BulkBar.tsx`, `ui/src/views/BulkBar.test.tsx`
- Modify: `ui/src/views/LibraryView.tsx`, `ui/src/App.test.tsx`, `ui/src/styles.css`

**Interfaces:**
- Consumes: `api.bulkEdit`, `api.undoBulkEdit`, `api.latestBulkEdit`, `api.categories`, and `plural`.
- Produces: `<BulkBar ids version onClear onApplied />`. `LibraryView` gains `checked: string[]` state and per-tile checkboxes labelled `Select <name>`.

- [ ] **Step 1: Write the failing tests**

Create `ui/src/views/BulkBar.test.tsx`:

```tsx
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { BulkEditDto } from "../bindings/BulkEditDto";
import { BulkBar } from "./BulkBar";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));

const applied: BulkEditDto = {
  batchId: "b1",
  operation: { op: "addTags", values: ["trip"] },
  assets: 2,
  applied: 2,
  skipped: 0,
  state: "applied",
};

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation((command: string) => {
    if (command === "list_categories") return Promise.resolve(["animals", "travel"]);
    if (command === "latest_bulk_edit") return Promise.resolve(null);
    if (command === "bulk_edit") return Promise.resolve(applied);
    if (command === "undo_bulk_edit") return Promise.resolve(2);
    return Promise.reject(new Error(command));
  });
});

it("confirms before applying tags to the selection", async () => {
  const onApplied = vi.fn();
  render(<BulkBar ids={["a1", "a2"]} version={0} onClear={() => undefined} onApplied={onApplied} />);
  expect(screen.getByRole("button", { name: "Undo last bulk edit" })).toBeDisabled();
  await userEvent.type(screen.getByRole("textbox", { name: "Tags for selected images" }), "trip, Iceland");
  await userEvent.click(screen.getByRole("button", { name: "Add tags" }));
  expect(screen.getByRole("alertdialog")).toHaveTextContent("Add trip, Iceland on 2 images?");
  expect(invoke).not.toHaveBeenCalledWith("bulk_edit", expect.anything());
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(invoke).toHaveBeenCalledWith("bulk_edit", {
    ids: ["a1", "a2"],
    operation: { op: "addTags", values: ["trip", "Iceland"] },
  });
  expect(await screen.findByRole("status")).toHaveTextContent("Updated 2 images");
  expect(onApplied).toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Undo last bulk edit" }));
  expect(invoke).toHaveBeenCalledWith("undo_bulk_edit", undefined);
});

it("clears description edits after confirmation", async () => {
  render(<BulkBar ids={["a1"]} version={0} onClear={() => undefined} onApplied={() => undefined} />);
  await userEvent.click(screen.getByRole("button", { name: "Clear description edits" }));
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(invoke).toHaveBeenCalledWith("bulk_edit", { ids: ["a1"], operation: { op: "clearDescriptions" } });
});
```

Append this test to `ui/src/App.test.tsx`:

```tsx
it("checking tiles shows the bulk bar", async () => {
  const tile = (id: string, name: string) => ({
    id, name, displayPath: name, fileCopies: 1, online: true, preview: "pending" as const,
  });
  invoke.mockImplementation((command: string) => {
    switch (command) {
      case "get_dashboard":
        return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2, fileCopies: 2 }));
      case "list_assets":
        return Promise.resolve({ assets: [tile("a1", "A.CR3"), tile("a2", "B.CR3")], next: null });
      case "list_categories":
        return Promise.resolve([]);
      case "latest_bulk_edit":
        return Promise.resolve(null);
      default:
        return Promise.reject(new Error(command));
    }
  });
  render(<App />);
  await userEvent.click(await screen.findByRole("checkbox", { name: "Select A.CR3" }));
  await userEvent.click(screen.getByRole("checkbox", { name: "Select B.CR3" }));
  expect(screen.getByRole("region", { name: "Bulk edit" })).toHaveTextContent("2 images selected");
  await userEvent.click(screen.getByRole("button", { name: "Clear selection" }));
  expect(screen.queryByRole("region", { name: "Bulk edit" })).not.toBeInTheDocument();
});
```

- [ ] **Step 2: Run the tests to verify they fail**

Run from `ui/`: `pnpm test`
Expected: FAIL with `Failed to resolve import "./BulkBar"`, and in App.test, `Unable to find role "checkbox"`.

- [ ] **Step 3: Implement the bulk bar and selection**

Create `ui/src/views/BulkBar.tsx`:

```tsx
import { useEffect, useState } from "react";

import { api, errorMessage } from "../api";
import type { BulkEditDto } from "../bindings/BulkEditDto";
import type { BulkOperationDto } from "../bindings/BulkOperationDto";
import { plural } from "../format";

type Proposal = { label: string; operation: BulkOperationDto };

function describe(result: BulkEditDto): string {
  if (result.state === "pending") return `Applying to ${plural(result.assets, "image")}…`;
  const changed = plural(result.applied - result.skipped, "image");
  return result.skipped > 0
    ? `Updated ${changed}; skipped ${plural(result.skipped, "image")} that would have had too many or no categories.`
    : `Updated ${changed}.`;
}

/** Bulk actions for the checked images; every action is confirmed first. */
export function BulkBar({
  ids,
  version,
  onClear,
  onApplied,
}: {
  ids: string[];
  version: unknown;
  onClear: () => void;
  onApplied: () => void;
}) {
  const [tags, setTags] = useState("");
  const [category, setCategory] = useState("");
  const [categories, setCategories] = useState<string[]>([]);
  const [proposal, setProposal] = useState<Proposal | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [latest, setLatest] = useState<BulkEditDto | null>(null);

  useEffect(() => {
    let active = true;
    api.categories().then((values) => active && setCategories(values), () => undefined);
    return () => {
      active = false;
    };
  }, []);
  useEffect(() => {
    let active = true;
    api.latestBulkEdit().then((value) => active && setLatest(value), () => undefined);
    return () => {
      active = false;
    };
  }, [version]);

  const tagList = tags.split(",").map((tag) => tag.trim()).filter((tag) => tag !== "");
  const apply = () => {
    if (proposal === null) return;
    const { operation } = proposal;
    setProposal(null);
    api.bulkEdit(ids, operation).then(
      (result) => {
        setLatest(result);
        setStatus(describe(result));
        onApplied();
      },
      (reason: unknown) => setStatus(errorMessage(reason)),
    );
  };
  const undo = () => {
    api.undoBulkEdit().then(
      (count) => {
        setLatest(null);
        setStatus(`Undid the last bulk edit on ${plural(count, "image")}.`);
        onApplied();
      },
      (reason: unknown) => setStatus(errorMessage(reason)),
    );
  };

  return (
    <div className="bulk-bar" role="region" aria-label="Bulk edit">
      <strong>{plural(ids.length, "image")} selected</strong>
      <input
        aria-label="Tags for selected images"
        placeholder="tag, another tag"
        value={tags}
        onChange={(event) => setTags(event.target.value)}
      />
      <button
        type="button"
        disabled={tagList.length === 0}
        onClick={() => setProposal({ label: `Add ${tagList.join(", ")}`, operation: { op: "addTags", values: tagList } })}
      >
        Add tags
      </button>
      <button
        type="button"
        disabled={tagList.length === 0}
        onClick={() =>
          setProposal({ label: `Remove ${tagList.join(", ")}`, operation: { op: "removeTags", values: tagList } })
        }
      >
        Remove tags
      </button>
      <select
        aria-label="Category for selected images"
        value={category}
        onChange={(event) => setCategory(event.target.value)}
      >
        <option value="">Category…</option>
        {categories.map((value) => (
          <option key={value} value={value}>
            {value}
          </option>
        ))}
      </select>
      <button
        type="button"
        disabled={category === ""}
        onClick={() =>
          setProposal({ label: `Add category ${category}`, operation: { op: "addCategories", values: [category] } })
        }
      >
        Add category
      </button>
      <button
        type="button"
        disabled={category === ""}
        onClick={() =>
          setProposal({
            label: `Remove category ${category}`,
            operation: { op: "removeCategories", values: [category] },
          })
        }
      >
        Remove category
      </button>
      <button
        type="button"
        onClick={() => setProposal({ label: "Clear edited descriptions", operation: { op: "clearDescriptions" } })}
      >
        Clear description edits
      </button>
      <button type="button" disabled={latest?.state !== "applied"} onClick={undo}>
        Undo last bulk edit
      </button>
      <button type="button" onClick={onClear}>
        Clear selection
      </button>
      {proposal !== null && (
        <div className="confirm" role="alertdialog" aria-label="Confirm bulk edit">
          <span>
            {proposal.label} on {plural(ids.length, "image")}?
          </span>
          <button type="button" className="primary" onClick={apply}>
            Apply
          </button>
          <button type="button" onClick={() => setProposal(null)}>
            Cancel
          </button>
        </div>
      )}
      {status !== null && (
        <p className="muted" role="status">
          {status}
        </p>
      )}
    </div>
  );
}
```

In `ui/src/views/LibraryView.tsx`:
- Change `Tile` to accept `checked: boolean` and `onToggle: () => void`, and to render inside a wrapper. The button keeps its `title` so the existing App test still finds it:

```tsx
function Tile({
  asset,
  selected,
  checked,
  onSelect,
  onToggle,
}: {
  asset: AssetTileDto;
  selected: boolean;
  checked: boolean;
  onSelect: () => void;
  onToggle: () => void;
}) {
  return (
    <div className={checked ? "tile-wrap checked" : "tile-wrap"}>
      <input
        type="checkbox"
        className="tile-check"
        aria-label={`Select ${asset.name}`}
        checked={checked}
        onChange={onToggle}
      />
      <button
        type="button"
        className={selected ? "tile selected" : "tile"}
        onClick={onSelect}
        title={asset.displayPath}
      >
        {/* existing tile-image and tile-caption markup, unchanged */}
      </button>
    </div>
  );
}
```

  Move the existing `tile-image` and `tile-caption` children into the button without changes.
- In `LibraryView`, add `const [checked, setChecked] = useState<string[]>([]);` and:

```tsx
  const toggle = (id: string) =>
    setChecked((current) =>
      current.includes(id) ? current.filter((value) => value !== id) : [...current, id],
    );
```

- Render each tile with `checked={checked.includes(asset.id)}` and `onToggle={() => toggle(asset.id)}`.
- Add a counter so the open detail panel re-reads after a bulk edit. Inline edits do not change the dashboard, so `library-changed` alone would not refresh it. Memoize the combined version, because a new array on every render would re-run the panel's load effect in a loop:

```tsx
  const [bulkVersion, setBulkVersion] = useState(0);
  const panelVersion = useMemo(() => [dashboard, bulkVersion], [dashboard, bulkVersion]);
```

- Directly after the `page-header` element, render:

```tsx
        {checked.length > 0 && (
          <BulkBar
            ids={checked}
            version={panelVersion}
            onClear={() => setChecked([])}
            onApplied={() => setBulkVersion((value) => value + 1)}
          />
        )}
```

- Pass `version={panelVersion}` to `AssetPanel` instead of `version={dashboard}`, and import `BulkBar`. `useMemo` is already imported.

Append to `ui/src/styles.css`:

```css
.tile-wrap { position: relative; }
.tile-check { position: absolute; top: 6px; left: 6px; z-index: 1; }
.tile-wrap.checked .tile { outline: 2px solid var(--accent); }
.bulk-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 8px 0; }
.confirm { display: flex; align-items: center; gap: 6px; width: 100%; }
```

- [ ] **Step 4: Run the UI checks**

Run from `ui/`: `pnpm lint && pnpm typecheck && pnpm test && pnpm build`
Expected: all pass.

- [ ] **Step 5: Commit**

```bash
git add ui/src
git commit -m "feat(ui): select images and apply confirmed bulk edits with undo

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 13: The Tags screen

**Files:**
- Create: `ui/src/views/TagsView.tsx`, `ui/src/views/TagsView.test.tsx`
- Modify: `ui/src/App.tsx`, `ui/src/styles.css`

**Interfaces:**
- Consumes: `api.keywords`, `api.ruleImpact`, `api.createRule`, `api.deleteRule`, `ORIGIN_LABELS`, and `describeRule`.
- Produces: `<TagsView />` and a "Tags" navigation section.

- [ ] **Step 1: Write the failing tests**

Create `ui/src/views/TagsView.test.tsx`:

```tsx
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { KeywordDto } from "../bindings/KeywordDto";
import { TagsView } from "./TagsView";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));

function rowOf(element: HTMLElement): HTMLElement {
  const row = element.closest("tr");
  if (row === null) throw new Error("not inside a table row");
  return row;
}

const keywords: KeywordDto[] = [
  { normalized: "dog", display: "dog", images: 12, origins: ["ai"], rules: [] },
  { normalized: "iceland", display: "Iceland", images: 4, origins: ["lightroom"], rules: [] },
  {
    normalized: "pup",
    display: "pup",
    images: 0,
    origins: [],
    rules: [{ id: "r1", kind: "map", source: "pup", target: "dog" }],
  },
];

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation((command: string) => {
    if (command === "list_keywords") return Promise.resolve(keywords);
    if (command === "preview_rule_impact") return Promise.resolve(12);
    if (command === "create_vocabulary_rule") return Promise.resolve("r2");
    if (command === "delete_vocabulary_rule") return Promise.resolve(true);
    return Promise.reject(new Error(command));
  });
});

it("previews the impact of a rename before creating the rule", async () => {
  render(<TagsView />);
  const row = rowOf(await screen.findByText("dog"));
  await userEvent.click(within(row).getByRole("button", { name: "Rename" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Rename dog to" }), "Dogs{Enter}");
  expect(invoke).toHaveBeenCalledWith("preview_rule_impact", { kind: "map", source: "dog", target: "Dogs" });
  expect(await screen.findByRole("alertdialog")).toHaveTextContent("Rename dog to Dogs: 12 images change.");
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(invoke).toHaveBeenCalledWith("create_vocabulary_rule", { kind: "map", source: "dog", target: "Dogs" });
});

it("offers block for AI tags, hide for Lightroom keywords, and removes rules", async () => {
  render(<TagsView />);
  const dog = rowOf(await screen.findByText("dog"));
  expect(within(dog).getByRole("button", { name: "Block" })).toBeInTheDocument();
  expect(within(dog).queryByRole("button", { name: "Hide" })).not.toBeInTheDocument();
  const iceland = rowOf(screen.getByText("Iceland"));
  expect(within(iceland).getByRole("button", { name: "Hide" })).toBeInTheDocument();
  expect(within(iceland).queryByRole("button", { name: "Rename" })).not.toBeInTheDocument();
  const pup = rowOf(screen.getByText("pup"));
  expect(pup).toHaveTextContent("Renamed to dog");
  await userEvent.click(within(pup).getByRole("button", { name: "Remove rule" }));
  expect(invoke).toHaveBeenCalledWith("delete_vocabulary_rule", { id: "r1" });
});

it("merges selected tags into a target", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "list_keywords")
      return Promise.resolve([
        { normalized: "pup", display: "pup", images: 2, origins: ["ai"], rules: [] },
        { normalized: "puppy", display: "puppy", images: 3, origins: ["user"], rules: [] },
      ]);
    if (command === "preview_rule_impact") return Promise.resolve(2);
    return Promise.resolve("r");
  });
  render(<TagsView />);
  await userEvent.click(await screen.findByRole("checkbox", { name: "Select pup for merge" }));
  await userEvent.click(screen.getByRole("checkbox", { name: "Select puppy for merge" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Merge selected into" }), "dog");
  await userEvent.click(screen.getByRole("button", { name: "Merge" }));
  expect(await screen.findByRole("alertdialog")).toHaveTextContent("up to 4 images change");
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(invoke).toHaveBeenCalledWith("create_vocabulary_rule", { kind: "map", source: "pup", target: "dog" });
  expect(invoke).toHaveBeenCalledWith("create_vocabulary_rule", { kind: "map", source: "puppy", target: "dog" });
});
```

- [ ] **Step 2: Run the tests to verify they fail**

Run from `ui/`: `pnpm test TagsView`
Expected: FAIL with `Failed to resolve import "./TagsView"`.

- [ ] **Step 3: Implement the Tags screen**

Create `ui/src/views/TagsView.tsx`:

```tsx
import { useEffect, useState, type FormEvent } from "react";

import { api, errorMessage } from "../api";
import type { KeywordDto } from "../bindings/KeywordDto";
import type { RuleDto } from "../bindings/RuleDto";
import type { RuleKindDto } from "../bindings/RuleKindDto";
import { plural } from "../format";
import { ORIGIN_LABELS, describeRule } from "../labels";

type ProposedRule = { kind: RuleKindDto; source: string; target: string | null };
type Proposal = { title: string; rules: ProposedRule[]; images: number };

const isMochiTag = (keyword: KeywordDto) =>
  keyword.origins.includes("ai") || keyword.origins.includes("user");

/** The library-wide tag vocabulary: rename, merge, block, and hide. */
export function TagsView() {
  const [query, setQuery] = useState("");
  const [keywords, setKeywords] = useState<KeywordDto[]>([]);
  const [version, setVersion] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [renameTo, setRenameTo] = useState("");
  const [merge, setMerge] = useState<string[]>([]);
  const [mergeInto, setMergeInto] = useState("");
  const [proposal, setProposal] = useState<Proposal | null>(null);

  useEffect(() => {
    let active = true;
    const timer = setTimeout(() => {
      api.keywords(query).then(
        (values) => active && setKeywords(values),
        (reason: unknown) => active && setError(errorMessage(reason)),
      );
    }, 200);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [query, version]);

  const propose = (title: string, rules: ProposedRule[]) => {
    setError(null);
    Promise.all(rules.map((rule) => api.ruleImpact(rule.kind, rule.source, rule.target))).then(
      (counts) => setProposal({ title, rules, images: counts.reduce((sum, count) => sum + count, 0) }),
      (reason: unknown) => setError(errorMessage(reason)),
    );
  };

  const apply = async () => {
    if (proposal === null) return;
    const { rules } = proposal;
    setProposal(null);
    try {
      for (const rule of rules) await api.createRule(rule.kind, rule.source, rule.target);
      setMerge([]);
      setMergeInto("");
    } catch (reason: unknown) {
      setError(errorMessage(reason));
    }
    setVersion((value) => value + 1);
  };

  const removeRule = (rule: RuleDto) => {
    api.deleteRule(rule.id).then(
      () => setVersion((value) => value + 1),
      (reason: unknown) => setError(errorMessage(reason)),
    );
  };

  const submitRename = (event: FormEvent, source: string) => {
    event.preventDefault();
    const target = renameTo.trim();
    if (target === "") return;
    setRenaming(null);
    propose(`Rename ${source} to ${target}`, [{ kind: "map", source, target }]);
  };

  const submitMerge = () => {
    const target = mergeInto.trim();
    if (target === "" || merge.length === 0) return;
    propose(
      `Merge ${merge.join(", ")} into ${target}`,
      merge.map((source) => ({ kind: "map", source, target })),
    );
  };

  const summary = (current: Proposal) =>
    current.rules.length > 1
      ? `${current.title}: up to ${plural(current.images, "image")} change.`
      : `${current.title}: ${plural(current.images, "image")} change.`;

  return (
    <div className="tags-view">
      <header className="page-header">
        <h1>Tags</h1>
        <input
          aria-label="Search tags"
          placeholder="Search tags"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </header>
      {error !== null && (
        <p className="notice" role="alert">
          {error}
        </p>
      )}
      {merge.length > 0 && (
        <div className="merge-bar">
          <span>{plural(merge.length, "tag")} selected</span>
          <input
            aria-label="Merge selected into"
            placeholder="Target tag"
            value={mergeInto}
            onChange={(event) => setMergeInto(event.target.value)}
          />
          <button type="button" disabled={mergeInto.trim() === ""} onClick={submitMerge}>
            Merge
          </button>
        </div>
      )}
      {proposal !== null && (
        <div className="confirm" role="alertdialog" aria-label="Confirm tag rule">
          <span>{summary(proposal)}</span>
          <button type="button" className="primary" onClick={() => void apply()}>
            Apply
          </button>
          <button type="button" onClick={() => setProposal(null)}>
            Cancel
          </button>
        </div>
      )}
      <table className="tags-table">
        <thead>
          <tr>
            <th scope="col">
              <span className="sr-only">Merge</span>
            </th>
            <th scope="col">Tag</th>
            <th scope="col">Images</th>
            <th scope="col">Source</th>
            <th scope="col">Rules</th>
            <th scope="col">Actions</th>
          </tr>
        </thead>
        <tbody>
          {keywords.map((keyword) => (
            <tr key={keyword.normalized}>
              <td>
                {isMochiTag(keyword) && (
                  <input
                    type="checkbox"
                    aria-label={`Select ${keyword.display} for merge`}
                    checked={merge.includes(keyword.normalized)}
                    onChange={() =>
                      setMerge((current) =>
                        current.includes(keyword.normalized)
                          ? current.filter((value) => value !== keyword.normalized)
                          : [...current, keyword.normalized],
                      )
                    }
                  />
                )}
              </td>
              <td>{keyword.display}</td>
              <td>{keyword.images}</td>
              <td>{keyword.origins.map((origin) => ORIGIN_LABELS[origin]).join(", ")}</td>
              <td>
                {keyword.rules.map((rule) => (
                  <span key={rule.id} className="rule">
                    {describeRule(rule, keyword.normalized)}{" "}
                    <button type="button" onClick={() => removeRule(rule)}>
                      Remove rule
                    </button>
                  </span>
                ))}
              </td>
              <td className="actions">
                {renaming === keyword.normalized ? (
                  <form onSubmit={(event) => submitRename(event, keyword.normalized)}>
                    <input
                      aria-label={`Rename ${keyword.display} to`}
                      value={renameTo}
                      autoFocus
                      onChange={(event) => setRenameTo(event.target.value)}
                    />
                  </form>
                ) : (
                  isMochiTag(keyword) && (
                    <button
                      type="button"
                      onClick={() => {
                        setRenaming(keyword.normalized);
                        setRenameTo("");
                      }}
                    >
                      Rename
                    </button>
                  )
                )}
                {keyword.origins.includes("ai") && (
                  <button
                    type="button"
                    onClick={() =>
                      propose(`Block ${keyword.display} in AI tags`, [
                        { kind: "block", source: keyword.normalized, target: null },
                      ])
                    }
                  >
                    Block
                  </button>
                )}
                {keyword.origins.includes("lightroom") && (
                  <button
                    type="button"
                    onClick={() =>
                      propose(`Hide Lightroom keyword ${keyword.display}`, [
                        { kind: "hide", source: keyword.normalized, target: null },
                      ])
                    }
                  >
                    Hide
                  </button>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
```

In `ui/src/App.tsx`:
- Extend `type Section` with `"tags"`.
- Add `{ id: "tags", label: "Tags" }` to `SECTIONS` after Library.
- Render `{active === "tags" && <TagsView />}`.
- Import `TagsView`.

Append to `ui/src/styles.css`:

```css
.tags-view { padding: 0 16px; overflow: auto; }
.tags-table { width: 100%; border-collapse: collapse; }
.tags-table th, .tags-table td { text-align: left; padding: 6px 8px; border-bottom: 1px solid #2e3137; }
.merge-bar { display: flex; align-items: center; gap: 6px; padding: 8px 0; }
.rule { display: inline-flex; gap: 4px; align-items: center; margin-right: 8px; }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); }
```

- [ ] **Step 4: Run the UI checks**

Run from `ui/`: `pnpm lint && pnpm typecheck && pnpm test && pnpm build`
Expected: all pass.

- [ ] **Step 5: Commit**

```bash
git add ui/src
git commit -m "feat(ui): add the Tags screen for rename, merge, block, and hide

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```

---

### Task 14: Documentation and full verification

**Files:**
- Modify: `docs/status.md`, `docs/implementation-plan.md` (§2.4 command list), `docs/decisions/0007-editable-analysis-results.md`

- [ ] **Step 1: Record the implementation decisions**

Append to `docs/decisions/0007-editable-analysis-results.md`:

```markdown
## Implementation notes (phase 1)

- Migration 0008 adds the edit layer, vocabulary rules, the derived `asset_keywords`/`asset_categories` projection, `analyses` with `analysis_tags`, `location_keywords`, a `projection_dirty` set, and single-level bulk-edit undo tables.
- Per-image edits, analyses, and newly registered locations rebuild the projection and `search_documents` in their own transaction.
- Vocabulary rules mark affected assets in `projection_dirty`. A `search_projection` job drains the set in batches of 500. At most one drain is queued, and a new one is queued while another runs, so no mark is lost. Startup queues a drain if a crash left work behind.
- Bulk edits over more than 500 images use the same job kind with an `apply_bulk_edit` payload. Each chunk of 500 is one transaction. Undo is refused while a bulk edit is still applying.
- Deferred: writing analyses from inference, filling `location_keywords` from XMP, analysis actions and scopes (§7.4), the XMP write ledger (§4.2), and library filters.
```

In `docs/implementation-plan.md` §2.4, add `latest_bulk_edit` and `list_categories` to the command list after `delete_vocabulary_rule`.

In `docs/status.md`, update the "4. Application integration" row: "Editing phase 1 (per-image and bulk edits, Tags screen, projection into search) is implemented; analysis writes, XMP keyword import, and analysis actions remain." Update the `mochi-db` and `mochi-app` rows in the crate table to mention annotations, and update the verification section with the new test counts from Step 2.

- [ ] **Step 2: Run the full verification**

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cd ui && pnpm lint && pnpm typecheck && pnpm test && pnpm build
```

Expected: every command succeeds. Record the Rust and UI test counts in `docs/status.md`. If a native Windows shell is available, also run `scripts/test-windows.ps1`, and record the result or that it was not run.

- [ ] **Step 3: Commit**

```bash
git add docs/status.md docs/implementation-plan.md docs/decisions/0007-editable-analysis-results.md
git commit -m "docs: record editable annotations phase 1

Co-Authored-By: Claude Opus 5.5 (1M context) <noreply@anthropic.com>"
```
