# ADR 0013: In-memory facet index and WAL hygiene

Status: accepted.

## Context

Facet counts already applied every other active facet (ADR 0008), but on a real 54,580-asset library the filter panel took about 3.6 s to refresh. `library_facets` ran about 21 sequential SQLite statements, each re-evaluating correlated `EXISTS` subqueries per row, and the panel kept the previous counts on screen meanwhile, so users saw unfiltered counts after selecting a filter. The same library's `library.sqlite-wal` had grown to 4.3 GB: every frame was checkpointed, but overlapping readers (UI polling plus the slow facet reads) left SQLite no moment to restart the WAL, and with no `journal_size_limit` it never shrank.

Measured on a copy of that library: one flat derived table answered all facets in 80 ms, and the grid query (`filtered_asset_page`) took 1–180 ms. The cost was the query shape, not SQLite.

## Decision

- **Facet index.** `loupe-db::facet_index` builds a `FacetSnapshot` from five plain scans in one read transaction: per-asset year, month, camera, lens, ISO, aperture, focal length, retained/orphaned flags, and tag and category spans, interned and keyed by `content_assets.rowid`. One pass counts every facet over the rows matching the filter. The text query and group resolve through SQLite at request time into a row mask. SQLite stays authoritative; there is no migration or trigger.
- **Freshness.** `DatabaseWriter` bumps a shared `WriteGeneration` after each completed command, before answering the caller. `FacetIndex` serves the current snapshot, reports `stale` when the generation moved, and rebuilds on one background thread per request, at most every 2 s; each rebuild emits `facets-ready`. Rebuilds happen only when facets are requested.
- **UI.** The panel dims counts only while counts for a new selection are pending. Stale counts still apply the current filter, so they refresh silently on `facets-ready`.
- **Rejected.** DuckDB (large C++ dependency, SQLite sync, still one query per facet), Tantivy (on-disk index with commit/reload latency; worth revisiting for ranked or semantic search), and a SQLite-only derived table (couples filter performance to the canonical schema).
- **WAL hygiene.** Databases set `journal_size_limit` to 64 MB. The writer runs `PRAGMA wal_checkpoint(TRUNCATE)`, waiting at most 200 ms for readers, whenever its queue drains and 30 s have passed since the last attempt.

## Revision

- After trying the build, the owner asked that selecting a value narrow its own facet too (selecting 2024 must hide 2025). Facets now count only images matching every active filter, including the facet's own selection; this supersedes ADR 0008's "each facet's counts apply every other active facet". Selected values stay listed, even at zero, so they can be unchecked. Selection semantics are unchanged: values are still OR-ed within a facet.

## Consequences

- At 100k assets (release build) a snapshot builds in about 240 ms and a facet query takes about 11 ms. Memory is about 40 bytes per asset plus tag and category spans.
- Job leases and other non-library writes bump the generation, so an open Library rebuilds about every 2 s while jobs run. If full rebuilds become too costly near 1M assets, the follow-up is an incremental changed-asset log.
- The grid and its keyset pagination stay on SQLite.
