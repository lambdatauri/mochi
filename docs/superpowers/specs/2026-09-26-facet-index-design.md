# In-memory facet index

Date: 2026-09-26. Status: implemented; see ADR 0013 for the as-built decisions and the notes below.

## Problem

Library facet counts are already computed against the other active facets (ADR 0008), but on a real 54,580-asset library `library_facets` takes about 3.6 s. It issues about 21 sequential SQLite statements (one `GROUP BY` per facet plus one `COUNT` per ISO/aperture/focal bucket), each re-evaluating correlated `EXISTS` subqueries for availability and metadata per row. The panel keeps the previous counts on screen until the new response arrives, and a newer request discards an older one, so users see unfiltered counts for several seconds after selecting a filter and conclude that counts are not recalculated.

Measurements on a copy of the owner's library:

| Query | Time |
| --- | --- |
| Current facet set, `Year = 2024` | 3.58 s |
| All facets from one flat derived table | 0.08 s |
| Loading every row the index needs | 0.35 s (Python) |
| Grid page (`filtered_asset_page`), various filters | 0.001–0.18 s |

The cost is the query shape, not SQLite. The grid is fast enough and stays on SQLite.

## Requirements

- Every facet's counts equal the number of matching images under all active filters except that facet's own selection. Values are OR-ed within a facet and AND-ed across facets (unchanged semantics).
- Zero-count values are hidden unless selected (unchanged UI behavior).
- The panel shows when its counts are being recomputed instead of presenting stale counts as current.
- The index is local, in-process, disposable, and rebuilt from SQLite. SQLite remains authoritative; no schema change or triggers.
- Median facet computation under 50 ms at 100k assets in release builds.

## Alternatives considered

- **DuckDB.** Strong aggregation engine, but a large bundled C++ dependency (binary size, build time, Windows/MSVC risk), an ETL/sync path from SQLite, and still one query per facet for disjunctive counts. Unjustified below several million assets.
- **Tantivy.** Pure Rust with facets, ranges, and full-text search. It brings an on-disk index with commit/reload latency and still needs one search per facet for disjunctive counts. Worth revisiting if Library search needs ranking, fuzzy matching, or semantic search over AI descriptions; this design does not preclude it.
- **SQLite-only rewrite** (derived flat table plus `SUM(CASE ...)`). About 80 ms, but a maintained derived table couples filter performance to the canonical schema.

## Design

### Location

A new module `mochi-db/src/facet_index.rs`. It is a read-only projection of SQLite; it adds no crate and no migration. `mochi-app` holds one shared `FacetIndex` in application state.

### Snapshot

An immutable `Arc<Snapshot>`:

- Per logical asset (`content_assets`), in struct-of-arrays form: capture year and month (from `strftime('%Y' | '%m', captured_at, 'unixepoch')` in the build query, matching the grid filter exactly), camera and lens as interned `u32` (absent = none), ISO, aperture, focal length, `retained` (has a non-`missing` location), `orphaned`, and the asset's `Uuid`.
- Tags, categories, and group memberships as CSR spans: one offsets array per asset into a flat value array.
- Dictionaries mapping interned ids to external ids and labels for camera models, lenses, keywords (`keywords.display`), and categories.
- `generation`: the writer generation the snapshot was built from.

The build runs five plain scans (assets with metadata, `asset_keywords`, `asset_categories`, `file_locations` availability, `asset_group_members`) inside one read transaction on a pooled reader, so the snapshot is consistent.

Estimated memory: about 2 MB at 54k assets, about 40 MB at 1M.

### Freshness

`DatabaseWriter` owns a shared `AtomicU64` generation, incremented after each executed command. (`PRAGMA data_version` is per connection and cannot be compared across pooled readers.) Every write passes through the writer, so any change bumps the generation. Non-library writes such as job leases over-invalidate; that is accepted.

On each facet request:

1. With no snapshot yet, build synchronously and answer from it.
2. If the snapshot's generation equals the current generation, answer from it with `stale: false`.
3. Otherwise answer from the current snapshot with `stale: true` and schedule a rebuild: at most one in flight, coalesced, and at least 2 s after the previous rebuild started. When it finishes, swap the snapshot and emit the `facets-ready` Tauri event.

