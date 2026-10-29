# In-memory Facet Index Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Serve Library facet counts from an in-memory projection of SQLite in milliseconds, tell the UI when counts are being recomputed, and stop the SQLite WAL from growing without bound.

**Architecture:** `mochi-db::facet_index` builds an immutable `FacetSnapshot` from five plain SQLite scans and counts every facet in one pass. `FacetIndex` keeps the current snapshot, compares it with a write generation bumped by the single `DatabaseWriter` thread, and rebuilds it in the background, coalesced and throttled. The Tauri command returns counts plus `stale`, and a `facets-ready` event prompts the UI to re-fetch. The grid stays on SQLite.

**Tech Stack:** Rust stable, rusqlite, Tauri 2, ts-rs 12, React + TypeScript (Vitest), pnpm.

**Spec:** `docs/superpowers/specs/2026-09-26-facet-index-design.md`

## Global Constraints

- SQLite stays authoritative: no migration, no trigger, no new crate. The index is disposable and rebuilt from SQLite.
- Semantics are unchanged: values are OR-ed within a facet and AND-ed across facets, and each facet ignores only its own selection. The text query, group, and retained/orphan status always apply.
- Dates use `strftime('%Y'|'%m', captured_at, 'unixepoch')`, computed in SQL exactly as `where_clause` does.
- Output shape: sorted by count descending, then id ascending. Limits: years 1000, months 12000, cameras 1000, lenses 1000, tags 1000, categories 100. Bucket facets keep static order and omit empty buckets unless selected. Selected values missing from the results are appended with count 0. Tag labels come from `keywords.display`.
- No new dependencies. Randomized tests use a small in-test LCG (linear congruential generator).
- No paths or user data in logs above debug.
- Gates:
  - Rust: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features`. The WSL worktree setup excludes `mochi-preview-worker`; see memory.
  - UI, run in `ui/`: `pnpm lint && pnpm typecheck && pnpm test && pnpm build`.
- Performance target: facet query under 50 ms at 100k assets in release builds.

## Review Focus

1. **Assets without metadata, or with NULL ISO/aperture/focal/capture date.** They must never match a filter on that field and never appear in that facet, as in SQL today. Task 2 test `missing_metadata_never_matches_metadata_filters`.
2. **Selected id unknown to the snapshot** (a deleted tag, a typo in a URL filter). It matches nothing, still appears with count 0, and tag labels fall back to the `keywords` table, then to the id. Task 2 test `unknown_selected_values_match_nothing_and_stay_listed`.
3. **Writes landing during a rebuild.** A snapshot built from generation g while generation moves to g+1 must be served as stale and rebuilt again. Task 3 test `write_during_build_leaves_snapshot_stale`.
4. **Rapid repeated requests while stale.** At most one rebuild thread at a time, throttled by `min_interval`, and never a blocked request. Task 3 test `concurrent_stale_requests_start_one_rebuild`.
5. **A first-ever request on an empty library.** Returns empty facets with `stale == false`, no panic. Task 2 test `empty_library_has_empty_facets`.

---

## File Structure

- Modify `mochi-db/src/writer.rs`: `WriteGeneration` and the bump after each command (Task 1).
- Modify `mochi-db/src/filter.rs`: `matches` on bucket enums; `pub(crate)` helpers stay (Task 2).
- Create `mochi-db/src/facet_index.rs`: `FacetSnapshot` (build and count) and `FacetIndex` (freshness) (Tasks 2–3).
- Modify `mochi-db/src/facets.rs`: keep only the `FacetValue`/`LibraryFacets` types and the `selected` helper; delete the SQL counting (Task 3).
- Modify `mochi-db/src/lib.rs`: module and exports (Tasks 1–3).
- Modify `mochi-app/src/shell.rs`, `commands.rs`, `ipc.rs`, and regenerate `ui/src/bindings/LibraryFacetsDto.ts` (Task 4).
- Modify `ui/src/api.ts`, `ui/src/views/LibraryView.tsx`, `ui/src/styles.css`, `ui/src/App.test.tsx` (Task 5).
- Modify `mochi-db/src/lib.rs` (open pragmas) and `mochi-db/src/writer.rs` (idle checkpoint) (Task 6).
- Create `docs/decisions/0013-facet-index-and-wal-hygiene.md`; modify `docs/implementation-plan.md` (Task 7).

---

### Task 1: Write generation counter

**Files:**
- Modify: `mochi-db/src/writer.rs`
- Modify: `mochi-db/src/lib.rs` (export `WriteGeneration`)

**Interfaces:**
- Produces:
  - `#[derive(Clone, Debug, Default)] pub struct WriteGeneration(Arc<AtomicU64>)` with `pub fn current(&self) -> u64` (Acquire) and `pub(crate) fn bump(&self)` (fetch_add Release).
  - `DatabaseWriter::generation(&self) -> WriteGeneration`.
  - The writer thread calls `bump()` after every command, including commands that panicked.

