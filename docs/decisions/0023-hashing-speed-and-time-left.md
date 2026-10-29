# ADR 0023: Hashing speed and time left

Status: accepted.

## Context

While a library is indexed, the sidebar showed only "1,234 of 5,000 files indexed (25%)". The owner asked for the hashing speed and how much is left, without slowing hashing.

## Decision

- The scan already reads each candidate's size from its directory entry. `HashRequest` carries it as an optional `byte_length`, and the hash job payload stores it. Jobs queued before this change have no size and still decode.
- Migration 0014 adds `jobs.progress_bytes`, which every job insert fills from the payload's `byte_length` (null for other job kinds). The column joins `jobs_source_progress`, so the per-source sum of pending sizes reads only that index, like the pending count.
- The progress subqueries compare the index expressions with `+s.id` and `+s.scan_generation`. Without the unary `+`, the columns' affinity stops SQLite from matching the expression index: every refresh read all queued job rows, about 14 ms with 20,000 queued files. With it, the query takes about 3 ms including the new sums. A test checks the query plan.
- `HashThroughput` in `mochi-indexer` sums bytes read and files finished per second over the last 30 seconds for each source, in memory only. Sources on different disks hash at different speeds, so each is measured separately. It reports a speed after 10 seconds of activity, and none after 10 idle seconds (paused or finished). Workers record each 1 MiB read, so the speed includes files in progress.
- The dashboard adds `hashingFolders`, each unpaused folder with work left and its own speed (bytes and files per second, seconds left), and `remainingBytes` per folder. Time left uses the data left when sizes are known, counting unsized files at the average size; otherwise it uses the file count.
- The dashboard's `hashingSpeed` sums the folders' speeds. Folders hash in parallel, so its time left is the longest folder's, and it is unknown while any folder with files left is still measuring.
- The sidebar shows the total, "85 MB/s · 28 GB left · about 12 min left", under the file count. Activity lists each folder by disk label with its files per second, or "measuring speed…" until its speed is known.

## Consequences

- Each queued hash job grows by about 20 bytes, and each insert evaluates one `json_extract`.
- Two folders on one disk share its bandwidth, so each shows part of the disk's speed.
- A database upgraded to schema 14 cannot be opened by an earlier Mochi.
