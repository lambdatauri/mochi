# ADR 0008: Groups, library facets, settings, and analysis pause

Status: accepted.

## Context

The owner asked for a Settings screen (model, CPU/GPU backend, theme), an Activity screen that can pause and stop categorization, user-created groups of images, and dynamic metadata filters in the Library. The plan had no groups, no date or camera filters, no theme, and left the scope of `pause_processing` undefined.

## Decision

- **Groups.** A group is a named collection of logical assets (`content_assets.id`), so duplicates count once. Manual group tags reuse the `keywords` vocabulary but stay on the group: they never enter `asset_keywords`, `search_documents`, or XMP, and never override per-image edits. Inherited tags are derived at read time as the distinct effective tags of members, excluding hidden tags and tags already set on the group, with member counts. Group names are unique case-insensitively. Groups are an analysis scope.
- **Facets.** Library filters are one Rust-resolved `LibraryFilter` combining full-text query, capture year/month, camera model, lens, ISO/aperture/focal-length buckets, tags, categories, and group. Values are OR-ed within a facet and AND-ed across facets; each facet's counts apply every other active facet. Capture dates use the camera clock without a time zone (ADR 0006). Browsing, search, and filters share the `(discovered_at, id)` keyset.
- **Settings.** A `settings` key/value table stores theme (`system`, `light`, `dark`), preferred backend, active model profile, and analysis pause state.
- **Backend recommendation.** Rust recommends CUDA only when an NVIDIA device matches a supported row, meets its minimums, and verified CUDA and CPU runtimes are installed; otherwise CPU. Rates are labelled measured (from `capability_probes`) or reference (ADR 0004). The UI never computes the recommendation.
- **Pause scope.** `pause_analysis` pauses only the `ai_analysis` pool; the running image finishes. `cancel_analysis` cancels queued jobs and keeps completed results; the image in progress finishes and its result is kept, because `llama-server` requests cannot be interrupted without killing the runtime.

## Consequences

- Migration 0009 adds settings, model profile records (native path keys, since the model stays where the user keeps it) and runtime records (cache-relative, with each file's SHA-256 for re-verification before launch), groups, the analysis job origin, and the source analysis mode promised by ADR 0005.
- The job runner gains a per-kind pause gate and per-job cancellation.
- Pushing group tags to member images would need a new projection layer and precedence rules; it is out of scope.