- [ ] **Step 1: Failing test** in `writer.rs` tests:

```rust
#[test]
fn every_command_bumps_the_write_generation() {
    let (writer, thread) = DatabaseWriter::spawn(Database::open_in_memory_for_tests()).unwrap();
    let generation = writer.generation();
    let before = generation.current();
    writer.call_blocking(|_| ()).unwrap();
    assert_eq!(generation.current(), before + 1);
    let _ = writer.call_blocking(|_| -> () { panic!("boom") });
    assert_eq!(generation.current(), before + 2);
    drop(writer);
    thread.join();
}
```

- [ ] **Step 2:** `cargo test -p mochi-db every_command_bumps` fails (no `generation`).
- [ ] **Step 3: Implement.** Add a `generation: WriteGeneration` field to `DatabaseWriter`. In `spawn`, clone it into the thread and bump it after the `catch_unwind` line:

```rust
let _ = catch_unwind(AssertUnwindSafe(|| command(&mut database)));
bump.bump();
```

- [ ] **Step 4:** Test passes; run the Rust gates for `mochi-db`.
- [ ] **Step 5: Commit** `feat(db): count writer commands in a shared write generation`.

---

### Task 2: Facet snapshot build and counting pass

**Files:**
- Modify: `mochi-db/src/filter.rs` (bucket `matches`)
- Create: `mochi-db/src/facet_index.rs`
- Modify: `mochi-db/src/facets.rs` (make `selected` `pub(crate)`)
- Modify: `mochi-db/src/lib.rs` (`mod facet_index; pub use facet_index::FacetSnapshot;`)

**Interfaces:**
- Consumes: `LibraryFilter`, the bucket enums, `FacetValue`, `LibraryFacets`, `crate::search::literal_query`, `crate::test_support::{key, register}`.
- Produces:
  - `IsoBucket::matches(self, iso: f64) -> bool`, `ApertureBucket::matches(self, f: f64) -> bool`, `FocalBucket::matches(self, mm: f64) -> bool`. They use the same thresholds as `condition()`.
  - `pub struct FacetSnapshot` with:
    - `pub(crate) fn build(connection: &Connection, generation: u64) -> Result<FacetSnapshot, DbError>`
    - `pub fn generation(&self) -> u64`
    - `pub(crate) fn resolve(&self, connection: &Connection, filter: &LibraryFilter) -> Result<Resolved, DbError>` (runs the text-query and group SQL)
    - `pub(crate) fn count(&self, filter: &LibraryFilter, resolved: &Resolved) -> LibraryFacets`
    - `#[cfg(test)] pub(crate) fn matching_rowids(&self, filter: &LibraryFilter, resolved: &Resolved) -> Vec<i64>` (rows with 0 failures)
  - `pub(crate) struct Resolved { required: Option<Vec<bool>> }`: `Some(mask)` when a text query or group is active, indexed by row, true where the row satisfies both.