Rebuilds happen only when facets are requested. If full rebuilds become too costly at around 1M assets, the follow-up is an incremental dirty-asset log. That is out of scope here.

### Counting pass

Inputs: the snapshot and a `LibraryFilter`. Pre-resolve the filter: external ids become interned ids (an unknown id matches nothing), `query` becomes an asset-id set via the existing FTS5 statement on a pooled reader, and `group_id` is checked against the group spans.

For each asset:

1. Skip it unless it is retained, or it is orphaned and `include_orphaned` is set.
2. Skip it if it fails the text query or the group condition (non-facet conditions always apply).
3. Evaluate each active facet predicate (year, month, camera, lens, ISO, aperture, focal, tag, category) and count the failures.
   - 0 failures: add the asset to every facet's value counts.
   - Exactly 1 failure: add it only to the failing facet's value counts.
   - More than 1: skip it.

A multi-valued facet (tags, categories) adds the asset once per distinct value it carries. Bucket facets count each bucket the asset falls in.

Output: the existing `LibraryFacets` shape, sorted by count descending then id, with the existing per-facet limits. Zero-count buckets are omitted unless selected, selected values are kept at count 0, and tag labels come from the dictionary. A new field `stale: bool` is added.

### Shared bucket definitions

`IsoBucket`, `ApertureBucket`, and `FocalBucket` gain `matches(value) -> bool` next to their existing SQL `condition()`. A test asserts that both agree on boundary and interior values. `where_clause` stays for the grid. The SQL facet code in `facets.rs` is removed once the index replaces it.

### API

- `get_library_facets` answers from `FacetIndex`. `LibraryFacetsDto` gains `stale: boolean`; regenerate the ts-rs bindings.
- New event `facets-ready` (no payload) after a snapshot swap.

### UI (`LibraryView`)

- While a facet request is pending after a filter change, or the latest response is `stale`, the filter panel sets `aria-busy="true"` and dims counts via a CSS class.
- On `facets-ready`, re-request facets for the current filter.
- Superseded requests are still discarded.

### Errors

- A failed build logs a warning without paths and returns the error through the existing `facetError` path. The last good snapshot stays and is served as `stale`.
- A failed text query or FTS error returns an error as today.

## Testing

`mochi-db`:

- Counting-pass unit tests: other facets narrow; a facet keeps its own alternatives; selected values survive at 0; orphans are included only with `include_orphaned`; tags are OR-ed within the facet; a text query and a group narrow every facet; unknown ids match nothing.
- The rebuild is triggered by a generation change and not otherwise.
- Randomized agreement test: over many generated filters on generated data, the index's set of matching assets equals the ids returned by paging `filtered_asset_page`, and every facet count equals a brute-force count.
- Bucket `matches` agrees with the SQL `condition`.
- The ignored 100k performance test is retargeted to the index: build time reported, facet query under 50 ms in release.

`mochi-app`: the command returns `stale`, and the event is emitted after a rebuild.

UI: the panel is busy and dimmed while stale; `facets-ready` triggers a re-fetch.

## Out of scope

- Grid pagination (stays on SQLite).
- Tantivy or DuckDB.
- Incremental index updates.
- The oversized WAL observed on the owner's machine (4.3 GB `library.sqlite-wal`); tracked separately.

## Documentation

With the implementation: ADR 0013 records the measurements and the choice, and `docs/implementation-plan.md` §Library facets notes that counts are served from the in-memory projection.

## As-built notes

- Group membership and the text query both resolve through SQLite at request time into a row mask; the snapshot holds no group spans.
- The writer bumps the generation after each completed command and before answering the caller; panicking commands roll back and are not counted.
- A rebuild builds once. A snapshot that is stale again is rebuilt on the next request, not in a loop.
- The panel dims only while counts for a new selection are pending. Stale counts still apply the current filter and refresh on `facets-ready`, because during indexing every snapshot is stale again almost immediately.
- The WAL is truncated when the writer's queue drains and 30 s have passed, instead of after a 5 s idle timer, which avoids a runtime inside the writer thread.
