# ADR 0032: Writer durability and change-only write generation

Status: accepted.

## Context

A performance audit found two costs on the single writer thread (ADR 0003):

- The write connection set WAL mode but never `PRAGMA synchronous`. The bundled SQLite build defines no WAL default, so commits ran at `FULL` and fsynced the WAL on every commit. A new file costs several commits (scan, hash claim, register, complete, preview claim, record, complete), so a 500k-file import meant millions of serialized fsyncs.
- `WriteGeneration` was bumped after every writer command (ADR 0013), including reads routed through the writer and the idle job workers' empty claims, which each worker polls once a second. The generation therefore never stood still, `FacetIndex` always saw a stale snapshot, and with the Library view open it rebuilt every 2 s even when nothing was queued. ADR 0013 accepted rebuilds while jobs run, not while idle.

## Decision

- **The writer uses `synchronous=NORMAL`.** In WAL mode this cannot corrupt the database; SQLite fsyncs at checkpoints instead of at every commit. A power loss or OS crash can lose the most recent commits; an application crash cannot. Lost commits are redone: jobs are idempotent and leased, scans are generation-stamped, and hashes are recomputed when missing.
- **`WriteGeneration` counts commands that changed rows.** The writer compares `sqlite3_total_changes` before and after each command and bumps only when it moved. Reads, claims that find no job, and inserts ignored as duplicates leave it unchanged. A command that changes rows and then fails still bumps, which only costs a spare rebuild. A panicking command still does not bump.

## Consequences

- Each commit no longer waits for a disk flush, which removes the fsync ceiling on scan, hash and preview throughput.
- A user edit saved in the last moments before a power cut can be lost. Edits are user-initiated and rare next to background writes, and the trade is the one SQLite recommends for WAL applications.
- An idle library keeps its facet snapshot fresh, so the rebuild loop stops once work finishes. Projections keyed on the generation, such as a future dashboard gate, can rely on it meaning "data changed".