**Snapshot layout.** Rows are keyed by `content_assets.rowid`, sorted ascending (`rowids: Vec<i64>`; row index = position; lookups by `binary_search`):

```rust
pub struct FacetSnapshot {
    generation: u64,
    rowids: Vec<i64>,
    retained: Vec<bool>,
    orphaned: Vec<bool>,
    year: Vec<Option<u16>>,        // CAST(strftime('%Y',captured_at,'unixepoch') AS INTEGER)
    month: Vec<Option<u8>>,        // CAST(strftime('%m',...) AS INTEGER)
    camera: Vec<Option<u32>>,      // index into cameras
    lens: Vec<Option<u32>>,        // index into lenses
    iso: Vec<Option<f64>>,
    aperture: Vec<Option<f64>>,
    focal: Vec<Option<f64>>,
    tag_offsets: Vec<u32>,         // len = rows + 1, CSR into tag_values
    tag_values: Vec<u32>,          // index into keywords
    category_offsets: Vec<u32>,
    category_values: Vec<u32>,     // index into categories
    cameras: Vec<String>,
    lenses: Vec<String>,
    keywords: Vec<(String, String)>, // (keyword id, display), loaded from the whole keywords table
    categories: Vec<String>,
}
```

**Build queries.** Run inside `BEGIN DEFERRED ... COMMIT` on the given connection, so all five scans see one snapshot:

```sql
SELECT a.rowid, a.orphaned_at IS NOT NULL,
       EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing'),
       CAST(strftime('%Y', m.captured_at, 'unixepoch') AS INTEGER),
       CAST(strftime('%m', m.captured_at, 'unixepoch') AS INTEGER),
       m.camera_model, m.lens, m.iso, m.aperture, m.focal_length_mm
FROM content_assets a LEFT JOIN asset_raw_metadata m ON m.asset_id = a.id
ORDER BY a.rowid;
SELECT id, display FROM keywords ORDER BY id;
SELECT a.rowid, ak.keyword_id FROM asset_keywords ak JOIN content_assets a ON a.id = ak.asset_id ORDER BY a.rowid;
SELECT a.rowid, ac.category FROM asset_categories ac JOIN content_assets a ON a.id = ac.asset_id ORDER BY a.rowid;
```

Intern camera, lens, and category strings with a `HashMap<String, u32>` during the build. Keyword ids map through a `HashMap` built from the keywords scan; an `asset_keywords` row whose keyword is missing is skipped.

**Resolve.**
- Text query (non-blank): `SELECT a.rowid FROM search_documents d JOIN search_fts f ON f.rowid = d.id JOIN content_assets a ON a.id = d.asset_id WHERE search_fts MATCH ?1`, with `literal_query(query)`.
- Group: `SELECT a.rowid FROM asset_group_members gm JOIN content_assets a ON a.id = gm.asset_id WHERE gm.group_id = ?1`.
- Intersect both into the row mask. Rowids not in the snapshot are ignored.

**Counting pass.**

```rust
// Facet order used for the failure slot: Year, Month, Camera, Lens, Iso, Aperture, Focal, Tag, Category.
for row in 0..n {
    let alive = self.retained[row] || (filter.include_orphaned && self.orphaned[row]);
    if !alive || resolved.required.as_ref().is_some_and(|m| !m[row]) { continue; }
    let mut failed: Option<Facet> = None;
    let mut failures = 0;
    for facet in ACTIVE_FACETS /* only facets whose selection is non-empty */ {
        if !self.row_matches(row, facet, &pre) { failures += 1; failed = Some(facet); if failures > 1 { break; } }
    }
    match failures {
        0 => self.add_to_all(row, &mut tallies),
        1 => self.add_to(row, failed.unwrap(), &mut tallies),
        _ => {}
    }
}
```

