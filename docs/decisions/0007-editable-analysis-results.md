# ADR 0007: Editable analysis results and Loupe-owned XMP removal

Status: accepted.

## Context

The UI showed AI descriptions, tags, and categories but offered no way to correct, extend, or administer them. The plan also made XMP write-back strictly additive, so a tag renamed or removed in Loupe would stay in every sidecar it had reached.

## Decision

- **Layers.** AI analyses stay immutable. User edits (description override, per-image tag and category add/remove) live in a separate layer keyed by logical asset. Library-wide `map`, `block`, and `hide` rules form a vocabulary layer. `asset_keywords`, `asset_categories`, and `search_documents` become a derived projection. Edits always win: re-analysis replaces only the AI layer.
- **Scope of editing.** Per-image editing, on-demand analysis (extending §7.4 scopes to the current search), bulk editing with one level of exact undo, and a Tags screen for rename, merge, block, and hide.
- **Lightroom keywords.** They can be hidden in Loupe, per image or library-wide, but are never renamed, merged, or changed in XMP.
- **XMP removal.** Loupe may remove or rename entries it recorded in a per-location write ledger, under the same conflict check and backup as any write. A flat-value guard protects values Lightroom shares. An entry Loupe removed that reappears is treated as kept by Lightroom and is never removed again, which, together with the existing externally-removed rule, prevents write loops.

Alternatives considered: a single mutable tag record per asset (re-analysis would need fragile merges; renames rewrite rows library-wide) and an event-sourced edit log (full history, but more than the MVP needs).

## Consequences

- The strictly additive XMP invariant in `AGENTS.md` and plan §1.2 and §4.2 is narrowed to "additive for everything Loupe did not write".
- New tables: edit layer, vocabulary rules, bulk-edit undo state, and an XMP write ledger. `asset_keywords` and `asset_categories` are never edited directly.
- Rule changes recompute projections through a persisted job, so search can briefly show the prior result.
- Lightroom shows Loupe's removals and renames only after **Read Metadata from File**.
- Details: `docs/implementation-plan.md` §3.1, §4.2, §6.5, §7.3, §7.4, §9.
