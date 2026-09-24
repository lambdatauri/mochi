# ADR 0005: User-scoped AI analysis

Status: accepted.

## Context

The approved pipeline ran AI inference automatically for every hashed asset. The native feasibility runs measured about 700 images/hour on one CUDA configuration and about 20.5 images/hour on CPU (ADR 0004). Automatically analyzing a 10,000-image library on CPU would take about 20 days, and the owner wants to decide which photos and folders are analyzed.

## Decision

Only AI analysis is user-scoped. Hashing, metadata/XMP import, previews, and search projection stay automatic, so duplicates collapse and every image is browsable and keyword-searchable before any analysis.

- Each source has an analysis mode, `manual` (default for new sources) or `automatic`.
- `analyze_assets(scope)` queues analysis for selected assets, a folder (recursive), a source, or all unprocessed assets. Rust resolves scopes to logical assets; requests are idempotent through the existing analysis key.
- `cancel_analysis(scope)` cancels queued work and keeps completed analyses.
- Analysis jobs record their origin so a mode change never cancels an explicit user request.

The details are in `docs/implementation-plan.md` §7.4.

## Consequences

- The dashboard splits unprocessed images into queued and not requested.
- The UI needs a multi-select Analyze action, a folder tree, and a pre-run estimate that uses the measured backend rate.
- A later schema migration adds the source analysis mode and the analysis job origin.
