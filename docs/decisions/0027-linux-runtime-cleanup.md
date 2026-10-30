# ADR 0027: Stop the AI runtime with Mochi on Linux

Status: accepted.

## Context

After Mochi quit on Linux, its `llama-server` kept running under `systemd --user`, holding about 2 GB of memory and its GPU allocation. On Windows a Job Object kills children when Mochi exits for any reason. On Linux, containment was not implemented: the runtime was only killed when the inference service dropped it, and Tauri exits the process without running those destructors.

The parent-death signal (`PR_SET_PDEATHSIG`) would cover crashes, but it needs `unsafe` code between fork and exec, which the workspace forbids outside the preview worker. It also fires when the spawning thread exits, and Tokio's blocking threads come and go, so it could kill a runtime in use. Preview workers already exit on their own when the pipe they read requests from closes.

## Decision

- `ChildContainment` on Linux records each contained child as a file named by its process id, holding the program the process runs (from `/proc/<pid>/exe`). The registry is `children/` in Mochi's logs folder.
- On `RunEvent::Exit`, Mochi kills every recorded child. At startup, before anything is spawned, it kills recorded children that a crash left running and clears the registry.
- A recorded process is killed only while `/proc` shows it still running the recorded program. A process id the kernel reused for something else is never touched. Entries for children that already exited are pruned when a new child is recorded.
- Signals go through the safe `rustix::process::kill_process`.

## Consequences

- After a crash, the runtime keeps its memory until Mochi starts again or the user stops it.
- Quitting during an analysis kills the runtime mid-request; the job is released and retried at the next launch.
- macOS still relies on the supervisor dropping its children. It needs its own containment before the macOS release.