- `pre` is the filter pre-resolved to interned ids: `HashSet<u16>` years, `HashSet<(u16, u8)>` months, `HashSet<u32>` cameras, lenses, tags, and categories (an unknown id is left out, so it matches nothing), plus bucket slices.
- A row with `None` in a field fails that field's predicate.
- Tag and category predicates pass if any of the row's values is selected.
- Tallies: `HashMap<u16, u64>` years, `HashMap<(u16, u8), u64>` months, `Vec<u64>` per interned dictionary, `[u64; 4]` per bucket facet.
- Turn tallies into `LibraryFacets` with the Global Constraints ordering and limits:
  - ids: `format!("{y:04}")`, `format!("{y:04}-{m:02}")`, the camera/lens/category strings, keyword ids, `Bucket::id()`.
  - labels: the id, except tags (display) and buckets (`label()`).
- Then apply `facets::selected` for years, months, cameras, lenses, tags, and categories exactly as the current `library_facets` does. A selected tag missing from the snapshot takes its label from `keywords` (already loaded in full), else the id.

- [ ] **Step 1: Failing tests** in `facet_index.rs`. Port the four existing tests from `facets.rs` against `build` + `resolve` + `count`. Use the same setup helpers, copying `insert_metadata` and `tag` into this module's tests. Then add:

```rust
fn facets(db: &Database, filter: &LibraryFilter) -> LibraryFacets {
    let snapshot = FacetSnapshot::build(&db.connection, 0).unwrap();
    let resolved = snapshot.resolve(&db.connection, filter).unwrap();
    snapshot.count(filter, &resolved)
}

#[test]
fn empty_library_has_empty_facets() {
    let db = Database::open_in_memory_for_tests();
    assert_eq!(facets(&db, &LibraryFilter::default()), LibraryFacets::default());
}

#[test]
fn missing_metadata_never_matches_metadata_filters() {
    let mut db = Database::open_in_memory_for_tests();
    let source = db.add_source(&key("/p"), "/p").unwrap();
    let bare = register(&mut db, source, "bare.raw", 1, 0);           // no metadata row
    let partial = register(&mut db, source, "partial.raw", 2, 0);
    db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,raw_width,raw_height) VALUES (?1,'A7III',1,1)", [partial.to_string()]).unwrap();
    let _ = bare;
    let f = facets(&db, &LibraryFilter { iso: vec![IsoBucket::Low], ..Default::default() });
    assert!(f.camera_models.is_empty());
    let f = facets(&db, &LibraryFilter::default());
    assert!(f.years.is_empty() && f.iso.is_empty());
    assert_eq!(f.camera_models.iter().map(|v| v.count).collect::<Vec<_>>(), [1]);
}

#[test]
fn unknown_selected_values_match_nothing_and_stay_listed() {
    let mut db = Database::open_in_memory_for_tests();
    let source = db.add_source(&key("/p"), "/p").unwrap();
    let id = register(&mut db, source, "1.raw", 1, 0);
    insert_metadata(&db, id, "A7III", "FE 85", 100);
    let filter = LibraryFilter { keyword_ids: vec!["gone".into()], ..Default::default() };
    let f = facets(&db, &filter);
    assert!(f.camera_models.iter().all(|v| v.count == 0));
    let gone = f.tags.iter().find(|v| v.id == "gone").unwrap();
    assert_eq!((gone.count, gone.label.as_str()), (0, "gone"));
}

#[test]
fn orphans_count_only_when_included_and_query_and_group_narrow() {
    // Three assets with camera metadata. Mark one orphaned: UPDATE content_assets SET orphaned_at = ...
    // and file_locations availability = 'missing'. Default filter: the orphan's camera is absent;
    // include_orphaned: present.
    // Give one asset a search document "forest" (db.upsert_search_document) and put one asset in a
    // group (db.create_group / add members API in groups.rs). query = "forest" narrows cameras to that
    // asset; group_id narrows cameras to the member.
}

#[test]
fn bucket_matches_agrees_with_sql_condition() {
    let db = Database::open_in_memory_for_tests();
    for v in [0.0, 1.9, 2.0, 2.1, 4.0, 8.0, 8.1, 24.0, 24.5, 70.0, 200.0, 200.5, 800.0, 3200.0, 3201.0] {
        for b in IsoBucket::ALL {
            let sql: bool = db.connection.query_row(&format!("SELECT {} FROM (SELECT ?1 AS iso) m", b.condition("m.iso")), [v], |r| r.get(0)).unwrap();
            assert_eq!(sql, b.matches(v), "{b:?} {v}");
        }
        for b in ApertureBucket::ALL {
            let sql: bool = db.connection.query_row(&format!("SELECT {} FROM (SELECT ?1 AS aperture) m", b.condition()), [v], |r| r.get(0)).unwrap();
            assert_eq!(sql, b.matches(v), "{b:?} {v}");
        }
        for b in FocalBucket::ALL {
            let sql: bool = db.connection.query_row(&format!("SELECT {} FROM (SELECT ?1 AS focal_length_mm) m", b.condition()), [v], |r| r.get(0)).unwrap();
            assert_eq!(sql, b.matches(v), "{b:?} {v}");
        }
    }
}
```

