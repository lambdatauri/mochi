# ADR 0024: Fair hashing claims across folders

Status: accepted.

## Context

With two folders on different disks, the newer folder hashed nothing: 39,359 files stayed queued while the older folder's queue drained. Hash workers claimed the oldest queued job of any folder. The older folder's jobs were all older, so every worker claimed one of them and waited in the hash limiter for that disk's streams (ADR 0016), and no worker was left to claim the other folder's jobs. The hash limiter's spare worker does not help when every claimed job belongs to the busy disk.

## Decision

- A `full_file_hashing` claim first picks the unpaused, online source with queued work and the fewest running hash jobs, oldest source first on ties, then takes that source's oldest queued job. Workers spread evenly across folders, so folders on different disks hash at the same time.
- Migration 0015 adds `jobs_source_claim` on `(kind, source_id expression, state, available_at)`. It serves the per-source running count, the queued check, and the oldest-job seek. A claim takes about 0.13 ms with 50,000 queued jobs.
- The subqueries compare with `+s.id`, as in ADR 0023, so SQLite matches the expression index.
- When no source qualifies, the claim falls back to the oldest queued hash job that is not paused. Jobs of a removed source are still claimed and completed.

## Consequences

- Two folders on one disk now alternate, which does not change that disk's total speed.
- Claiming is fair by folder, not by disk. Several folders on one disk receive more workers in total than a single folder on another disk, but the hash limiter still bounds each disk's streams.
