# ADR 0012: Per-folder indexing progress and pause

Status: accepted.

## Context

The owner asked to see indexing progress as "N files indexed out of N" with a percentage, and to pause indexing one folder at a time without affecting the others. They scoped "indexing" to scanning and hashing; previews and AI analysis keep running for a paused folder. The plan listed global `pause_processing`/`resume_processing` commands and progress "in both files and bytes". The runner only paused whole job kinds, in memory, and the dashboard reported queue depths without totals.

## Decision

- **Pause is persisted per source.** Migration 0012 adds `library_sources.indexing_paused`. The claim query skips `source_reconciliation` and `full_file_hashing` jobs whose payload `source_id` names a paused source; other kinds are unaffected. Queued jobs stay queued, so resuming continues where indexing stopped, including after a restart.
- **Pausing stops running work.** `set_source_indexing_paused` persists the flag, then `RunnerControl::interrupt_matching` sets the cancel flag of that source's running scan and hash jobs without marking them cancelled. They return to the queue without consuming an attempt. Scan and hash handlers also check the flag when they start, which covers a job claimed just before the pause. A hash that is already streaming finishes its one file.
- **Progress counts the current scan generation.** For each source: `hashed` = retained locations stamped with the current generation; `pending` and `failed` = that generation's queued/running and failed hash jobs; `total = hashed + pending + failed`. `scanning` is true while a scan job is queued or running, because the total grows as the walk finds files. Migration 0012 adds an expression index on `jobs(kind, source_id, generation, state)` so the per-source counts do not scan the whole job table on each 750 ms dashboard refresh.
- **The dashboard sums unpaused folders with work left**, and counts paused folders with work left separately, so the sidebar shows moving work and says "Indexing paused" when only paused folders remain.
- Progress is reported in files only; byte progress is left for later.

## Consequences

- An offline scan advances the generation, so an offline folder shows no progress until it is scanned again.
- Queued jobs from an earlier generation still run after a rescan, but they are not counted in the new generation's progress.
- The global `pause_processing` and `resume_processing` commands are still unimplemented; per-folder pause covers the requested use.