The implementer writes the orphan/query/group test body using the existing helpers in `lib.rs` tests and `groups.rs`: `db.upsert_search_document`, and the group creation and membership functions (find them with `grep -n "pub fn" mochi-db/src/groups.rs`).

- [ ] **Step 2:** `cargo test -p mochi-db facet_index` fails.
- [ ] **Step 3:** Implement `matches`, `FacetSnapshot`, `Resolved`, `build`, `resolve`, and `count` as specified.
- [ ] **Step 4:** `cargo test -p mochi-db` passes; clippy is clean.
- [ ] **Step 5: Commit** `feat(db): count library facets from an in-memory snapshot`.

---

### Task 3: FacetIndex freshness, agreement, performance, and SQL removal

**Files:**
- Modify: `mochi-db/src/facet_index.rs`
- Modify: `mochi-db/src/facets.rs` (delete `counts`, `bucket_values`, `library_facets`, `PooledReader::library_facets`, and their tests, which Task 2 ported)
- Modify: `mochi-db/src/lib.rs` (export `FacetIndex`, `FacetCounts`)

**Interfaces:**
- Consumes: `FacetSnapshot` (Task 2), `WriteGeneration` (Task 1), `ReadPool`.
- Produces:

```rust
#[derive(Clone, Debug, PartialEq)]
pub struct FacetCounts { pub facets: LibraryFacets, pub stale: bool }

#[derive(Clone)]
pub struct FacetIndex { /* Arc<Inner> */ }
impl FacetIndex {
    /// `on_ready` runs on the rebuild thread after each successful swap.
    pub fn new(reads: ReadPool, generation: WriteGeneration, min_interval: Duration,
               on_ready: impl Fn() + Send + Sync + 'static) -> Self;
    /// Blocking; call from a blocking pool.
    pub fn facets(&self, filter: &LibraryFilter) -> Result<FacetCounts, DbError>;
}
```

**Behavior of `facets`:**
1. `let current = generation.current();` Lock and read `snapshot: Option<Arc<FacetSnapshot>>`.
2. If there is no snapshot, build synchronously on `reads.get()?`, store it, and use it with `stale = snapshot.generation() != generation.current()`. Stale here triggers step 4.
3. Otherwise `stale = snapshot.generation() != current`.
4. If `stale` and `!rebuilding`: set `rebuilding = true` and spawn a named `std::thread` (`mochi-facet-index`). The thread:
   - sleeps until `last_started + min_interval`;
   - records `last_started`;
   - reads `g = generation.current()` **before** building, so a write during the build leaves the snapshot stale;
   - builds on `reads.get()`;
   - on success swaps the snapshot and calls `on_ready()`; on error logs `tracing::warn!(error = %e, "facet index rebuild failed")`;
   - finally sets `rebuilding = false`.
