# ADR 0022: Hash streams scale with the computer

Status: accepted.

## Context

ADR 0016 fixed hashing at four streams globally and four per solid-state volume. On a machine with many cores and an NVMe drive, four streams leave both the drive and the processor mostly idle. Each stream also alternated between reading 1 MiB and hashing it, so a stream had no read in flight while it hashed. The plan already called for configurable concurrency on SSD-heavy systems.

## Decision

- `HashLimits::automatic` uses one stream per two logical CPUs, rounded up and at least two, both globally and per solid-state volume. Rotational and unknown volumes keep one stream each.
- Each stream hashes on a second thread while the calling thread reads the next 1 MiB buffer, with two buffers in rotation. A stream therefore uses at most about one core for hashing, so the automatic limit keeps hashing near half the processor.
- The user can choose from one stream up to one per logical CPU in Settings › Indexing. The choice is stored as the `hash_streams` setting; no choice means automatic. A stored value above this computer's maximum is lowered to it.
- `HashLimiter::set_limits` changes the limit while jobs run. Raising it wakes blocked workers; lowering it lets running streams finish. The hashing pool registers enough workers for the maximum plus one, and workers without a permit wait without holding a stream.

## Consequences

- Hashing on large solid-state libraries is no longer capped at four streams, and a single stream keeps its disk busier.
- Each stream spawns one short-lived hashing thread per file, a negligible cost next to opening and reading a photo.
- A misreported solid-state volume is read by more interleaved streams than before. There is still no per-source override.
- Large single files are still hashed on one core; BLAKE3's multithreaded mode is not used.
