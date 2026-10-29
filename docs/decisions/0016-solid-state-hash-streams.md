# ADR 0016: More hash streams on solid-state volumes

Status: accepted.

## Context

The hash limiter allowed two streams in total and one per physical volume (ADR 0002), so that spinning disks are never read by interleaved streams. Each stream reads 1 MiB at a time synchronously, which leaves one request in flight. An NVMe drive in a USB 3 enclosure then showed 100% active time in Task Manager while reading about 30 MB/s. Solid-state storage, especially behind a USB bridge, needs several requests in flight to approach its bandwidth, and it pays no seek penalty for interleaving. The plan already called for configurable concurrency on SSD-heavy systems.

## Decision

- `mochi_core::StorageMedium` is `SolidState`, `Rotational`, or `Unknown`.
- `mochi_platform::storage_medium` reads it from `sysinfo::Disk::kind`: the `StorageDeviceSeekPenaltyProperty` query on Windows, and `queue/rotational` on Linux. It uses the deepest mount containing the path, and reports `Unknown` when the path is not on that mount's volume. This matters because sysinfo hides network mounts on Linux, which would otherwise inherit the root disk's medium.
- `HashLimits` defaults to four streams globally, one per rotational or unknown volume, and four per solid-state volume. Unknown media are treated as rotational, so network shares, WSL drive mounts, and USB bridges that do not answer the query keep the old sequential behavior.
- The hashing handler detects the medium once per volume key and caches it for the life of the runner.

## Consequences

- One solid-state source can use up to four hashing threads. BLAKE3 hashes faster than most disks can read, so CPU is not expected to become the limit.
- A volume whose medium is misreported as solid-state gets interleaved reads. There is no per-source override yet.
- This does not fix a link negotiated at USB 2.0 speed, which caps throughput near 40 MB/s whatever the concurrency.
- Pipelined reads within a single stream and sequential-scan hints are left for later.