5. Resolve and count on a pooled reader (`resolve` needs SQL for query and group), outside the lock, holding only the `Arc`.

Use `Mutex<State { snapshot, rebuilding, last_started: Option<Instant> }>`. Never hold the lock across a build or a count.

- [ ] **Step 1: Failing tests:**

```rust
fn index_for(dir: &tempfile::TempDir) -> (DatabaseWriter, WriterThread, FacetIndex, Arc<AtomicUsize>) {
    // Use the existing read_pool test helper that creates a file-backed WAL database (see read_pool.rs:245)
    // to get (TempDir, PathBuf, Database); spawn DatabaseWriter from the Database, open a ReadPool on the path,
    // and build FacetIndex::new(pool, writer.generation(), Duration::ZERO, move || ready.fetch_add(1, SeqCst)).
}

#[test]
fn first_request_builds_and_is_fresh() { /* facets(default) -> stale == false, ready count 0 */ }

#[test]
fn write_marks_stale_and_rebuild_emits_ready() {
    // Request once (fresh). Insert an asset with camera metadata via writer.call_blocking. Request again: stale == true and
    // the old counts. Poll up to 5 s (loop with thread::sleep(10ms)) until ready == 1; request again: stale == false and the new camera appears.
}

#[test]
fn write_during_build_leaves_snapshot_stale() {
    // Unit-level: build a snapshot with generation g, bump the generation (writer.call_blocking(|_| ())), install it through a
    // cfg(test) setter, and assert facets() reports stale == true and starts a rebuild.
}

#[test]
fn concurrent_stale_requests_start_one_rebuild() {
    // min_interval = 200 ms. Bump the generation, call facets() from 8 threads at once; all return stale == true without
    // blocking > 100 ms each; wait for ready; assert ready == 1.
}

#[test]
fn index_agrees_with_sql_filter_on_random_libraries() {
    // In-test LCG: state = state * 6364136223846793005 + 1442695040888963407.
    // Generate 300 assets: camera from 3, lens from 4, year from 3 (captured_at = Jan 15 of the year + random days),
    // ISO/aperture/focal random or NULL (1 in 10), 0-3 tags from 6, 0-1 categories from 3; 1 in 15 orphaned with all locations missing.
    // For 200 random filters (each facet selected with p = 0.3, 1-2 values, include_orphaned random):
    //   (a) snapshot.matching_rowids == rowids of all ids from paging filtered_asset_page(limit 500), mapped with
    //       SELECT rowid FROM content_assets WHERE id = ?;
    //   (b) for each facet and each value v, count == |filtered_asset_page(filter with that facet's selection replaced by [v])|.
}

#[test]
#[ignore = "run with --release; 100k-asset facet target is 50 ms"]
fn hundred_thousand_assets_count_within_budget() {
    // Seed 100k assets like the old perf test, plus asset_raw_metadata with varied camera/iso/captured_at via a recursive CTE,
    // build a snapshot (print build time), then time resolve + count for a Year filter: < 50 ms.
}
```

- [ ] **Step 2:** The tests fail to compile or fail.
- [ ] **Step 3:** Implement `FacetIndex` and `FacetCounts`. Delete the SQL facet code from `facets.rs`, keeping the types and `selected`. Remove `PooledReader::library_facets`; its callers move in Task 4, so update `mochi-app/src/commands.rs` in this task only far enough to compile. The simplest temporary shim is building a one-off `FacetSnapshot` in the command. Task 4 replaces it.
- [ ] **Step 4:** `cargo test --workspace` passes. `cargo test -p mochi-db --release -- --ignored hundred_thousand_assets_count` passes.
- [ ] **Step 5: Commit** `feat(db): keep the facet snapshot fresh against the write generation`.

---

### Task 4: App wiring, DTO, and event

