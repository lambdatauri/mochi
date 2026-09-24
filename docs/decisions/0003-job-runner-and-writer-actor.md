# ADR 0003: Job runner and serialized writer

Status: accepted for implementation.

**Writer.** One OS thread owns the SQLite write connection and runs commands in arrival order. Commands arrive over a bounded Tokio channel of 256 entries. Async callers await a oneshot reply. Blocking callers use `call_blocking`, for example hashing handlers on the blocking pool. A panicking command is caught: its caller sees `Stopped`, its open transaction rolls back, and the writer keeps running. The read-connection pool is not built yet.

**Queue contract.** `JobRepository` lives in `loupe-core` and has async methods that return `impl Future + Send`, so `loupe-jobs` does not depend on `loupe-db`.

- Each kind claims separately, so each kind has its own concurrency bound.
- Ready jobs are claimed FIFO by insertion `rowid`. The random UUID primary key made tie order nondeterministic before.
- `release_job` requeues work interrupted by shutdown without consuming an attempt.
- The latest failure reason is stored sanitized and truncated to 1000 characters.

**Runner.** Each registered kind gets a fixed number of worker tasks. A worker claims a job and runs its handler on `spawn_blocking`. While the handler runs, the worker renews the lease on each heartbeat, which must be shorter than the lease. Outcomes are handled as follows:

- A failed renewal means the job was cancelled or reclaimed. The handler's cancel flag is set, and its outcome is discarded.
- Shutdown sets the cancel flag and waits for handlers to return. An `Interrupted` outcome releases the job.
- A handler panic counts as a transient failure.

Expired leases are recovered at startup and periodically. Idle workers poll, and `JobWaker` wakes them right after new jobs are persisted. Workers register for the wake-up before claiming, so a wake-up cannot be lost. Handlers must be idempotent.

**Not yet done.** The full-file hashing handler combines `loupe-db`, `loupe-platform` and `loupe-indexer`, so it will be assembled in `loupe-app`. That is where the per-volume `HashLimiter` gets applied inside the hashing pool.