**Files:**
- Modify: `mochi-app/src/shell.rs` (`AppState` gains `facets: FacetIndex`; construct it after `reads` and `writer` exist, with `min_interval = Duration::from_secs(2)` and `on_ready` emitting `facets-ready` through a cloned `AppHandle`)
- Modify: `mochi-app/src/commands.rs` (`get_library_facets`)
- Modify: `mochi-app/src/ipc.rs` (`LibraryFacetsDto.stale: bool`; `From<FacetCounts>`)
- Regenerate: `ui/src/bindings/LibraryFacetsDto.ts` (via `cargo test -p mochi-app`)

**Interfaces:**
- Consumes: `FacetIndex::facets`, `FacetCounts`.
- Produces: the TS type `LibraryFacetsDto` with `stale: boolean`; the event name `"facets-ready"` with no payload.

- [ ] **Step 1: Failing test** in `ipc.rs` tests: `LibraryFacetsDto::from(FacetCounts { facets: LibraryFacets::default(), stale: true })` serializes with `"stale":true`.
- [ ] **Step 2:** Implement:

```rust
#[tauri::command]
pub async fn get_library_facets(state: State<'_, AppState>, filter: Option<LibraryFilterDto>) -> CommandResult<LibraryFacetsDto> {
    let filter = LibraryFilter::try_from(filter.unwrap_or_default())?;
    let index = state.facets.clone();
    tauri::async_runtime::spawn_blocking(move || index.facets(&filter))
        .await
        .map_err(|_| "Something went wrong.".to_owned())?
        .map(Into::into)
        .map_err(/* same mapping `read` uses for DbError */)
}
```

Reuse whatever error mapping `read()` applies (commands.rs:65) so messages stay path-free. If `AppHandle` isn't available where `AppState` is built, take it from the setup closure already calling `app.emit`.

- [ ] **Step 3:** `cargo test --workspace` passes; the bindings diff shows only `stale: boolean`.
- [ ] **Step 4: Commit** `feat(app): serve facets from the facet index and announce rebuilds`.

---

### Task 5: UI shows recomputing counts

**Files:**
- Modify: `ui/src/api.ts` (`onFacetsReady`)
- Modify: `ui/src/views/LibraryView.tsx`
- Modify: `ui/src/styles.css`
- Test: `ui/src/App.test.tsx` (follow its existing facet test setup around the tests added in commit 0e50816)

**Interfaces:**
- Consumes: `LibraryFacetsDto.stale`, the event `facets-ready`.

- [ ] **Step 1: Failing tests:**
  - With the mocked `get_library_facets` returning `stale: true`, the filter panel (`role="complementary"` or the existing panel query) has `aria-busy="true"`. When the mock later returns `stale: false`, `aria-busy` is gone.
  - After a filter toggle and before the new response resolves, the panel is busy.
  - Firing the mocked `facets-ready` listener triggers another `get_library_facets` call with the current filter.
- [ ] **Step 2: Implement:**

```ts
// api.ts
export const onFacetsReady = (callback: () => void): Promise<UnlistenFn> =>
  listen("facets-ready", () => callback());
```

In `LibraryView`:
- Add `const [facetsPending, setFacetsPending] = useState(false)` and a `facetsReadyTick` state bumped by `onFacetsReady` (subscribe in a `useEffect` with cleanup, like the other listeners).
- In the facet effect, call `setFacetsPending(true)` when `filterChanged`. On the result for the current request, call `setFacetsPending(false)`.
- Add `facetsReadyTick` to the effect dependencies. A tick is not a filter change, so it uses the reread wait path (`wait = 0` when the last read is older than `REREAD_INTERVAL_MS`).
- Pass `busy={facetsPending || (facets?.stale ?? false)}` to `FilterPanel`. It renders `aria-busy={busy}` and adds the class `updating` on its root.

```css
.updating .facet-value { opacity: 0.55; transition: opacity 120ms; }
```

- [ ] **Step 3:** `pnpm lint && pnpm typecheck && pnpm test && pnpm build` pass.
- [ ] **Step 4: Commit** `feat(library): dim filter counts while they are recalculated`.

---

### Task 6: WAL hygiene

This is the bounded fix approved in chat.

**Files:**
- Modify: `mochi-db/src/lib.rs` (`Database::open`)
- Modify: `mochi-db/src/writer.rs` (idle checkpoint)

**Design:**
- After `journal_mode = WAL`, `Database::open` sets `PRAGMA journal_size_limit = 67108864`, so SQLite truncates the WAL to 64 MB whenever it resets.
- The writer loop uses `receiver.blocking_recv()`. Change it to wait with a timeout. After each command, set `dirty = true`. When no command arrives for 5 s and `dirty`, run `PRAGMA wal_checkpoint(TRUNCATE)` on the writer's connection under a temporary `busy_timeout` of 200 ms, then restore 5 s.
  - Always clear `dirty` afterwards.
  - Log the busy flag at debug level.
  - A busy result (column 0 = 1) is not an error.
- Use `tokio::sync::mpsc::Receiver`. There is no `blocking_recv_timeout`, so run the loop on a small current-thread tokio runtime built inside the writer thread:

```rust
let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
runtime.block_on(async {
    loop {
        match tokio::time::timeout(IDLE_CHECKPOINT_AFTER, receiver.recv()).await {
            Ok(Some(command)) => { run(command); dirty = true; }
            Ok(None) => break,
            Err(_) if dirty => { checkpoint(&database); dirty = false; }
            Err(_) => {}
        }
    }
});
```

  `IDLE_CHECKPOINT_AFTER` is a `const Duration` of 5 s, overridable in tests via a `spawn_with(database, idle)` constructor used only in tests. `spawn` calls it with 5 s.

- [ ] **Step 1: Failing test** (file-backed database from the read_pool test helper):
  - Open a WAL database with the writer at `idle = 50ms`.
  - Hold a reader open inside `BEGIN; SELECT 1 FROM content_assets LIMIT 1;`.
  - Do 200 writes through the writer, then drop the reader.
  - Wait until `std::fs::metadata(wal).len() == 0`, polling 20 ms up to 3 s. TRUNCATE leaves a zero-length WAL.
  - Separately assert `PRAGMA journal_size_limit` returns 67108864 on a fresh `Database::open`.
- [ ] **Step 2:** It fails.
- [ ] **Step 3:** Implement as designed.
- [ ] **Step 4:** Rust gates pass.
- [ ] **Step 5: Commit** `fix(db): truncate the WAL when the writer goes idle`.

---

### Task 7: Documentation

**Files:**
- Create: `docs/decisions/0013-facet-index-and-wal-hygiene.md`
- Modify: `docs/implementation-plan.md` (the Library facets bullet near line 621)
- Modify: `docs/superpowers/specs/2026-09-26-facet-index-design.md` (group membership is resolved from SQLite at request time instead of snapshot spans)

- [ ] **Step 1:** Write the ADR:
  - **Context:** the 3.6 s facet refresh and the 4.3 GB WAL, with the measurements from the spec.
  - **Decision:** the in-memory snapshot and write generation; rejected DuckDB, Tantivy, and SQLite-only; `journal_size_limit` plus idle TRUNCATE checkpoint.
  - **Consequences:** memory per asset, rebuild cost at 1M, and incremental updates as the follow-up.
- [ ] **Step 2:** Plan bullet: append "Counts are served from a disposable in-memory projection rebuilt from SQLite (ADR 0013); the panel dims while counts refresh."
- [ ] **Step 3: Commit** `docs: record the facet index and WAL hygiene decisions`.

## Execution notes

Tasks 2 and 3 are self-contained in `mochi-db` and go to Codex, one session at a time, in a worktree under `~/mochi-wt`. Tasks 1, 4, 5, 6, and 7 run in the Claude session. Claude reviews the diffs, runs the gates, and commits all tasks.
